#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod config;
mod desktop;
mod run_log;
mod secure;

use config::Policy;
use reqwest::{blocking::Client, redirect::Policy as Redirect};
use serde::{Deserialize, Serialize};
use std::{env, fs, path::PathBuf, sync::Mutex, thread, time::Duration};
use tauri::{AppHandle, Emitter};
use windows_sys::{Win32::UI::WindowsAndMessaging::*, w};
use zeroize::Zeroizing;
type Result<T> = std::result::Result<T, &'static str>;
const ARCH: &str = if cfg!(target_arch = "aarch64") {
    "arm64"
} else {
    "x64"
};
const NETWORK: &str = "暂时无法连接配置服务，请稍后重试。";
const EXPIRED: &str = "授权已过期，请重新下载助手。";
const NEED_CHECK: &str = "请重新验证授权。";
const LOCAL: &str = "无法访问当前用户的本机数据目录。";
#[derive(Serialize, Clone)]
struct Progress<'a> {
    step: u8,
    percent: u8,
    detail: &'a str,
    store: bool,
}
fn progress(app: &AppHandle, step: u8, percent: u8, detail: &str) {
    emit_progress(app, step, percent, detail, false);
}
fn emit_progress(app: &AppHandle, step: u8, percent: u8, detail: &str, store: bool) {
    run_log::write(format_args!("[{percent}%] {detail}"));
    let _ = app.emit(
        "progress",
        Progress {
            step,
            percent,
            detail,
            store,
        },
    );
}
#[derive(Deserialize)]
struct Response<T> {
    success: bool,
    data: Option<T>,
}
#[derive(Deserialize)]
struct Check {
    expires_unix: i64,
    server_unix: i64,
}
struct Session {
    client: Client,
    bootstrap: secure::Bootstrap,
    instance: Zeroizing<String>,
}
impl Session {
    fn request<T: serde::de::DeserializeOwned>(&self, phase: &'static str) -> Result<T> {
        let body = serde_json::json!({"phase":phase,"client_version":env!("CARGO_PKG_VERSION"),"arch":ARCH});
        for attempt in 0..3 {
            let result = self
                .client
                .post(format!("{}/api/codex-helper/config", self.bootstrap.origin))
                .bearer_auth(&*self.bootstrap.grant)
                .header("X-Helper-Instance", self.instance.as_str())
                .json(&body)
                .send();
            let mut delay = 1 << attempt;
            if let Ok(response) = result {
                run_log::write(format_args!(
                    "{phase} #{} HTTP {}",
                    attempt + 1,
                    response.status().as_u16()
                ));
                match response.status().as_u16() {
                    200 => {
                        let reply: Response<T> =
                            response.json().map_err(|_| "服务端配置格式错误。")?;
                        if reply.success {
                            return reply.data.ok_or("配置数据缺失。");
                        }
                        return Err("服务端未批准本次配置。");
                    }
                    410 => return Err(EXPIRED),
                    409 => {
                        #[derive(Deserialize)]
                        struct Failure {
                            code: String,
                        }
                        if response
                            .json::<Failure>()
                            .is_ok_and(|failure| failure.code == "check_required")
                        {
                            return Err(NEED_CHECK);
                        }
                        return Err("此授权已被另一台设备使用，请重新下载。");
                    }
                    429 | 500..=599 => {
                        if let Some(seconds) = response
                            .headers()
                            .get("retry-after")
                            .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                        {
                            delay = seconds.clamp(1, 10)
                        }
                    }
                    _ => return Err("授权被拒绝，请确认令牌、模型和站点后重新下载。"),
                }
            } else {
                run_log::write(format_args!("{phase} #{} 请求发送失败", attempt + 1));
            }
            if attempt < 2 {
                run_log::write(format_args!("{delay} 秒后重试"));
                thread::sleep(Duration::from_secs(delay))
            }
        }
        Err(NETWORK)
    }
}

struct Setup {
    installed_by_helper: bool,
    launch: Option<Launch>,
}

struct Launch {
    id: String,
    simplified_chinese: bool,
    language_cached: bool,
    shortcut_ready: bool,
}

#[derive(Serialize)]
enum Outcome {
    LanguageOffline,
    Launched,
}

static SETUP: Mutex<Setup> = Mutex::new(Setup {
    installed_by_helper: false,
    launch: None,
});

