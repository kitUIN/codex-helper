use crate::{Result, run_log};
use std::{
    fs::File,
    io::{self, Read},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Command, Stdio},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_CANCELLED, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND},
        System::{Pipes::*, Threading::*},
        UI::Shell::*,
    },
    w,
};

const HEARTBEAT: Duration = Duration::from_secs(15);
const FAILED: &str = "无法运行安装或检测命令，请检查 Windows 系统权限。";

fn failure(name: &str, error: io::Error) -> &'static str {
    run_log::write(format_args!(
        "{name} 进程错误 {:?}，系统错误码 {:?}",
        error.kind(),
        error.raw_os_error()
    ));
    FAILED
}

// WinGet redraws progress with CR. Discard long lines and never log raw child output.
#[derive(Default)]
struct Lines(Vec<u8>);

impl Lines {
    fn feed(&mut self, data: &[u8], on_line: &mut impl FnMut(&str) -> bool) -> bool {
        let mut changed = false;
        for &byte in data {
            match byte {
                b'\r' | b'\n' => {
                    if !self.0.is_empty() && self.0.len() <= 4096 {
                        changed |= on_line(&String::from_utf8_lossy(&self.0));
                    }
                    self.0.clear();
                }
                _ if self.0.len() <= 4096 => self.0.push(byte),
                _ => {}
            }
        }
        changed
    }
}

