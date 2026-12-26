use super::process;
use crate::{Result, progress, run_log};
use std::{env, path::PathBuf, process::Command, time::Duration};

const PRODUCT: &str = "9PLM9XGG6VKS";
const IDLE_LIMIT: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, PartialEq)]
pub(super) enum Outcome {
    Finished,
    Offline,
    TimedOut,
    Failed,
}

fn outcome(code: Option<u32>) -> Outcome {
    match code {
        Some(0) => Outcome::Finished,
        // Only definite network/source failures after WinGet has exited.
        Some(0x80072EE2 | 0x80072EE7 | 0x80072EFD | 0x80072EFE | 0x801901F7 | 0x8A15000F) => {
            Outcome::Offline
        }
        None => Outcome::TimedOut,
        _ => Outcome::Failed,
    }
}

fn percent(line: &str) -> Option<u8> {
    if let Some((prefix, _)) = line.rsplit_once('%') {
        let value = prefix
            .trim_end()
            .rsplit(|c: char| !c.is_ascii_digit())
            .next()?;
        return value.parse::<u8>().ok().filter(|&n| n <= 100);
    }
    // Some WinGet versions draw only "12.5 MB / 100 MB" during downloads.
    fn bytes(value: &str, unit: &str) -> Option<f64> {
        let scale = match unit.to_ascii_lowercase().as_str() {
            "b" => 1.,
            "kb" | "kib" => 1024.,
            "mb" | "mib" => 1024. * 1024.,
            "gb" | "gib" => 1024. * 1024. * 1024.,
            _ => return None,
        };
        Some(value.replace(',', ".").parse::<f64>().ok()? * scale)
    }
    let (left, right) = line.rsplit_once('/')?;
    let mut before = left.split_whitespace().rev();
    let mut after = right.split_whitespace();
    let unit = before.next()?;
    let done = bytes(before.next()?, unit)?;
    let total = bytes(after.next()?, after.next()?)?;
    (total.is_finite() && total > 0. && done >= 0. && done <= total)
        .then(|| (done / total * 100.) as u8)
}

#[derive(Default)]
struct Status {
    stage: u8,
    reported: Option<u8>,
}

impl Status {
    // Localized output is only a progress hint. Never use it to decide success or fallback.
    fn update(&mut self, line: &str) -> Option<(u8, String)> {
        let line = line.to_ascii_lowercase();
        if let Some((_, tail)) = line.split_once("0x")
            && let Some(code) = tail.get(..8).and_then(|s| u32::from_str_radix(s, 16).ok())
        {
            run_log::write(format_args!("WinGet 报告错误码 0x{code:08X}"));
        }
        let (stage, message) =
            if line.contains("successfully installed") || line.contains("已成功安装") {
                (42, "Microsoft Store 已报告安装成功，正在等待安装程序退出…")
            } else if line.contains("正在安装") || line.contains("installing package") {
                (37, "Microsoft Store 正在安装桌面端，请保持联网。")
            } else if line.contains("downloading") || line.contains("正在下载") {
                (35, "Microsoft Store 正在下载桌面端…")
            } else if line.contains("acquisition") || line.contains("正在请求获取") {
                (34, "正在向 Microsoft Store 请求应用许可…")
            } else if line.contains("starting package install") || line.contains("启动程序包安装")
            {
                (33, "已向 Microsoft Store 提交安装请求，正在等待商店响应…")
            } else if line.contains(&PRODUCT.to_ascii_lowercase()) {
                (32, "已在 Microsoft Store 找到 ChatGPT，正在准备安装…")
            } else {
                (0, "")
            };
        if stage > self.stage {
            self.stage = stage;
            self.reported = None;
            return Some((stage, message.into()));
        }
        let value = percent(&line)?;
        if self.stage >= 42 || self.reported.is_some_and(|previous| value <= previous) {
            return None;
        }
        self.reported = Some(value);
        Some((
            match self.stage {
                35 => 35 + value / 100,
                37 => 37 + value / 20,
                _ => self.stage.max(30),
            },
            format!("正在通过 Microsoft Store 安装，WinGet 当前任务进度 {value}%。"),
        ))
    }
}

