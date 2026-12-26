mod process;
mod store;

use crate::{Result, progress, run_log};
use std::{
    ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, process::Command, time::Duration,
};
use windows::{
    Win32::{System::Com::*, UI::Shell::*},
    core::{HSTRING, PCWSTR},
};

const ERROR: &str = "未能确认 ChatGPT 包身份、版本或启动入口，请检查商店安装和系统策略。";
fn powershell_path() -> Result<PathBuf> {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    // Resolve the executable used for elevation independently of PATH and SystemRoot.
    let mut path = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    if len == 0 || len >= path.len() {
        return Err("无法定位 Windows PowerShell。");
    }
    Ok(PathBuf::from(OsString::from_wide(&path[..len]))
        .join(r"WindowsPowerShell\v1.0\powershell.exe"))
}

fn powershell(script: &str) -> Result<Command> {
    let mut command = Command::new(powershell_path()?);
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        script,
    ]);
    Ok(command)
}
fn installed() -> Result<Option<String>> {
    const APP: &str = "OpenAI.Codex_2p2nqsd0c76g0!App";
    let mut id = None;
    let mut unexpected = false;
    let status = process::run(
        powershell(include_str!("detect.ps1"))?,
        "检测 PowerShell",
        Duration::from_secs(60),
        |line| {
            if line.trim() == APP && id.is_none() {
                id = Some(APP.to_owned());
            } else {
                unexpected = true;
            }
            false
        },
    )?;
    match status {
        None => Err("检测桌面端超时，请检查 Windows 应用安装服务后重试。"),
        Some(0) if !unexpected => {
            run_log::write(format_args!(
                "检测结果：{}",
                if id.is_some() {
                    "桌面端已就绪"
                } else {
                    "当前用户未安装"
                }
            ));
            Ok(id)
        }
        _ => Err(ERROR),
    }
}

fn offline_progress(line: &str) -> Option<(u8, String)> {
    let (percent, message) = match line {
        "elevated" => (31, "已获得管理员权限，正在准备离线安装…"),
        "package" => (32, "正在连接官方下载站，准备下载离线安装包…"),
        "license" => (45, "离线安装包已下载，正在获取应用许可证…"),
        "signature" => (50, "正在验证离线安装包的数字签名…"),
        "identity" => (53, "正在检查发布者、系统架构和应用版本…"),
        "deploy" => (56, "Windows 正在部署桌面端，可能需要几分钟。"),
        _ => {
            let (event, value) = line.split_once(' ')?;
            match event {
                "bytes" => {
                    let (done, total) = value.split_once(' ')?;
                    let done = done.parse::<u64>().ok()?;
                    let total = total.parse::<i64>().ok()?;
                    let mib = done as f64 / 1048576.0;
                    if total > 0 && done <= total as u64 {
                        let ratio = done as f64 / total as f64;
                        return Some((
                            32 + (ratio * 12.) as u8,
                            format!(
                                "正在下载离线安装包，{mib:.1} / {:.1} MiB（{}%）",
                                total as f64 / 1048576.0,
                                (ratio * 100.) as u8
                            ),
                        ));
                    }
                    return Some((32, format!("正在下载离线安装包，已下载 {mib:.1} MiB…")));
                }
                "error" => {
                    let code = u32::from_str_radix(value, 16).ok()?;
                    run_log::write(format_args!("离线安装错误码 0x{code:08X}"));
                    return None;
                }
                "http" => {
                    let status = value.parse::<u16>().ok()?;
                    run_log::write(format_args!("离线下载 HTTP {status}"));
                    return None;
                }
                _ => return None,
            }
        }
    };
    Some((percent, message.into()))
}

#[derive(Debug, PartialEq)]
enum OfflineOutcome {
    Provisioned,
    DownloadFailed,
}

// Progress can be unavailable across user accounts. Only trust the installer exit code.
fn offline_outcome(code: u32) -> Result<OfflineOutcome> {
    match code {
        0 => Ok(OfflineOutcome::Provisioned),
        20 => Ok(OfflineOutcome::DownloadFailed),
        21 => Err("离线包未通过签名或应用身份校验，已停止安装。"),
        _ => Err("离线部署未完成。请检查管理员授权和系统策略。"),
    }
}