fn monitor(
    process: &impl AsRawHandle,
    mut pipe: impl Read + AsRawHandle,
    name: &str,
    idle_limit: Option<Duration>,
    mut on_line: impl FnMut(&str) -> bool,
) -> Result<Option<u32>> {
    let start = Instant::now();
    let mut last_change = start;
    let mut last_log = start;
    let mut lines = Lines::default();
    let mut output_bytes = 0u64;
    // Both handles stay owned by the caller or this function until monitoring ends.
    let handle = process.as_raw_handle();
    let pid = unsafe { GetProcessId(handle) };
    run_log::write(format_args!("{name} 已启动，PID {pid}"));
    loop {
        let done = match unsafe { WaitForSingleObject(handle, 200) } {
            WAIT_OBJECT_0 => true,
            WAIT_TIMEOUT => false,
            _ => return Err(failure(name, io::Error::last_os_error())),
        };
        // Only read buffered bytes. An inherited writer may outlive the monitored process.
        let mut available = 0;
        unsafe {
            PeekNamedPipe(
                pipe.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        };
        let mut buf = [0; 4096];
        while available > 0 {
            let size = buf.len().min(available as usize);
            let Ok(n @ 1..) = pipe.read(&mut buf[..size]) else {
                break;
            };
            available -= n as u32;
            output_bytes += n as u64;
            if lines.feed(&buf[..n], &mut on_line) {
                last_change = Instant::now();
            }
        }
        if done {
            lines.feed(b"\n", &mut on_line);
            let mut code = 0;
            if unsafe { GetExitCodeProcess(handle, &mut code) } == 0 {
                return Err(failure(name, io::Error::last_os_error()));
            }
            run_log::write(format_args!(
                "{name} 退出码 0x{code:08X}，耗时 {} ms",
                start.elapsed().as_millis()
            ));
            return Ok(Some(code));
        }
        if last_log.elapsed() >= HEARTBEAT {
            run_log::write(format_args!(
                "{name} 仍在运行，已用 {} 秒，距上次进度 {} 秒，已收到 {output_bytes} 字节输出",
                start.elapsed().as_secs(),
                last_change.elapsed().as_secs()
            ));
            last_log = Instant::now();
        }
        if idle_limit.is_some_and(|limit| last_change.elapsed() >= limit) {
            run_log::write(format_args!(
                "{name} 已有 {} 秒无新进度，停止等待",
                last_change.elapsed().as_secs()
            ));
            return Ok(None);
        }
    }
}

pub(super) fn run(
    mut command: Command,
    name: &str,
    idle_limit: Duration,
    on_line: impl FnMut(&str) -> bool,
) -> Result<Option<u32>> {
    let io_error = |e| failure(name, e);
    let (reader, writer) = io::pipe().map_err(io_error)?;
    let mut child = command
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(writer.try_clone().map_err(io_error)?)
        .stderr(writer)
        .spawn()
        .map_err(io_error)?;
    drop(command);
    let status = monitor(&child, reader, name, Some(idle_limit), on_line)?;
    if status.is_none() {
        child.kill().map_err(io_error)?;
        let exit = child.wait().map_err(io_error)?;
        run_log::write(format_args!("{name} 超时后已结束，{exit}"));
    }
    Ok(status)
}

// Only the embedded installer and a random pipe name cross the elevation boundary.
// The pipe is local and one-way. Its contents never determine installation success.
pub(super) fn install_offline(on_line: impl FnMut(&str) -> bool) -> Result<u32> {
    installer(include_str!("../offline.ps1"), true, on_line)
}

fn installer(script: &str, elevate: bool, mut on_line: impl FnMut(&str) -> bool) -> Result<u32> {
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| FAILED)?;
    let name = format!("CodexHelper-{:032x}", u128::from_le_bytes(random));
    let path: Vec<_> = format!(r"\\.\pipe\{name}")
        .encode_utf16()
        .chain([0])
        .collect();
    // A new pipe instance starts listening immediately. Only the client can write.
    let pipe = unsafe {
        CreateNamedPipeW(
            path.as_ptr(),
            PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_REJECT_REMOTE_CLIENTS,
            1,
            0,
            65536,
            0,
            null(),
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(failure("离线进度", io::Error::last_os_error()));
    }
    let reader = unsafe { File::from_raw_handle(pipe) };
    let exe: Vec<_> = super::powershell_path()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let args: Vec<_> = format!(
        "-NoLogo -NoProfile -NonInteractive -Command \"$name='{name}'\n{}\"",
        script.replace('"', "\\\"")
    )
    .encode_utf16()
    .chain([0])
    .collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: if elevate { w!("runas") } else { w!("open") },
        lpFile: exe.as_ptr(),
        lpParameters: args.as_ptr(),
        ..Default::default()
    };
    // The backing strings stay alive through ShellExecuteExW. Take ownership of hProcess.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            return Err("已取消管理员授权，未开始离线安装。");
        }
        return Err(failure("离线安装", error));
    }
    if info.hProcess.is_null() {
        return Err(FAILED);
    }
    let child = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    on_line("elevated");
    // Never terminate an elevated deployment while Windows may be applying the package.
    monitor(&child, reader, "离线安装 PowerShell", None, on_line)?.ok_or(FAILED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_redraws_and_partial_lines() {
        let mut lines = Lines::default();
        let mut output = Vec::new();
        for data in [b"1%\r2".as_slice(), b"0%\r\n", &[b'x'; 5000], b"\nlast\n"] {
            lines.feed(data, &mut |line| {
                output.push(line.to_owned());
                true
            });
        }
        assert_eq!(output, ["1%", "20%", "last"]);
    }

    #[test]
    fn stops_silent_child() {
        let cmd = super::super::powershell("Start-Sleep -Seconds 20").unwrap();
        let code = run(cmd, "测试等待", Duration::from_millis(500), |_| false).unwrap();
        assert_eq!(code, None);
    }

    #[test]
    fn offline_relay_reports_stages_and_exit_code_without_elevation() {
        // Keep the real event relay, but never request elevation or install anything.
        let (client, _) = include_str!("../offline.ps1")
            .split_once("$arch =")
            .unwrap();
        let mock = format!("{client}\nSend-Stage 'package'\nSend-Stage \"bytes 123 456\"\nexit 42");
        let mut output = vec![];
        let code = installer(&mock, false, |line| {
            output.push(line.to_owned());
            true
        })
        .unwrap();
        assert_eq!(code, 42, "{output:?}");
        assert_eq!(output[0], "elevated");
        assert_eq!(&output[1..], &["package", "bytes 123 456"]);
    }
}