pub(super) fn install(app: &tauri::AppHandle) -> Result<Outcome> {
    progress(
        app,
        1,
        30,
        "正在连接 Microsoft Store 查找 ChatGPT，可能需要几分钟。",
    );
    let winget = PathBuf::from(env::var_os("LOCALAPPDATA").ok_or("无法定位 WinGet。")?)
        .join("Microsoft/WindowsApps/winget.exe");
    if matches!(winget.try_exists(), Ok(false)) {
        run_log::write(format_args!("未找到 WinGet，改用离线安装"));
        return Ok(Outcome::Offline);
    }
    run_log::write(format_args!("WinGet install，源 msstore，商品 {PRODUCT}"));
    let mut command = Command::new(winget);
    command.args([
        "install",
        "--id",
        PRODUCT,
        "--exact",
        "--source",
        "msstore",
        "--accept-source-agreements",
        "--accept-package-agreements",
        "--disable-interactivity",
    ]);
    let mut status = Status::default();
    let code = process::run(command, "WinGet", IDLE_LIMIT, |line| {
        if let Some((step, message)) = status.update(line) {
            progress(app, 1, step, &message);
            return true;
        }
        false
    })?;
    let result = outcome(code);
    if result == Outcome::Offline {
        run_log::write(format_args!(
            "WinGet 已退出，遇到商店网络或源错误，复查后可使用离线包"
        ));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_definite_source_errors_allow_offline_install() {
        assert_eq!(outcome(Some(0)), Outcome::Finished);
        assert_eq!(outcome(Some(0x80072EE7)), Outcome::Offline);
        assert_eq!(outcome(Some(0x8A15000F)), Outcome::Offline);
        assert_eq!(outcome(Some(0x800704C7)), Outcome::Failed);
        assert_eq!(outcome(Some(1)), Outcome::Failed);
        assert_eq!(outcome(None), Outcome::TimedOut);
    }

    #[test]
    fn store_progress_ignores_spinners_repeats_and_raw_text() {
        let mut status = Status::default();
        assert!(status.update("  /  ").is_none());
        assert_eq!(
            status.update("已找到 ChatGPT [9PLM9XGG6VKS]").unwrap().0,
            32
        );
        assert_eq!(status.update("正在启动程序包安装...").unwrap().0, 33);
        assert_eq!(status.update("Downloading").unwrap().0, 35);
        assert_eq!(percent("███  512 KB / 2.00 MB"), Some(25));
        assert_eq!(percent("███  12,5 MB / 50 MB"), Some(25));
        assert_eq!(percent("0 MB / 0 MB"), None);
        let (stage, message) = status.update("private text █████  45%").unwrap();
        assert_eq!(stage, 35);
        assert!(message.contains("45%"));
        assert!(!message.contains("private"));
        assert!(status.update("45%").is_none());
        assert!(status.update("101%").is_none());
        assert_eq!(status.update("正在安装").unwrap().0, 37);
        assert_eq!(status.update("80%").unwrap().0, 41);
        assert_eq!(status.update("Successfully installed").unwrap().0, 42);
    }

    #[test]
    #[ignore = "queries the live Store catalog without installing"]
    fn query_store() {
        let path = PathBuf::from(env::var_os("LOCALAPPDATA").unwrap())
            .join("Microsoft/WindowsApps/winget.exe");
        assert!(path.try_exists().unwrap());
        let mut command = Command::new(path);
        command.args([
            "show",
            "--id",
            PRODUCT,
            "--exact",
            "--source",
            "msstore",
            "--disable-interactivity",
        ]);
        let mut status = Status::default();
        let code = process::run(command, "WinGet show", Duration::from_secs(20), |line| {
            status.update(line).is_some()
        })
        .unwrap();
        assert_eq!(code, Some(0));
        assert_eq!(status.stage, 32);
    }
}
