//! The link generator is only a directory. Never send it a grant, account or cookie.
use super::store::PRODUCT;
use crate::{Result, run_log};
use base64::{Engine, engine::general_purpose::STANDARD};
use regex::Regex;
use reqwest::{blocking::Client, redirect::Policy};
use serde::Serialize;
use std::{
    io::Read,
    sync::{Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter};

const MAX_PAGE: u64 = 1024 * 1024;
const INVALID: &str = "请复制微软下载服务器上的 MSIX 链接地址。";
const EXPIRED: &str = "本次等待已结束，请返回助手查看安装状态。";
static WAITING: Mutex<Option<mpsc::Sender<Option<String>>>> = Mutex::new(None);

// Only the unelevated helper reads the adjacent file. The installer pins its
// exact digest before using the bytes. No local path goes to the elevated script.
pub(super) fn local_license() -> Option<String> {
    let path = std::env::current_exe()
        .ok()?
        .with_file_name("ChatGPT-License.xml");
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() != 2621 {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(2622)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() == 2621).then(|| STANDARD.encode(bytes))
}

// Preserve Microsoft's signed URL. The installer requires an independent
// Microsoft digest for HTTP, otherwise it enforces HTTPS.
fn microsoft_url(raw: &str) -> Result<String> {
    static CDN: OnceLock<Regex> = OnceLock::new();
    let raw = raw.trim();
    if raw.len() > 4096 || !raw.is_ascii() {
        return Err(INVALID);
    }
    let pattern = CDN.get_or_init(|| Regex::new(
        r"(?i)^https?://((?:[a-z0-9-]+\.)*dl\.delivery\.mp\.microsoft\.com/filestreamingservice/files/[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}(?:\?[a-z0-9._~%=&+/-]+)?)$"
    ).unwrap());
    pattern.is_match(raw).then(|| raw.to_owned()).ok_or(INVALID)
}

fn package_link(html: &str, arch: &str) -> Option<String> {
    let links = Regex::new(
        r#"(?i)<a\s+[^>]*?\bhref\s*=\s*["']([^"']+)["'][^>]*>\s*OpenAI\.Codex_([0-9.]+)_(x64|arm64)__2p2nqsd0c76g0\.msix\s*</a\s*>"#,
    ).unwrap();
    links
        .captures_iter(html)
        .filter_map(|item| {
            if !item[3].eq_ignore_ascii_case(arch) {
                return None;
            }
            let version: [u16; 4] = item[2]
                .split('.')
                .map(str::parse)
                .collect::<std::result::Result<Vec<_>, _>>()
                .ok()?
                .try_into()
                .ok()?;
            if version < [26, 1218, 0, 0] {
                return None;
            }
            let url = microsoft_url(&item[1].replace("&amp;", "&")).ok()?;
            Some((version, url))
        })
        .max_by_key(|entry| entry.0)
        .map(|entry| entry.1)
}

enum Lookup {
    Link(String),
    Verification,
    Unavailable,
}

fn lookup(arch: &str) -> Option<Lookup> {
    let client = Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .timeout(Duration::from_secs(12))
        .build()
        .ok()?;
    let response = client
        .post("https://store.rg-adguard.net/api/GetFiles")
        .form(&[
            ("type", "ProductId"),
            ("url", PRODUCT),
            ("ring", "Retail"),
            ("lang", "en-US"),
        ])
        .send()
        .ok()?;
    let status = response.status().as_u16();
    run_log::write(format_args!("备用站查询 HTTP {status}"));
    if response
        .headers()
        .get("cf-mitigated")
        .is_some_and(|v| v == "challenge")
        || matches!(status, 403 | 429)
    {
        return Some(Lookup::Verification);
    }
    if status != 200 {
        return None;
    }
    let mut html = String::new();
    response.take(MAX_PAGE + 1).read_to_string(&mut html).ok()?;
    if html.len() > MAX_PAGE as usize {
        return None;
    }
    if html.contains("cf_chl_opt") || html.contains("cf-turnstile") {
        return Some(Lookup::Verification);
    }
    Some(package_link(&html, arch).map_or(Lookup::Unavailable, Lookup::Link))
}

#[derive(Clone, Serialize)]
struct Prompt<'a> {
    product: &'static str,
    arch: &'a str,
    seconds: u64,
}

