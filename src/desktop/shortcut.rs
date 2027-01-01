use crate::run_log;
use std::{io, path::Path};
use tauri::Manager;
use windows::{
    Win32::{System::Com::*, UI::Shell::*},
    core::{HSTRING, Interface},
};

const NAME: &str = "ChatGPT.lnk";

// Use the registered AppsFolder item so Windows supplies the icon and the
// shortcut survives package updates that move ChatGPT.exe to another directory.
fn create_if_missing(desktop: &Path, id: &str) -> io::Result<bool> {
    let path = desktop.join(NAME);
    if path.try_exists()? {
        return Ok(false);
    }
    let target = HSTRING::from(format!(r"shell:AppsFolder\{id}"));
    let tmp = tempfile::Builder::new()
        .suffix(".lnk")
        .tempfile_in(desktop)?
        .into_temp_path();
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let mut pidl = std::ptr::null_mut();
        SHParseDisplayName(&target, None, &mut pidl, 0, None)?;
        let result = link.SetIDList(pidl);
        CoTaskMemFree(Some(pidl.cast()));
        result?;
        link.cast::<IPersistFile>()?
            .Save(&HSTRING::from(tmp.as_os_str()), false)?;
    }
    match tmp.persist_noclobber(path) {
        Ok(()) => Ok(true),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.error),
    }
}

pub(crate) fn ensure(app: &tauri::AppHandle, id: &str) -> bool {
    let Ok(desktop) = app.path().desktop_dir() else {
        run_log::write(format_args!("无法定位当前用户的桌面目录"));
        return false;
    };
    match super::with_com(|| create_if_missing(&desktop, id)) {
        Ok(created) => {
            let status = if created {
                "已创建"
            } else {
                "保留同名文件"
            };
            run_log::write(format_args!("桌面快捷方式：{status}"));
            true
        }
        Err(error) => {
            run_log::write(format_args!(
                "创建桌面快捷方式失败，错误码 {:?}",
                error.raw_os_error()
            ));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn keeps_existing_desktop_file() {
        let desktop = tempfile::tempdir().unwrap();
        let path = desktop.path().join(NAME);
        fs::write(&path, b"user shortcut").unwrap();
        assert!(!create_if_missing(desktop.path(), "unused").unwrap());
        assert_eq!(fs::read(path).unwrap(), b"user shortcut");
    }

    #[test]
    fn shortcut_resolves_to_registered_app_when_installed() {
        let Some(id) = super::super::installed().unwrap() else {
            return;
        };
        let desktop = tempfile::Builder::new()
            .prefix("测试 桌面")
            .tempdir()
            .unwrap();
        super::super::with_com(|| -> io::Result<()> {
            assert!(create_if_missing(desktop.path(), &id)?);
            assert!(!create_if_missing(desktop.path(), &id)?);
            unsafe {
                let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                let path = desktop.path().join(NAME);
                link.cast::<IPersistFile>()?
                    .Load(&HSTRING::from(path.as_path()), STGM_READ)?;
                let pidl = link.GetIDList()?;
                let actual = SHCreateItemFromIDList::<IShellItem>(pidl);
                CoTaskMemFree(Some(pidl.cast()));
                let target = HSTRING::from(format!(r"shell:AppsFolder\{id}"));
                let expected: IShellItem = SHCreateItemFromParsingName(&target, None)?;
                assert_eq!(actual?.Compare(&expected, SICHINT_CANONICAL.0 as u32)?, 0);
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(fs::read_dir(desktop.path()).unwrap().count(), 1);
    }
}
