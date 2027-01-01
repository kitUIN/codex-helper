//! Offline fallback for the 26.1218 Windows desktop renderer. Only create a
//! brand-new profile. Never open an existing Chromium database for writing.
use crate::run_log;
use rusty_leveldb::{DB, Options, WriteBatch};
use serde_json::json;
use std::{
    env, fs, io,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
use windows::core::HSTRING;
use windows_sys::Win32::Storage::FileSystem::MoveFileW;

const PROFILE: &str = r"Packages\OpenAI.Codex_2p2nqsd0c76g0\LocalCache\Roaming\Codex\web\Codex";
const STORAGE: &str = r"Default\Local Storage\leveldb";
const ORIGIN: &str = "_app://-\0\x01";
const NAMESPACE: u32 = 685440364;

// Statsig indexes its local cache by the UTF-16 rolling hash of the user
// fields followed by the 52-character client namespace ("k:" + public ID).
// Only the namespace hash is needed here. No account or API key is involved.
fn cache_key(id: &str, api_key_mode: bool) -> String {
    let uid = if api_key_mode {
        format!("ua-{id}")
    } else {
        String::new()
    };
    let prefix = format!("uid:{uid}|cids:source_surface_stable_id-{id},stableID-{id}|");
    let hash = prefix
        .encode_utf16()
        .fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(u32::from(c)));
    let key = hash
        .wrapping_mul(31u32.wrapping_pow(52))
        .wrapping_add(NAMESPACE);
    format!("statsig.cached.evaluations.{key}")
}

fn entries(id: &str, now: u64) -> [(String, String); 4] {
    // Do not supply any other experiment, permission or feature. A real
    // service response can supersede this initial value immediately.
    let data = json!({
        "has_updates": true, "time": 0,
        "feature_gates": {}, "dynamic_configs": {},
        "layer_configs": {
            "72216192": {
                "name": "72216192", "value": { "enable_i18n": true },
                "rule_id": "local-language", "secondary_exposures": []
            }
        }
    });
    let record = json!({
        "source": "Cache", "receivedAt": now, "stableID": id, "data": data.to_string()
    })
    .to_string();
    let anonymous = cache_key(id, false);
    let api_key = cache_key(id, true);
    let times = json!({(&anonymous): now, (&api_key): now});
    [
        (
            format!("statsig.stable_id.{NAMESPACE}"),
            json!(id).to_string(),
        ),
        (anonymous, record.clone()),
        (api_key, record),
        (
            "statsig.last_modified_time.evaluations".into(),
            times.to_string(),
        ),
    ]
}