pub(super) fn resolve(app: &AppHandle, arch: &str) -> Option<String> {
    match lookup(arch).unwrap_or(Lookup::Unavailable) {
        Lookup::Link(url) => return Some(url),
        Lookup::Unavailable => {
            run_log::write(format_args!("备用站未返回合适的微软下载链接"));
            return None;
        }
        Lookup::Verification => {}
    }
    let (tx, rx) = mpsc::channel();
    *WAITING.lock().ok()? = Some(tx);
    let prompt = Prompt {
        product: PRODUCT,
        arch,
        seconds: 300,
    };
    run_log::write(format_args!("备用站需要浏览器确认，等待手动提供微软链接"));
    let mut result = None;
    if app.emit("backup-prompt", &prompt).is_ok() {
        let deadline = Instant::now() + Duration::from_secs(prompt.seconds);
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(remaining.min(Duration::from_secs(15))) {
                Ok(link) => {
                    result = link;
                    break;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    run_log::write(format_args!(
                        "等待手动提供微软链接，剩余 {} 秒",
                        deadline.saturating_duration_since(Instant::now()).as_secs()
                    ));
                }
            }
        }
    }
    WAITING.lock().ok()?.take();
    let _ = app.emit("backup-prompt", ());
    if result.is_none() {
        run_log::write(format_args!("已跳过备用站或等待超时"));
    }
    result
}

#[tauri::command]
pub(crate) fn open_backup_site() -> Result<()> {
    if WAITING.lock().map_err(|_| EXPIRED)?.is_none() {
        return Err(EXPIRED);
    }
    crate::open_page(
        "https://store.rg-adguard.net/",
        "无法打开浏览器，请手动访问 store.rg-adguard.net。",
    )
}

#[tauri::command]
pub(crate) fn submit_backup_link(link: Option<String>) -> Result<()> {
    let link = link.as_deref().map(microsoft_url).transpose()?;
    WAITING
        .lock()
        .map_err(|_| EXPIRED)?
        .take()
        .ok_or(EXPIRED)?
        .send(link)
        .map_err(|_| EXPIRED)
}

#[cfg(test)]
mod tests {
    use super::*;
    const FILE: &str = "https://tlu.dl.delivery.mp.microsoft.com/filestreamingservice/files/12345678-1234-1234-1234-123456789abc";

    #[test]
    fn accepts_only_microsoft_files_and_preserves_the_query() {
        let link = format!("{FILE}?P1=1&P4=abc%2B%3D");
        let http = link.replace("https:", "http:");
        assert_eq!(microsoft_url(&http).unwrap(), http);
        assert_eq!(microsoft_url(&link).unwrap(), link);
        for invalid in [
            FILE.replace(".com/", ".com.example.org/"),
            FILE.replace(".com/", ".com@localhost/"),
            FILE.replace(".com/", ".com:123/"),
            FILE.replace("files/", "files/../"),
            format!("{FILE}\nother"),
            format!("{FILE}?x=1#fragment"),
            format!("{FILE}?x={}", "a".repeat(4100)),
            "https://store.rg-adguard.net/".into(),
        ] {
            assert!(microsoft_url(&invalid).is_err());
        }
    }

    #[test]
    fn selects_latest_eligible_architecture_and_exact_package() {
        let html = format!(
            r#"
            <a href="{FILE}?v=10&amp;k=1">OpenAI.Codex_26.1218.10.0_x64__2p2nqsd0c76g0.msix</a>
            <a href="{FILE}?v=9">OpenAI.Codex_26.1218.9.0_x64__2p2nqsd0c76g0.msix</a>
            <a href="{FILE}?v=20">OpenAI.Codex_26.1218.20.0_arm64__2p2nqsd0c76g0.msix</a>
            <a href="{FILE}?v=30">OpenAI.Codex_26.1218.30.0_x64__2p2nqsd0c76g0.msix.blockmap</a>
            <a href="{FILE}?v=40">OpenAI.CodexBeta_26.1218.40.0_x64__2p2nqsd0c76g0.msix</a>
        "#
        );
        assert_eq!(
            package_link(&html, "x64").unwrap(),
            format!("{FILE}?v=10&k=1")
        );
        assert_eq!(
            package_link(&html, "arm64").unwrap(),
            format!("{FILE}?v=20")
        );
        assert!(package_link(&html.replace("26.1218.", "26.1217."), "x64").is_none());
    }

    #[test]
    fn invalid_input_does_not_consume_prompt_and_skip_closes_it() {
        let (tx, rx) = mpsc::channel();
        *WAITING.lock().unwrap() = Some(tx);
        assert_eq!(submit_backup_link(Some("invalid".into())), Err(INVALID));
        submit_backup_link(None).unwrap();
        assert_eq!(rx.recv().unwrap(), None);
        assert_eq!(submit_backup_link(Some(FILE.into())), Err(EXPIRED));
    }

    #[test]
    #[ignore = "queries the live public link generator without downloading a package"]
    fn live_lookup() {
        match lookup("x64") {
            Some(Lookup::Verification) => println!("verification required"),
            Some(Lookup::Link(_)) => println!("Microsoft CDN link received"),
            _ => panic!("no link or verification prompt"),
        }
    }
}