fn run(app: AppHandle, skip_language_check: bool) -> Result<Outcome> {
    let mut setup = SETUP.try_lock().map_err(|_| "助手正在运行。")?;
    if setup.launch.is_none() {
        progress(&app, 0, 5, "正在验证中转站授权并检查密钥状态");
        let bootstrap = secure::bootstrap()?;
        let home = env::var_os("CODEX_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(".codex")))
            .ok_or(LOCAL)?;
        if !home.is_absolute() {
            return Err(LOCAL);
        }
        let dir = PathBuf::from(env::var_os("LOCALAPPDATA").ok_or(LOCAL)?).join("CodexHelper");
        fs::create_dir_all(&dir).map_err(|_| LOCAL)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("lock"))
            .map_err(|_| LOCAL)?;
        fs2::FileExt::try_lock_exclusive(&lock).map_err(|_| "另一个助手正在配置，请稍后重试。")?;
        let instance = secure::instance(&dir, &bootstrap.grant)?;
        let client = Client::builder()
            .https_only(true)
            .redirect(Redirect::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| NETWORK)?;
        let session = Session {
            client,
            bootstrap,
            instance,
        };
        let check: Check = match session.request("check") {
            Err(EXPIRED) => {
                secure::forget(&dir, &session.bootstrap.grant);
                return Err(EXPIRED);
            }
            other => other?,
        };
        secure::remember_expiry(
            &dir,
            &session.bootstrap.grant,
            check.expires_unix,
            check.server_unix,
        )?;
        progress(&app, 1, 20, "正在检查桌面端版本…");
        let (id, newly_installed) = desktop::prepare(&app)?;
        // A retry after a failed apply request will now detect the app as installed.
        setup.installed_by_helper |= newly_installed;
        progress(&app, 2, 60, "正在获取本地编程所用的模型和供应商设置…");
        let policy: Policy = match session.request("apply") {
            Err(NEED_CHECK) => {
                session.request::<Check>("check")?;
                session.request("apply")?
            }
            result => result?,
        };
        let state = dir.join(secure::hash(home.as_os_str().as_encoded_bytes()));
        fs::create_dir_all(&state).map_err(|_| LOCAL)?;
        progress(&app, 3, 80, "正在验证并保存供应商配置…");
        let settings = config::apply(
            &home,
            &state,
            &session.bootstrap.origin,
            &policy,
            setup.installed_by_helper,
        )?;
        let language_cached = if setup.installed_by_helper {
            run_log::write(format_args!("本次安装已将桌面端语言设为简体中文"));
            desktop::locale::prepare()
        } else {
            run_log::write(format_args!("桌面端已安装，保留现有语言设置"));
            false
        };
        progress(&app, 4, 86, "正在检查桌面快捷方式…");
        let shortcut_ready = desktop::shortcut::ensure(&app, &id);
        setup.launch = Some(Launch {
            id,
            simplified_chinese: settings.simplified_chinese,
            language_cached,
            shortcut_ready,
        });
    }
    let launch = setup.launch.as_ref().unwrap();
    if launch.simplified_chinese && !launch.language_cached && !skip_language_check {
        progress(&app, 4, 90, "已设置简体中文，正在检查桌面端语言服务连接…");
        if !desktop::locale::service_reachable() {
            return Ok(Outcome::LanguageOffline);
        }
    }
    progress(&app, 4, 95, "正在请求 Windows 启动应用…");
    desktop::launch(&launch.id, launch.simplified_chinese)?;
    progress(
        &app,
        5,
        100,
        if launch.shortcut_ready {
            "已发送启动请求。若桌面端已在运行，请重启以加载新配置。"
        } else {
            "已发送启动请求。桌面快捷方式未能创建，可从开始菜单打开 ChatGPT。"
        },
    );
    thread::sleep(Duration::from_millis(if launch.shortcut_ready {
        950
    } else {
        3500
    }));
    app.exit(0);
    Ok(Outcome::Launched)
}
#[tauri::command]
async fn setup(
    app: AppHandle,
    skip_language_check: bool,
) -> std::result::Result<Outcome, run_log::Failure> {
    tauri::async_runtime::spawn_blocking(move || run(app, skip_language_check))
        .await
        .unwrap_or(Err("配置中断，请重试。"))
        .map_err(run_log::failure)
}

#[tauri::command]
fn open_store_downloads() -> Result<()> {
    open_page(
        "ms-windows-store://downloadsandupdates",
        "无法打开 Microsoft Store，请从开始菜单手动打开商店。",
    )
}

fn open_page(uri: &'static str, failure: &'static str) -> Result<()> {
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_ASYNCOK, SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW, ShellExecuteExW,
    };

    // The commands above only accept fixed, built-in destinations.
    let uri: Vec<_> = uri.encode_utf16().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_ASYNCOK | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: uri.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let code = std::io::Error::last_os_error().raw_os_error();
        run_log::write(format_args!("{failure} 系统错误码 {code:?}"));
        return Err(failure);
    }
    Ok(())
}

fn main() {
    run_log::write(format_args!(
        "启动配置助手 v{} ({})",
        env!("CARGO_PKG_VERSION"),
        env::consts::ARCH
    ));
    if tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            setup,
            open_store_downloads,
            desktop::backup::open_backup_site,
            desktop::backup::submit_backup_link
        ])
        .run(tauri::generate_context!())
        .is_err()
    {
        let failure =
            run_log::failure("无法打开助手，请检查或修复 Microsoft Edge WebView2 运行时。");
        let text: Vec<u16> = format!("{}\n\n{}\0", failure.message, failure.hint)
            .encode_utf16()
            .collect();
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                w!("ChatGPT 配置助手"),
                MB_ICONERROR,
            );
        }
    }
}
