use crate::{Result, run_log};
use std::{
    fs::File,
    io::{self, Read, Write},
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
        Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX},
        System::{Pipes::*, Threading::*},
        UI::Shell::*,
    },
    w,
};

const HEARTBEAT: Duration = Duration::from_secs(15);
const FAILED: &str = "无法运行安装或检测命令，请检查 Windows 系统权限。";
// Do not source files from the user's download directory when elevated.
const OFFLINE_SCRIPT: &str = concat!(
    include_str!("../../scripts/store-catalog.ps1"),
    "\n",
    include_str!("../offline.ps1")
);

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

// Only the fixed script and a random pipe name go on the elevated command line.
pub(super) fn install_offline(
    app: &tauri::AppHandle,
    on_line: impl FnMut(&str) -> bool,
) -> Result<u32> {
    installer(
        OFFLINE_SCRIPT,
        true,
        |arch| super::backup::resolve(app, arch),
        on_line,
    )
}

fn installer(
    script: &str,
    elevate: bool,
    resolve: impl FnOnce(&str) -> Option<String>,
    mut on_line: impl FnMut(&str) -> bool,
) -> Result<u32> {
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| FAILED)?;
    let name = format!("CodexHelper-{:032x}", u128::from_le_bytes(random));
    let path: Vec<_> = format!(r"\\.\pipe\{name}")
        .encode_utf16()
        .chain([0])
        .collect();
    // The local installer reports progress and may request a license and a CDN link.
    let pipe = unsafe {
        CreateNamedPipeW(
            path.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_REJECT_REMOTE_CLIENTS,
            1,
            8192,
            65536,
            0,
            null(),
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(failure("离线进度", io::Error::last_os_error()));
    }
    let reader = unsafe { File::from_raw_handle(pipe) };
    let mut reply = reader.try_clone().map_err(|e| failure("离线进度", e))?;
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
    let child_pid = unsafe { GetProcessId(child.as_raw_handle()) };
    let mut resolver = Some(resolve);
    on_line("elevated");
    // Never terminate an elevated deployment while Windows may be applying the package.
    monitor(&child, reader, "离线安装 PowerShell", None, |line| {
        if matches!(line, "local-license" | "backup x64" | "backup arm64") {
            let mut pid = 0;
            if unsafe { GetNamedPipeClientProcessId(reply.as_raw_handle(), &mut pid) } == 0
                || pid == 0
                || pid != child_pid
            {
                return false;
            }
            let response = if let Some(arch) = line.strip_prefix("backup ") {
                on_line("lookup");
                resolver.take().and_then(|f| f(arch))
            } else {
                on_line("local-license");
                super::backup::local_license()
            }
            .unwrap_or_default();
            if writeln!(reply, "{response}").is_err() {
                run_log::write(format_args!("传递备用下载信息失败"));
            }
            return true;
        }
        on_line(line)
    })?
    .ok_or(FAILED)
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
        let (client, deployment) = OFFLINE_SCRIPT.split_once("$arch =").unwrap();
        // Exercise the full command line length and PowerShell parsing, without deploying.
        let mock = format!(
            "{client}\nif ($false) {{ $arch = {deployment}\n}}\nSend-Stage 'package'\nSend-Stage \"bytes 123 456\"\nexit 42"
        );
        let mut output = vec![];
        let code = installer(
            &mock,
            false,
            |_| None,
            |line| {
                output.push(line.to_owned());
                true
            },
        )
        .unwrap();
        assert_eq!(code, 42, "{output:?}");
        assert_eq!(output[0], "elevated");
        assert_eq!(&output[1..], &["package", "bytes 123 456"]);
    }

    #[test]
    fn installer_receives_backup_as_data_and_rejects_other_hosts() {
        let (client, _) = OFFLINE_SCRIPT.split_once("$arch =").unwrap();
        let mock = format!("{client}\ntry {{ $url = Request-Backup 'x64'; if ($url.EndsWith('?P1=1&P4=a%2Fb')) {{ exit 0 }} }} catch {{ exit 20 }}\nexit 1").replace("330000", "3000");
        let good = "https://tlu.dl.delivery.mp.microsoft.com/filestreamingservice/files/12345678-1234-1234-1234-123456789abc?P1=1&P4=a%2Fb";
        for (url, expected) in [
            (Some(good), 0),
            (Some("https://example.org/?P1=1&P4=a%2Fb"), 20),
            (None, 20),
        ] {
            let mut asked = false;
            let result = installer(
                &mock,
                false,
                |arch| {
                    assert_eq!(arch, "x64");
                    asked = true;
                    url.map(String::from)
                },
                |_| false,
            );
            assert!(asked);
            assert_eq!(result, Ok(expected));
        }
    }

    #[test]
    fn microsoft_first_then_backup_only_on_lookup_or_download_failure() {
        let (client, _) = OFFLINE_SCRIPT.split_once("$arch =").unwrap();
        // Mock only the network boundary. Exercise the same PowerShell control
        // flow and digest verification used by the elevated installer.
        let script = format!(
            "{client}\n{}",
            r#"
$file = '12345678-1234-1234-1234-123456789abc'
$linkBase = "http://tlu.dl.delivery.mp.microsoft.com/filestreamingservice/files/$file"
$info = @{ Size = 3; SHA256 = 'ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0='; FileId = "$file.msix" }
function Get-StorePackage($a) {
    Send-Stage 'catalog'
    if ($mode -in @('missing', 'nohash')) { throw 'catalog offline' }
    return $info
}
function Get-StoreLink($p) { return "${linkBase}?primary" }
function Request-Backup($a) { Send-Stage 'backup-request'; return "${linkBase}?backup" }
function Get-BackupMetadata($id, $a) {
    if ($mode -eq 'nohash') { throw 'unavailable' }
    if ($id -eq $info.FileId -and $a -eq 'x64') { return $info }
}
function Receive-Package($url, $path) {
    if ($url.EndsWith('?primary')) {
        if ($mode -eq 'network') { throw [Net.WebException]::new('network') }
        if ($mode -eq 'disk') { throw [IO.IOException]::new('disk') }
    }
    if ($url.StartsWith('https:')) { Send-Stage 'secure' }
    [IO.File]::WriteAllText($path, 'abc')
}
$path = [IO.Path]::GetTempFileName()
try {
    foreach ($mode in 'success','network','missing','nohash','disk','tampered') {
        Send-Stage $mode
        try {
            $p = Receive-StorePackage 'x64' $path
            if ($mode -eq 'tampered') { [IO.File]::WriteAllText($path, 'abd') }
            if ($p) { Confirm-PackageHash $path $p }
        } catch {
            if ($mode -notin @('disk','tampered')) { throw }
            Send-Stage 'stopped'
        }
    }
} finally { Remove-Item -LiteralPath $path }
exit 0
"#
        );
        let mut events = vec![];
        let code = installer(
            &script,
            false,
            |_| panic!("unexpected real backup query"),
            |line| {
                events.push(line.split_whitespace().next().unwrap().to_owned());
                true
            },
        )
        .unwrap();
        assert_eq!(code, 0, "{events:?}");
        assert_eq!(
            events.join(" "),
            concat!(
                "elevated success catalog package digest ",
                "network catalog package download-error backup-request cdn digest ",
                "missing catalog lookup-error backup-request metadata cdn digest ",
                "nohash catalog lookup-error backup-request metadata https-only cdn secure ",
                "disk catalog package stopped tampered catalog package digest stopped"
            )
        );
    }

    #[test]
    #[ignore = "queries Microsoft Store and samples each architecture without deploying"]
    fn live_store_catalog() {
        let (client, _) = OFFLINE_SCRIPT.split_once("$arch =").unwrap();
        let script = format!(
            "{client}\n{}",
            r#"
foreach ($a in 'x64','arm64') {
    $p = Get-StorePackage $a
    $url = Get-StoreLink $p
    $backup = Get-BackupMetadata $p.FileId $a
    if (!$backup -or $backup.SHA256 -cne $p.SHA256 -or $backup.Size -ne $p.Size) { exit 2 }
    $request = [Net.HttpWebRequest]::Create($url)
    $request.AllowAutoRedirect = $false
    $request.Timeout = $request.ReadWriteTimeout = 20000
    $request.AddRange(0,1023)
    $response = $request.GetResponse()
    try {
        if ($response.StatusCode -ne 206 -or $response.ContentLength -ne 1024) { exit 3 }
        $stream = $response.GetResponseStream()
        if ($stream.ReadByte() -ne 80 -or $stream.ReadByte() -ne 75) { exit 4 }
        Send-Stage $a
    } finally { $response.Dispose() }
}
exit 0
"#
        );
        let mut stages = vec![];
        let code = installer(
            &script,
            false,
            |_| None,
            |line| {
                stages.push(line.to_owned());
                true
            },
        )
        .unwrap();
        assert_eq!(code, 0, "{stages:?}");
        for arch in ["x64", "arm64"] {
            assert!(stages.iter().any(|s| s == arch));
        }
    }

    #[test]
    fn offline_requests_retry_only_transient_errors() {
        let (client, _) = OFFLINE_SCRIPT.split_once("$arch =").unwrap();
        let mut mock = client.replace("Start-Sleep -Seconds $attempt", "");
        mock.push_str(r#"
$script:count = 0
Invoke-DownloadRequest {
    if (++$script:count -lt 2) { throw [Net.WebException]::new('test', [Net.WebExceptionStatus]::Timeout) }
    Send-Stage 'ready'
}
try {
    Invoke-DownloadRequest { throw [Net.WebException]::new('test', [Net.WebExceptionStatus]::ConnectFailure) }
    exit 9
} catch { Send-Stage 'exhausted' }
try {
    Invoke-DownloadRequest { throw [Net.WebException]::new('test', [Net.WebExceptionStatus]::TrustFailure) }
    exit 10
} catch { Send-Stage 'stopped' }
exit 0
"#);
        let mut output = vec![];
        let code = installer(
            &mock,
            false,
            |_| None,
            |line| {
                output.push(line.to_owned());
                true
            },
        )
        .unwrap();
        assert_eq!(code, 0, "{output:?}");
        assert_eq!(
            output,
            [
                "elevated",
                "timeout",
                "retry package 2",
                "ready",
                "retry package 2",
                "retry package 3",
                "exhausted",
                "stopped"
            ]
        );
    }

    #[test]
    fn offline_download_retries_empty_body_then_resumes_the_same_package() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            thread,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for (status, headers, body) in [
                ("200 OK", "Content-Length: 6", ""),
                ("200 OK", "Content-Length: 6", "abc"),
                (
                    "206 Partial Content",
                    "Content-Length: 3\r\nContent-Range: bytes 3-5/6",
                    "def",
                ),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let request = BufReader::new(&socket)
                    .lines()
                    .map(|s| s.unwrap().to_ascii_lowercase())
                    .take_while(|s| !s.is_empty())
                    .collect::<Vec<_>>();
                assert_eq!(
                    request.contains(&"range: bytes=3-".to_owned()),
                    body == "def"
                );
                assert_eq!(
                    request.contains(&"if-range: \"v1\"".to_owned()),
                    body == "def"
                );
                write!(socket, "HTTP/1.1 {status}\r\n{headers}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n{body}").unwrap();
            }
        });
        let (client, _) = OFFLINE_SCRIPT.split_once("$arch =").unwrap();
        let mut script = client.replace("Start-Sleep -Seconds $attempt", "");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("download.bin");
        let target = path.to_string_lossy().replace('\'', "''");
        script.push_str(&format!(
            "\nReceive-Package 'http://{address}/test' '{target}'\nexit 0"
        ));
        let mut events = vec![];
        let code = installer(
            &script,
            false,
            |_| None,
            |line| {
                events.push(line.to_owned());
                true
            },
        )
        .unwrap();
        assert_eq!(code, 0, "{events:?}");
        assert!(events.iter().any(|s| s == "retry package 2"));
        assert!(events.iter().any(|s| s == "resume 3 6 3"));
        assert_eq!(std::fs::read(path).unwrap(), b"abcdef");
        server.join().unwrap();
    }
}
