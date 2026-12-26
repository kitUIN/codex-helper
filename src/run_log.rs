use serde::Serialize;
use std::{
    env, fmt, fs,
    io::{self, Write},
    path::Path,
    process,
};
use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};

// Only pass fixed messages, step numbers and status codes. The user may share this file.
pub fn write(message: fmt::Arguments<'_>) -> bool {
    env::current_exe()
        .and_then(|exe| append(&exe, message))
        .is_ok()
}

fn append(exe: &Path, message: fmt::Arguments<'_>) -> io::Result<()> {
    let path = exe.with_extension("log");
    if path.is_symlink() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let mut t = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut t) };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} [PID {}] {message}\r\n",
        t.wYear,
        t.wMonth,
        t.wDay,
        t.wHour,
        t.wMinute,
        t.wSecond,
        t.wMilliseconds,
        process::id()
    );
    file.write_all(line.as_bytes())
}

#[derive(Serialize)]
pub struct Failure {
    pub message: &'static str,
    pub hint: &'static str,
}

pub fn failure(message: &'static str) -> Failure {
    let hint = if write(format_args!("失败：{message}")) {
        "如需帮助，请复制同目录下与助手同名的 .log 文件，发送给管理员。"
    } else {
        "无法在助手目录保存日志。如需帮助，请复制错误信息并发送给管理员。"
    };
    Failure { message, hint }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_beside_the_renamed_executable() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("配置助手.1 (2).exe");
        append(&exe, format_args!("开始")).unwrap();
        append(&exe, format_args!("失败")).unwrap();
        let log = fs::read_to_string(dir.path().join("配置助手.1 (2).log")).unwrap();
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("开始"));
        assert!(lines[1].ends_with("失败"));
    }

    #[test]
    fn reports_unwritable_log() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("helper.log")).unwrap();
        assert!(append(&dir.path().join("helper.exe"), format_args!("开始")).is_err());
    }
}
