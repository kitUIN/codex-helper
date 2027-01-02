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
