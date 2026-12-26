use crate::Result;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::{null, null_mut},
    slice,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{Cryptography::*, WinTrust::*},
    System::LibraryLoader::*,
};
use zeroize::{Zeroize, Zeroizing};

const BAD: &str = "此文件没有有效授权，请从密钥列表重新下载。";
const BAD_SIGNATURE: &str = "助手签名验证失败，请从密钥列表重新下载。";
// Compiled into the template, outside the writable RCDATA block.
static PUBLIC_KEY: &[u8; 32] = include_bytes!(concat!(env!("OUT_DIR"), "/verify-key.bin"));
pub fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

pub struct Bootstrap {
    pub origin: String,
    pub grant: Zeroizing<String>,
    require_authenticode: bool,
}

const RESOURCE_SIZE: usize = 4096;
fn parse_bootstrap(
    raw: &[u8],
    public_key: &[u8; 32],
    version: &str,
    arch: &str,
) -> Result<Bootstrap> {
    if raw.len() != RESOURCE_SIZE || raw.last() != Some(&0) {
        return Err(BAD);
    }
    let (message, signature) = std::str::from_utf8(raw)
        .map_err(|_| BAD)?
        .trim_end_matches('\0')
        .rsplit_once('\n')
        .ok_or(BAD)?;
    if signature.is_empty() {
        return Err(BAD);
    }
    let mut sig = [0; 64];
    if URL_SAFE_NO_PAD.decode_slice(signature, &mut sig) != Ok(sig.len()) {
        return Err(BAD_SIGNATURE);
    }
    let key = VerifyingKey::from_bytes(public_key).map_err(|_| BAD_SIGNATURE)?;
    key.verify_strict(message.as_bytes(), &Signature::from_bytes(&sig))
        .map_err(|_| BAD_SIGNATURE)?;
    let mut fields = message.split('\n');
    if fields.next() != Some("CODEX-HELPER-3")
        || fields.next() != Some(version)
        || fields.next() != Some(arch)
    {
        return Err(BAD);
    }
    let require_authenticode = match fields.next() {
        Some("ed25519") => false,
        Some("ed25519+authenticode") => true,
        _ => return Err(BAD),
    };
    let origin = fields.next().ok_or(BAD)?;
    let grant = fields.next().ok_or(BAD)?;
    if fields.next().is_some() {
        return Err(BAD);
    }
    let url = url::Url::parse(origin).map_err(|_| BAD)?;
    if url.scheme() != "https"
        || url.origin().ascii_serialization() != origin
        || url.port() == Some(0)
    {
        return Err(BAD);
    }
    let (key_id, sealed) = grant
        .strip_prefix("v1.")
        .and_then(|s| s.split_once('.'))
        .ok_or(BAD)?;
    let valid_char = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    if !key_id.starts_with(|c: char| c.is_ascii_alphabetic())
        || key_id.len() > 64
        || !key_id.bytes().all(valid_char)
        || sealed.len() != 80
        || !sealed.bytes().all(valid_char)
    {
        return Err(BAD);
    }
    Ok(Bootstrap {
        origin: origin.to_owned(),
        grant: Zeroizing::new(grant.to_owned()),
        require_authenticode,
    })
}

// The signed policy determines whether an additional Windows signature is mandatory.
fn verify_image(path: &Path) -> Result<()> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide.as_ptr(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // The path and file descriptor stay alive for the synchronous trust check.
    if unsafe { WinVerifyTrust(null_mut(), &mut action, (&raw mut data).cast()) } != 0 {
        return Err(BAD_SIGNATURE);
    }
    Ok(())
}

