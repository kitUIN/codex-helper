use crate::{Result, progress, run_log};
use std::{os::windows::process::CommandExt, process::Command};
use windows::{
    Win32::{System::Com::*, UI::Shell::*},
    core::{HSTRING, PCWSTR},
};

const ERROR: &str = "未能确认 ChatGPT 包身份、版本或启动入口，请检查商店安装和系统策略。";
fn ps(operation: &'static str, script: &str) -> Result<std::process::Output> {
    let root = std::env::var_os("SystemRoot").ok_or(ERROR)?;
    let output = Command::new(
        std::path::PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe"),
    )
    .args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        script,
    ])
    .creation_flags(0x08000000)
    .output()
    .map_err(|error| {
        run_log::write(format_args!(
            "{operation} 无法启动 PowerShell ({:?})",
            error.kind()
        ));
        ERROR
    })?;
    run_log::write(format_args!("{operation} PowerShell {}", output.status));
    Ok(output)
}
fn installed() -> Result<Option<String>> {
    let out = ps("检测", include_str!("detect.ps1"))?;
    if !out.status.success() {
        return Err(ERROR);
    }
    let id = std::str::from_utf8(&out.stdout).map_err(|_| ERROR)?.trim();
    if id.is_empty() {
        return Ok(None);
    }
    if !id.starts_with("OpenAI.Codex_2p2nqsd0c76g0!") || id.len() > 160 {
        return Err(ERROR);
    }
    Ok(Some(id.into()))
}
pub fn prepare(app: &tauri::AppHandle) -> Result<String> {
    if let Some(id) = installed()? {
        return Ok(id);
    }
    progress(app, 1, 30, "正在通过 Microsoft Store 安装…");
    let out = ps("商店安装", include_str!("install.ps1"))?;
    if let Some(id) = installed()? {
        return Ok(id);
    }
    if out.status.code() != Some(20) {
        return Err("安装未完成或已被取消。请检查 Windows 安装权限后重试。");
    }
    progress(
        app,
        1,
        45,
        "商店不可用，正在请求安装官方离线包。请确认 Windows 提权提示。",
    );
    // Only a fixed, embedded installer runs elevated. The helper stays unelevated.
    let script = include_str!("offline.ps1").replace('\'', "''");
    let command = format!(
        "$ErrorActionPreference='Stop'; $body='{script}'; $bytes=[Text.Encoding]::Unicode.GetBytes($body); $p=Start-Process -FilePath (Join-Path $PSHOME 'powershell.exe') -Verb RunAs -ArgumentList @('-NoProfile','-NonInteractive','-EncodedCommand',[Convert]::ToBase64String($bytes)) -Wait -PassThru; exit $p.ExitCode"
    );
    if !ps("离线安装", &command)?.status.success() {
        return Err("离线部署未完成。请检查授权、包签名和系统策略。");
    }
    installed()?.ok_or("已预配应用，请注销 Windows 并重新登录后再运行助手。")
}
pub fn launch(id: &str) -> Result<()> {
    let err = "配置已保存。桌面端启动失败，请重试启动。";
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|_| err)?;
        let result = (|| {
            let mgr: IApplicationActivationManager =
                CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
            mgr.ActivateApplication(&HSTRING::from(id), PCWSTR::null(), AO_NONE)
        })();
        CoUninitialize();
        result.map(|_| ()).map_err(|error| {
            run_log::write(format_args!("激活失败 HRESULT {:#010x}", error.code().0));
            err
        })
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn detect_only() {
        super::installed().unwrap();
    }
}
