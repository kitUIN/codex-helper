use base64::{Engine, engine::general_purpose::STANDARD};
use std::{env, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-env-changed=CODEX_HELPER_INSTALL_PRIORITY");
    let priority = env::var("CODEX_HELPER_INSTALL_PRIORITY").unwrap_or_default();
    let priority = match priority.as_str() {
        "" | "offline" => "offline",
        "online" => "online",
        _ => panic!("CODEX_HELPER_INSTALL_PRIORITY must be offline or online"),
    };
    println!("cargo:rustc-env=CODEX_HELPER_INSTALL_PRIORITY={priority}");

    println!("cargo:rerun-if-env-changed=CODEX_HELPER_PUBLIC_KEY");
    let key = match env::var("CODEX_HELPER_PUBLIC_KEY") {
        Ok(value) if !value.is_empty() => {
            let key = STANDARD
                .decode(value)
                .expect("invalid CODEX_HELPER_PUBLIC_KEY");
            assert!(
                key.len() == 32 && key != [0; 32],
                "CODEX_HELPER_PUBLIC_KEY must encode a 32-byte Ed25519 public key"
            );
            key
        }
        // Allow unit tests without production credentials. No grant can pass with this key.
        Err(env::VarError::NotPresent) if env::var("PROFILE").unwrap() == "debug" => vec![0; 32],
        _ => panic!("set CODEX_HELPER_PUBLIC_KEY before building release templates"),
    };
    fs::write(out.join("verify-key.bin"), key).unwrap();
    let path = out.join("bootstrap.bin");
    let mut buf = b"CODEX-HELPER-3\n".to_vec();
    buf.resize(4096, 0);
    fs::write(&path, buf).unwrap();
    let rc = format!(
        "\n501 RCDATA \"{}\"\n",
        path.display().to_string().replace('\\', "/")
    );
    let windows = tauri_build::WindowsAttributes::new().append_rc_content(rc);
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows)).unwrap();
}