fn varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 128 {
        out.push(value as u8 | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

fn write_storage(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let mut batch = WriteBatch::default();
    batch.put(b"VERSION", b"1");
    let mut size = 0;
    // Chromium uses a one-byte Latin-1 tag on each localStorage key and value.
    // This fresh per-install ID is the cache index the renderer imports on boot.
    for (key, value) in entries(&Uuid::new_v4().to_string(), now.as_millis() as u64) {
        size += (key.len() + value.len() + 2) as u64;
        batch.put(
            format!("{ORIGIN}{key}").as_bytes(),
            format!("\x01{value}").as_bytes(),
        );
    }
    // LocalStorage's protobuf metadata uses microseconds since the Windows epoch.
    let mut meta = vec![8];
    varint(&mut meta, now.as_micros() as u64 + 11_644_473_600_000_000);
    batch.put(b"METAACCESS:app://-", &meta);
    meta.push(16);
    varint(&mut meta, size);
    batch.put(b"META:app://-", &meta);
    let mut db = DB::open(path, Options::default()).map_err(io::Error::other)?;
    db.write(batch, true).map_err(io::Error::other)?;
    db.close().map_err(io::Error::other)
}

fn seed(profile: &Path) -> io::Result<bool> {
    if profile.try_exists()? {
        return Ok(false);
    }
    let parent = profile.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let staged = tempfile::tempdir_in(parent)?;
    write_storage(&staged.path().join(STORAGE))?;
    // Publish all files together, with no replacement if ChatGPT won the race.
    let from = HSTRING::from(staged.path());
    let to = HSTRING::from(profile);
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::AlreadyExists {
            return Ok(false);
        }
        return Err(e);
    }
    let _ = staged.keep();
    Ok(true)
}

pub(crate) fn prepare() -> bool {
    let Some(local) = env::var_os("LOCALAPPDATA") else {
        return false;
    };
    if !Path::new(&local).is_absolute() || env::var_os("CODEX_ELECTRON_USER_DATA_PATH").is_some() {
        return false;
    }
    match seed(&Path::new(&local).join(PROFILE)) {
        Ok(true) => {
            run_log::write(format_args!("首次启动前已准备离线语言缓存"));
            true
        }
        Ok(false) => {
            run_log::write(format_args!("保留已有桌面端数据，跳过离线语言缓存"));
            false
        }
        Err(e) => {
            run_log::write(format_args!("离线语言缓存未写入，错误类型 {:?}", e.kind()));
            false
        }
    }
}

// Use Windows' proxy settings for this probe only. An OPTIONS response
// establishes reachability, not the contents of the desktop's configuration.
pub(crate) fn service_reachable() -> bool {
    let result = super::powershell(include_str!("locale-check.ps1")).and_then(|command| {
        super::process::run(
            command,
            "桌面端语言服务连通性检查",
            Duration::from_secs(6),
            |_| false,
        )
    });
    matches!(result, Ok(Some(0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    #[ignore = "checks the desktop configuration host without sending credentials"]
    fn live_language_service() {
        assert!(service_reachable());
    }

    #[test]
    fn language_only_for_signed_out_and_api_key_startup() {
        let id = "01234567-89ab-4cde-8123-456789abcdef";
        let entries = entries(id, 123);
        assert_eq!(entries[1].0, "statsig.cached.evaluations.1999228944");
        assert_eq!(entries[2].0, "statsig.cached.evaluations.858159323");
        for (key, record) in &entries[1..=2] {
            let record: Value = serde_json::from_str(record).unwrap();
            assert_eq!(record["stableID"], id);
            let data: Value = serde_json::from_str(record["data"].as_str().unwrap()).unwrap();
            assert_eq!(data["feature_gates"], json!({}));
            assert_eq!(data["dynamic_configs"], json!({}));
            assert_eq!(data["layer_configs"].as_object().unwrap().len(), 1);
            assert_eq!(
                data["layer_configs"]["72216192"]["value"],
                json!({"enable_i18n":true})
            );
            assert_eq!(
                serde_json::from_str::<Value>(&entries[3].1).unwrap()[key],
                123
            );
        }
    }

    #[test]
    fn seeds_an_unopened_profile_only_once() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("测试 目录");
        assert!(seed(&profile).unwrap());
        let mut db = DB::open(profile.join(STORAGE), Options::default()).unwrap();
        assert_eq!(&*db.get(b"VERSION").unwrap(), b"1");
        let key = format!("{ORIGIN}statsig.stable_id.{NAMESPACE}");
        let id = db.get(key.as_bytes()).unwrap();
        assert_eq!(id[0], 1);
        let id: String = serde_json::from_slice(&id[1..]).unwrap();
        assert!(Uuid::parse_str(&id).is_ok());
        for mode in [false, true] {
            let key = format!("{ORIGIN}{}", cache_key(&id, mode));
            assert!(db.get(key.as_bytes()).is_some());
        }
        assert!(!seed(&profile).unwrap());
    }

    #[test]
    fn never_adds_files_to_existing_profiles() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("Preferences");
        fs::write(&file, "existing").unwrap();
        assert!(!seed(root.path()).unwrap());
        assert_eq!(fs::read_to_string(file).unwrap(), "existing");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}