fn offline(app: &tauri::AppHandle, fallback: bool) -> Result<Option<String>> {
    let (start, message) = if fallback {
        (
            45,
            "商店不可用，正在改用官方离线包。请在 Windows 提示中授权。",
        )
    } else {
        (
            30,
            "请在 Windows 提示中授权，以便下载并为本机安装官方离线包。",
        )
    };
    progress(app, 1, start, message);
    let code = process::install_offline(|line| {
        if let Some((percent, detail)) = offline_progress(line) {
            // Reserve the earlier part of the progress bar for a previous Store attempt.
            let overall = if fallback {
                start + (percent - 30) / 2
            } else {
                percent
            };
            progress(app, 1, overall, &detail);
            return true;
        }
        false
    })?;
    if offline_outcome(code)? == OfflineOutcome::Provisioned {
        progress(
            app,
            1,
            58,
            "离线部署完成，正在检查当前用户的应用和启动入口…",
        );
        let id = installed()?.ok_or("已预配应用，请注销 Windows 并重新登录后再运行助手。")?;
        return Ok(Some(id));
    }

    progress(
        app,
        1,
        if fallback { 58 } else { 45 },
        "离线包或许可证下载失败，正在复查桌面端安装状态…",
    );
    installed()
}

fn online(app: &tauri::AppHandle, fallback: bool) -> Result<Option<String>> {
    let outcome = store::install(app, fallback)?;
    progress(
        app,
        1,
        if fallback { 58 } else { 43 },
        "正在复查商店安装结果和启动入口…",
    );
    if let Some(id) = installed()? {
        return Ok(Some(id));
    }
    match outcome {
        store::Outcome::Missing if fallback => {
            Err("离线下载失败，且未找到 WinGet。请检查网络后重试或手动安装桌面端。")
        }
        store::Outcome::Missing | store::Outcome::Unavailable => Ok(None),
        store::Outcome::TimedOut => Err(
            "商店安装 5 分钟没有新进度。请在 Microsoft Store 查看下载队列，确认安装结束后重试。",
        ),
        store::Outcome::Finished => {
            Err("商店已返回成功，但尚未检测到桌面端。请在 Microsoft Store 确认安装完成后重试。")
        }
        store::Outcome::Failed => {
            Err("商店安装失败或已取消。请检查 Microsoft Store 的下载队列和安装权限后重试。")
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Method {
    Offline,
    Online,
}

// Only Ok(None) permits switching methods. Cancellations, timeouts and validation
// errors stop the run, even when another method is available.
fn install_in_order(
    priority: &str,
    mut attempt: impl FnMut(Method, bool) -> Result<Option<String>>,
) -> Result<String> {
    let (first, second) = match priority {
        "offline" => (Method::Offline, Method::Online),
        "online" => (Method::Online, Method::Offline),
        _ => return Err("安装顺序配置无效。"),
    };
    if let Some(id) = attempt(first, false)? {
        return Ok(id);
    }
    attempt(second, true)?.ok_or("离线下载和 Microsoft Store 均不可用。请检查网络后重试。")
}

pub fn prepare(app: &tauri::AppHandle) -> Result<String> {
    const PRIORITY: &str = env!("CODEX_HELPER_INSTALL_PRIORITY");
    if let Some(id) = installed()? {
        return Ok(id);
    }
    run_log::write(format_args!("桌面端安装优先方式 {PRIORITY}"));
    install_in_order(PRIORITY, |method, fallback| match method {
        Method::Offline => offline(app, fallback),
        Method::Online => online(app, fallback),
    })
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
    use super::*;

    #[test]
    fn both_priorities_switch_at_most_once() {
        for (priority, first, second) in [
            ("offline", Method::Offline, Method::Online),
            ("online", Method::Online, Method::Offline),
        ] {
            let mut calls = vec![];
            let result = install_in_order(priority, |method, fallback| {
                calls.push((method, fallback));
                Ok(None)
            });
            assert!(result.is_err());
            assert_eq!(calls, [(first, false), (second, true)]);

            for outcome in [Ok(Some("App".to_owned())), Err("已取消")] {
                let result = install_in_order(priority, |method, fallback| {
                    assert_eq!(method, first);
                    assert!(!fallback);
                    outcome.clone()
                });
                assert_eq!(result, outcome.map(Option::unwrap));
            }
        }
    }

    #[test]
    fn detect_only() {
        super::installed().unwrap();
    }

    #[test]
    fn only_download_failures_allow_store_fallback() {
        assert_eq!(offline_outcome(0), Ok(OfflineOutcome::Provisioned));
        assert_eq!(offline_outcome(20), Ok(OfflineOutcome::DownloadFailed));
        for code in [1, 21, 1223, u32::MAX] {
            assert!(offline_outcome(code).is_err());
        }
    }

    #[test]
    fn offline_events_only_expose_known_fields() {
        let (stage, detail) = offline_progress("bytes 1048576 2097152").unwrap();
        assert_eq!(stage, 38);
        assert!(detail.contains("1.0 / 2.0 MiB（50%）"));
        let (_, unknown) = offline_progress("bytes 1048576 -1").unwrap();
        assert!(unknown.contains("1.0 MiB"));
        assert!(!unknown.contains('%'));
        assert!(offline_progress("bytes 123 private").is_none());
        assert!(offline_progress("elevated C:\\Users\\someone").is_none());
        assert!(offline_progress("unexpected private text").is_none());
    }
}
