pub(crate) mod backup;
pub(crate) mod locale;
mod process;
pub(crate) mod shortcut;
mod store;

use crate::{Result, progress, run_log};
use std::{
    ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, process::Command, time::Duration,
};
use windows::{
    Win32::{System::Com::*, UI::Shell::*},
    core::{HSTRING, PCWSTR, w},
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
        "catalog" => (32, "正在通过微软商品目录查找 ChatGPT…"),
        "cookie" => (32, "正在连接 Windows Update 获取安装包信息…"),
        "resolve" => (33, "已找到匹配的 MSIX，正在获取微软下载链接…"),
        "package" => (33, "正在从微软文件服务器下载离线安装包…"),
        "lookup" => (33, "主线路不可用，正在向备用站 rg-adguard 查询下载链接…"),
        "metadata" => (33, "正在向微软核对备用链接对应的安装包摘要…"),
        "https-only" => (33, "未获取到微软摘要，仅尝试 HTTPS 下载…"),
        "cdn" => (33, "已取得备用链接，正在从微软文件服务器重新下载…"),
        "timeout" => {
            run_log::write(format_args!("离线下载请求超时"));
            return None;
        }
        "resume-unavailable" => {
            run_log::write(format_args!("无法确认安装包版本或下载范围，已停止续传"));
            return None;
        }
        "digest" => (47, "正在核对安装包大小和微软提供的 SHA-256…"),
        "signature" => (50, "正在验证离线安装包的数字签名…"),
        "identity" => (53, "正在检查发布者、系统架构和应用版本…"),
        "local-license" => (54, "正在检查助手同目录的可选离线许可证…"),
        "provision" => (56, "已验证本地许可证，Windows 正在为本机预配桌面端…"),
        "deploy" => (56, "Windows 正在为当前用户安装桌面端，可能需要几分钟。"),
        _ => {
            let (event, value) = line.split_once(' ')?;
            match event {
                "sync" => {
                    let round @ 1..=6 = value.parse::<u8>().ok()? else {
                        return None;
                    };
                    return Some((
                        32,
                        format!("正在查询 Windows Update 的安装包信息（第 {round} 轮）…"),
                    ));
                }
                "retry" => {
                    let attempt @ 2..=3 = value.strip_prefix("package ")?.parse::<u8>().ok()?
                    else {
                        return None;
                    };
                    return Some((
                        33,
                        format!("网络请求未成功，正在重新获取离线安装包（第 {attempt}/3 次）…"),
                    ));
                }
                "bytes" | "resume" => {
                    let (value, retry) = if event == "resume" {
                        let (sizes, attempt) = value.rsplit_once(' ')?;
                        let attempt @ 2..=3 = attempt.parse::<u8>().ok()? else {
                            return None;
                        };
                        (sizes, Some(attempt))
                    } else {
                        (value, None)
                    };
                    let (done, total) = value.split_once(' ')?;
                    let done = done.parse::<u64>().ok()?;
                    let total = total.parse::<i64>().ok()?;
                    let mib = done as f64 / 1048576.0;
                    if total > 0 && done <= total as u64 {
                        let ratio = done as f64 / total as f64;
                        let stage = 33 + (ratio * 12.) as u8;
                        if let Some(attempt) = retry {
                            return Some((
                                stage,
                                format!(
                                    "下载中断，正在从 {mib:.1} MiB 处续传（第 {attempt}/3 次）…"
                                ),
                            ));
                        }
                        return Some((
                            stage,
                            format!(
                                "正在下载离线安装包，{mib:.1} / {:.1} MiB（{}%）",
                                total as f64 / 1048576.0,
                                (ratio * 100.) as u8
                            ),
                        ));
                    }
                    return retry
                        .is_none()
                        .then(|| (33, format!("正在下载离线安装包，已下载 {mib:.1} MiB…")));
                }
                "error" | "lookup-error" | "download-error" => {
                    let code = u32::from_str_radix(value, 16).ok()?;
                    let stage = match event {
                        "lookup-error" => "微软安装包查询失败",
                        "download-error" => "微软安装包下载失败",
                        _ => "离线安装失败",
                    };
                    run_log::write(format_args!("{stage}，错误码 0x{code:08X}"));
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
    Installed,
    DownloadFailed,
}

// Progress can be unavailable across user accounts. Only trust the installer exit code.
fn offline_outcome(code: u32) -> Result<OfflineOutcome> {
    match code {
        0 => Ok(OfflineOutcome::Installed),
        20 => Ok(OfflineOutcome::DownloadFailed),
        21 => Err("离线包未通过摘要、签名或应用身份校验，已停止安装。"),
        22 => Err("未能验证本地 ChatGPT-License.xml，请检查该文件或移走后重试。"),
        23 => Err("无法写入离线安装包，请检查系统盘空间和目录权限。"),
        _ => Err("离线部署未完成。请检查管理员授权、应用许可和系统策略。"),
    }
}

fn offline(app: &tauri::AppHandle, fallback: bool) -> Result<Option<String>> {
    let (start, message) = if fallback {
        (45, "商店不可用，正在改用离线包。请在 Windows 提示中授权。")
    } else {
        (30, "请使用当前账户在 Windows 提示中授权，以便安装离线包。")
    };
    progress(app, 1, start, message);
    let mut highest = start;
    let code = process::install_offline(app, |line| {
        if let Some((percent, detail)) = offline_progress(line) {
            // Reserve the earlier part of the progress bar for a previous Store attempt.
            let overall = if fallback {
                start + (percent - 30) / 2
            } else {
                percent
            };
            highest = highest.max(overall);
            progress(app, 1, highest, &detail);
            return true;
        }
        false
    })?;
    if offline_outcome(code)? == OfflineOutcome::Installed {
        progress(
            app,
            1,
            58,
            "离线部署完成，正在检查当前用户的应用和启动入口…",
        );
        let id =
            installed()?.ok_or("当前用户尚未检测到应用。请确认授权账户，注销并重新登录后重试。")?;
        return Ok(Some(id));
    }

    progress(
        app,
        1,
        if fallback { 58 } else { 45 },
        "离线包下载失败，正在复查桌面端安装状态…",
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

pub fn prepare(app: &tauri::AppHandle) -> Result<(String, bool)> {
    const PRIORITY: &str = env!("CODEX_HELPER_INSTALL_PRIORITY");
    if let Some(id) = installed()? {
        return Ok((id, false));
    }
    run_log::write(format_args!("桌面端安装优先方式 {PRIORITY}"));
    let id = install_in_order(PRIORITY, |method, fallback| match method {
        Method::Offline => offline(app, fallback),
        Method::Online => online(app, fallback),
    })?;
    Ok((id, true))
}

fn with_com<T, E: From<windows::core::Error>>(
    f: impl FnOnce() -> std::result::Result<T, E>,
) -> std::result::Result<T, E> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = f();
        CoUninitialize();
        result
    }
}

pub fn launch(id: &str, simplified_chinese: bool) -> Result<()> {
    // Match Electron's startup locale to the saved preference. Keep the
    // shortcut language-neutral so later changes in Settings are respected.
    let args = if simplified_chinese {
        w!("--lang=zh-CN")
    } else {
        PCWSTR::null()
    };
    with_com(|| unsafe {
        let mgr: IApplicationActivationManager =
            CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
        mgr.ActivateApplication(&HSTRING::from(id), args, AO_NONE)
    })
    .map(|_| ())
    .map_err(|error| {
        run_log::write(format_args!("激活失败 HRESULT {:#010x}", error.code().0));
        "配置已保存。桌面端启动失败，请重试启动。"
    })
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
        assert_eq!(offline_outcome(0), Ok(OfflineOutcome::Installed));
        assert_eq!(offline_outcome(20), Ok(OfflineOutcome::DownloadFailed));
        for code in [1, 21, 22, 23, 1223, u32::MAX] {
            assert!(offline_outcome(code).is_err());
        }
    }

    #[test]
    fn offline_events_only_expose_known_fields() {
        assert_eq!(offline_progress("catalog").unwrap().0, 32);
        assert_eq!(offline_progress("sync 3").unwrap().0, 32);
        assert!(offline_progress("sync 7").is_none());
        assert!(offline_progress("sync private").is_none());
        assert!(offline_progress("lookup").unwrap().1.contains("rg-adguard"));
        assert_eq!(offline_progress("digest").unwrap().0, 47);
        assert_eq!(offline_progress("package").unwrap().0, 33);
        assert!(
            offline_progress("retry package 3")
                .unwrap()
                .1
                .contains("3/3")
        );
        assert!(offline_progress("retry package 4").is_none());
        assert!(offline_progress("retry private 2").is_none());
        let (stage, detail) = offline_progress("bytes 1048576 2097152").unwrap();
        assert_eq!(stage, 39);
        assert!(detail.contains("1.0 / 2.0 MiB（50%）"));
        let (resumed, detail) = offline_progress("resume 1048576 2097152 2").unwrap();
        assert_eq!(resumed, stage);
        assert!(detail.contains("续传") && detail.contains("2/3"));
        assert!(offline_progress("resume 100 10 2").is_none());
        assert!(offline_progress("resume 100 1000 private").is_none());
        let (_, unknown) = offline_progress("bytes 1048576 -1").unwrap();
        assert!(unknown.contains("1.0 MiB"));
        assert!(!unknown.contains('%'));
        assert!(offline_progress("bytes 123 private").is_none());
        assert!(offline_progress("elevated C:\\Users\\someone").is_none());
        assert!(offline_progress("unexpected private text").is_none());
    }
}
