# Read-only snapshot for an existing helper, including builds without live progress.
# Never print command lines, raw log entries, paths, URLs or account information.
$ErrorActionPreference = 'Stop'
$product = '9PLM9XGG6VKS'
$dir = Join-Path $env:LOCALAPPDATA 'Packages\Microsoft.DesktopAppInstaller_8wekyb3d8bbwe\LocalState\DiagOutputDir'
"诊断时间 $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')"
"WinGet 入口存在 $(Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\winget.exe'))"
try {
    $running = Get-CimInstance Win32_Process -Filter "Name='winget.exe' OR Name='powershell.exe'" |
        Where-Object { $_.CommandLine -like "*$product*" -and $_.CommandLine -match '\binstall\b' }
    if (!$running) { '未发现对应的安装进程' }
    foreach ($proc in $running) {
        $seconds = [int]((Get-Date) - $proc.CreationDate).TotalSeconds
        "$($proc.Name) PID $($proc.ProcessId) 父进程 $($proc.ParentProcessId) 已运行 $seconds 秒"
    }
} catch { '无法查询正在运行的安装进程' }
Get-Service -Name InstallService,AppXSvc,ClipSVC,DoSvc,wuauserv -ErrorAction SilentlyContinue |
    ForEach-Object { "$($_.Name) $($_.Status) $($_.StartType)" }

$files = Get-ChildItem -LiteralPath $dir -Filter 'WinGet-*.log' -File -ErrorAction SilentlyContinue |
    Where-Object LastWriteTime -gt (Get-Date).AddDays(-1) | Sort-Object LastWriteTime -Descending
foreach ($file in $files) {
    $head = Get-Content -LiteralPath $file.FullName -Encoding UTF8 -TotalCount 20 -ErrorAction SilentlyContinue
    if (!($head -match "\binstall\b.*$product")) { continue }
    "最近一次 ChatGPT 安装日志更新于 $($file.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss'))"
    $events = foreach ($line in (Get-Content -LiteralPath $file.FullName -Encoding UTF8 -Tail 500 -ErrorAction SilentlyContinue)) {
        if ($line -notmatch '^\d{4}-\d\d-\d\d (\d\d:\d\d:\d\d)') { continue }
        $time = $Matches[1]
        if ($line -match 'Process: winget\.exe\[(\d+)\]') { "$time WinGet PID $($Matches[1])" }
        elseif ($line -match 'WinGet, version \[([\d.]+)\]') { "$time WinGet $($Matches[1])" }
        elseif ($line -match '\b(0x[0-9a-f]{8})\b') { "$time 状态码 $($Matches[1])" }
        elseif ($line -match 'Response status: (\d{3})') { "$time 商店响应 HTTP $($Matches[1])" }
        elseif ($line -match 'Sending http') { "$time 正在请求商店" }
        elseif ($line -match 'Found one app|Manifest fields') { "$time 已找到应用" }
        elseif ($line -match 'acquisition|entitlement') { "$time 正在处理应用许可" }
        elseif ($line -match 'download') { "$time 下载相关记录" }
        elseif ($line -match 'Executing command: install') { "$time 开始执行安装命令" }
        elseif ($line -match 'Leaf command succeeded') { "$time 安装命令已成功退出" }
        elseif ($line -match 'MSStore|Store install') { "$time 商店安装相关记录" }
    }
    $events | Select-Object -Last 30
    return
}
'最近 24 小时未找到该商品的 WinGet 安装日志。'