pub fn bootstrap() -> Result<Bootstrap> {
    // The resource points into the mapped image for the lifetime of this process.
    let raw = unsafe {
        let module = GetModuleHandleW(null());
        let res = FindResourceW(module, 501usize as *const u16, 10usize as *const u16);
        if res.is_null() || SizeofResource(module, res) as usize != RESOURCE_SIZE {
            return Err(BAD);
        }
        let p = LockResource(LoadResource(module, res));
        if p.is_null() {
            return Err(BAD);
        }
        slice::from_raw_parts(p.cast::<u8>(), RESOURCE_SIZE)
    };
    let bootstrap = parse_bootstrap(raw, PUBLIC_KEY, env!("CARGO_PKG_VERSION"), crate::ARCH)?;
    if bootstrap.require_authenticode {
        verify_image(&std::env::current_exe().map_err(|_| BAD)?)?;
    }
    Ok(bootstrap)
}
pub fn protect(data: &[u8], encrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into().map_err(|_| "本机数据过大")?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // DPAPI defaults to the current user's scope. Free only the allocated output.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null_mut(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null_mut(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return Err("无法访问当前 Windows 用户的加密数据。");
        }
        let buf = slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let result = Zeroizing::new(buf.to_vec());
        buf.zeroize();
        LocalFree(out.pbData.cast());
        Ok(result)
    }
}
pub fn random() -> Result<String> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *bytes).map_err(|_| "无法创建随机凭据。")?;
    Ok(URL_SAFE_NO_PAD.encode(*bytes))
}
pub fn instance(dir: &Path, grant: &str) -> Result<Zeroizing<String>> {
    let err = "无法保存或读取本机授权凭据。";
    let path = dir.join(format!("{}.instance", hash(grant.as_bytes())));
    if !path.try_exists().map_err(|_| err)? {
        let id = Zeroizing::new(random()?);
        crate::config::atomic(&path, &protect(id.as_bytes(), true)?)?;
    }
    let plain = protect(&fs::read(path).map_err(|_| err)?, false)?;
    Ok(Zeroizing::new(
        std::str::from_utf8(&plain).map_err(|_| err)?.to_owned(),
    ))
}

pub fn forget(dir: &Path, grant: &str) {
    let id = hash(grant.as_bytes());
    let _ = fs::remove_file(dir.join(format!("{id}.instance")));
    let _ = fs::remove_file(dir.join(format!("{id}.expires")));
}

pub fn remember_expiry(dir: &Path, grant: &str, expires: i64, now: i64) -> Result<()> {
    let current = hash(grant.as_bytes());
    crate::config::atomic(
        &dir.join(format!("{current}.expires")),
        &expires.to_le_bytes(),
    )?;
    // Compare against server time so a fast local clock never discards a live binding.
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if path.extension().is_none_or(|v| v != "expires")
                || id.len() != 64
                || !id.bytes().all(|b| b.is_ascii_hexdigit())
                || id == current
            {
                continue;
            }
            if let Some(bytes) = fs::read(&path).ok().and_then(|b| b.try_into().ok())
                && i64::from_le_bytes(bytes) <= now
            {
                let _ = fs::remove_file(path.with_extension("instance"));
                let _ = fs::remove_file(path);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn resource(text: &str) -> [u8; RESOURCE_SIZE] {
        let mut raw = [0; RESOURCE_SIZE];
        raw[..text.len()].copy_from_slice(text.as_bytes());
        raw
    }
    fn parse(block: &[u8]) -> Result<Bootstrap> {
        parse_bootstrap(block, test_key().verifying_key().as_bytes(), "1.0.0", "x64")
    }
    fn test_key() -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(b"0123456789abcdef0123456789abcdef")
    }
    fn signed(message: &str) -> [u8; RESOURCE_SIZE] {
        use ed25519_dalek::Signer;
        let sig = test_key().sign(message.as_bytes());
        resource(&format!(
            "{message}\n{}",
            URL_SAFE_NO_PAD.encode(sig.to_bytes())
        ))
    }

    #[test]
    fn verifies_go_signatures_and_binds_policy_to_template() {
        let grant = format!("v1.test.{}", "a".repeat(80));
        for (mode, signature, required) in [
            (
                "ed25519",
                "ubQSpu-vbVRkvbcKwxrh6Au6hfz-30ruwPkw4jTHWggUYw4uxd9-l-IKIG1kWWL2ygKLkIgoHUzRabgFLpyyBw",
                false,
            ),
            (
                "ed25519+authenticode",
                "4gBcGi54KaaWYuW94XsJx0xBTis5I5mCo4RTZOQ6ZncKKJUd6sXrWRp1WGGhH5N4CnbmLTipO-b4vaNq3ia6Aw",
                true,
            ),
        ] {
            let text = format!(
                "CODEX-HELPER-3\n1.0.0\nx64\n{mode}\nhttps://example.org\n{grant}\n{signature}"
            );
            let block = resource(&text);
            let data = parse(&block).unwrap();
            assert_eq!(data.require_authenticode, required);
            assert_eq!(data.origin, "https://example.org");
            assert_eq!(*data.grant, grant);
            let key = test_key().verifying_key();
            assert!(parse_bootstrap(&block, key.as_bytes(), "1.0.1", "x64").is_err());
            assert!(parse_bootstrap(&block, key.as_bytes(), "1.0.0", "arm64").is_err());
            assert!(parse_bootstrap(&block, &[0; 32], "1.0.0", "x64").is_err());
            for field in ["1.0.0", "x64", "example.org", "v1.test", signature] {
                let mut corrupt = block;
                corrupt[text.find(field).unwrap()] ^= 1;
                assert!(parse(&corrupt).is_err());
            }
            let other_mode = if required {
                "ed25519"
            } else {
                "ed25519+authenticode"
            };
            assert!(parse(&resource(&text.replace(mode, other_mode))).is_err());
            assert!(parse(&resource(&text[..text.len() - 1])).is_err());
            assert!(parse(&resource(&format!("{text}="))).is_err());
            assert!(parse(&resource(&format!("{text}\0junk"))).is_err());
        }
    }

    #[test]
    fn reads_only_a_complete_origin_and_grant() {
        let grant = format!("v1.k1.{}", "a".repeat(80));
        let block = |origin: &str| {
            signed(&format!(
                "CODEX-HELPER-3\n1.0.0\nx64\ned25519\n{origin}\n{grant}"
            ))
        };
        for origin in [
            "https://example.org",
            "https://other.example.org:8443",
            "https://[::1]",
        ] {
            let bootstrap = parse(&block(origin)).unwrap();
            assert_eq!(bootstrap.origin, origin);
            assert_eq!(*bootstrap.grant, grant);
        }
        for origin in [
            "",
            "http://example.org",
            "https://example.org/",
            "https://example.org:443",
            "https://alice@example.org",
            "https://example.org?q",
            "https://example.org#x",
            "https://example.org/v1",
            "https://example.org\nextra",
            "https://example.org\0",
        ] {
            assert!(parse(&block(origin)).is_err(), "{origin}");
        }
        for text in [
            "CODEX-HELPER-3\n",
            &format!("OTHER-HELPER-3\n1.0.0\nx64\ned25519\nhttps://example.org\n{grant}"),
            &format!("CODEX-HELPER-4\n1.0.0\nx64\ned25519\nhttps://example.org\n{grant}"),
            "CODEX-HELPER-3\n1.0.0\nx64\ned25519\nhttps://example.org\nv1.k1.short",
            &format!("CODEX-HELPER-3\n1.0.0\nx64\nnone\nhttps://example.org\n{grant}"),
            &format!("CODEX-HELPER-3\n1.0.0\nx64\ned25519\nhttps://example.org\n{grant}\n"),
        ] {
            assert!(parse(&resource(text)).is_err());
            assert!(parse(&signed(text)).is_err());
        }
        let mut raw = block("https://example.org");
        assert!(parse(&raw[..RESOURCE_SIZE - 1]).is_err());
        raw[RESOURCE_SIZE - 2] = b'x';
        assert!(parse(&raw).is_err());
    }
    #[test]
    fn rejects_unsigned_images() {
        assert!(verify_image(&std::env::current_exe().unwrap()).is_err());
    }
    #[test]
    fn binding_is_protected_reusable_and_expires() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let id = instance(dir, "first").unwrap();
        assert_eq!(id, instance(dir, "first").unwrap());
        let path = dir.join(format!("{}.instance", hash(b"first")));
        assert_ne!(fs::read(&path).unwrap(), id.as_bytes());
        remember_expiry(dir, "first", 123, 120).unwrap();
        remember_expiry(dir, "second", 132, 123).unwrap();
        assert!(!path.exists());
    }
}
