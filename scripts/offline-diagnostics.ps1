# Run with Windows PowerShell 5.1, as used by the embedded installer.
# Only print fixed labels, counts, timings and error codes. Never print response
# bodies, full exception messages, account names, proxy URLs or credentials.
[CmdletBinding(DefaultParameterSetName='Download')]
param(
    [Parameter(ParameterSetName='Download')][switch]$Full,
    [Parameter(ParameterSetName='Routes')][switch]$Routes
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
# Load the same resolver that the Rust executable embeds at build time.
. (Join-Path $PSScriptRoot 'store-catalog.ps1')
function Send-Stage([string]$stage) {
    switch -Wildcard ($stage) {
        'catalog' { Write-Host '正在查询微软商品目录…' }
        'cookie' { Write-Host '正在连接 Windows Update…' }
        'sync *' { Write-Host "正在同步 Windows Update 元数据，第 $($stage.Substring(5)) 轮…" }
        'resolve' { Write-Host '正在获取微软临时下载链接…' }
    }
}
$arch = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)

function Write-DownloadFailure([string]$step, [Exception]$failure) {
    $codes = @()
    for ($e = $failure; $null -ne $e; $e = $e.InnerException) {
        if ($e -is [Net.WebException]) { $codes += $e.Status.ToString() }
        if ($e.Response -and $e.Response.StatusCode) { $codes += "HTTP $([int]$e.Response.StatusCode)" }
        if ($e -is [Net.Sockets.SocketException]) { $codes += $e.SocketErrorCode.ToString() }
    }
    $cause = $failure.GetBaseException()
    $codes += $cause.GetType().Name
    $codes += ('0x{0:X8}' -f $cause.HResult)
    "[失败] $step  $($codes -join ' / ')"
}

"离线下载诊断  $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')"
"Windows $([Environment]::OSVersion.Version)  $arch  PowerShell $($PSVersionTable.PSVersion)  管理员=$admin"
if ($PSVersionTable.PSEdition -ne 'Desktop') {
    '请改用 powershell.exe 运行，以便与助手使用相同的下载组件。'
    return
}
if ($arch -notin 'x64','arm64') { '[失败] 当前系统架构不支持此安装包。'; return }
try {
    $drive = [IO.DriveInfo]::new([IO.Path]::GetPathRoot([Environment]::GetFolderPath('ProgramFiles')))
    '安装盘剩余空间 {0:N1} GiB' -f ($drive.AvailableFreeSpace / 1GB)
} catch { '无法读取安装盘剩余空间。' }

$clock = [Diagnostics.Stopwatch]::StartNew()
try {
    $metadata = Get-StorePackage $arch
    $package = [uri](Get-StoreLink $metadata)
    "[通过] 微软查包  $($metadata.Version)  $($metadata.Size) 字节  耗时 $($clock.ElapsedMilliseconds) ms"
} catch {
    Write-DownloadFailure '微软查包' $_.Exception
    '助手会在这一步失败后改用 rg-adguard。诊断脚本不会打开浏览器。'
    return
}
"下载站 $($package.Host)  协议 $($package.Scheme)  系统 TLS $([Net.ServicePointManager]::SecurityProtocol)"
$addresses = @()
try {
    $dns = [Net.Dns]::GetHostAddressesAsync($package.Host)
    if (!$dns.Wait(5000)) { '[提示] 本机 DNS 查询超时。' }
    else {
        $addresses = $dns.Result
        $v4 = @($addresses | Where-Object AddressFamily -eq 'InterNetwork').Count
        "本机 DNS 返回 $($addresses.Length) 个地址，IPv4 $v4 个，IPv6 $($addresses.Length - $v4) 个。"
    }
} catch { Write-DownloadFailure '本机 DNS' $_.Exception }

$direct = $false
try {
    $proxy = [Net.WebRequest]::DefaultWebProxy
    if (!$proxy -or $proxy.IsBypassed($package)) {
        $direct = $true
        'PowerShell 对下载站使用直连。'
    } else {
        $endpoint = $proxy.GetProxy($package)
        if ($endpoint.IsLoopback) {
            "PowerShell 使用本机代理，端口 $($endpoint.Port)。"
            $client = [Net.Sockets.TcpClient]::new()
            try {
                if ($client.ConnectAsync($endpoint.DnsSafeHost, $endpoint.Port).Wait(3000)) {
                    '[通过] 本机代理端口可连接。'
                } else { '[失败] 本机代理端口连接超时。' }
            } catch { Write-DownloadFailure '本机代理端口' $_.Exception }
            finally { $client.Dispose() }
        } else { 'PowerShell 对下载站使用远程代理。' }
    }
} catch { Write-DownloadFailure '系统代理查询' $_.Exception }

if ($Routes) {
    # Keep the official hostname for SNI and certificate validation. Do not override a proxy.
    if (!$direct -or $env:HTTP_PROXY -or $env:HTTPS_PROXY -or $env:ALL_PROXY) {
        '当前使用代理或无法确认直连，跳过分地址测试。请去掉 -Routes 测试实际下载路径。'
        return
    }
    if (!$addresses.Count) { '无可用 DNS 结果，跳过分地址测试。'; return }
    $curl = Join-Path $env:SystemRoot 'System32\curl.exe'
    if (!(Test-Path -LiteralPath $curl)) { '系统缺少 curl.exe，请去掉 -Routes 运行。'; return }
    '以下编号只在本次运行内有效。TCP、TLS、首字节均为从请求开始计算的秒数。'
    $format = '%{http_code} %{time_connect} %{time_appconnect} %{time_starttransfer} %{size_download}'
    foreach ($round in 1,2) {
        $index = 0
        foreach ($ip in ($addresses | Select-Object -First 8)) {
            $index++
            $ipv6 = $ip.AddressFamily -eq 'InterNetworkV6'
            $family = if ($ipv6) { 'IPv6' } else { 'IPv4' }
            $address = if ($ipv6) { "[$ip]" } else { $ip.ToString() }
            $resolve = "$($package.Host):$($package.Port):$address"
            # Keep the temporary query string off the curl command line.
            $result = ('url = "' + $package.AbsoluteUri + '"') | & $curl -q -s --config - --connect-timeout 5 --max-time 10 --max-filesize 1048576 --resolve $resolve --range 0-1023 -o NUL -w $format
            $code = $LASTEXITCODE
            $label = "第 $round 轮 $family #$index MSIX"
            if ($result -match '^(\d{3}) ([\d.]+) ([\d.]+) ([\d.]+) (\d+)$') {
                "$label  curl=$code HTTP=$($Matches[1]) TCP=$($Matches[2]) TLS=$($Matches[3]) 首字节=$($Matches[4]) 字节=$($Matches[5])"
            } else { "$label  curl=$code，未获取到计时信息。" }
        }
    }
    '正常结果一般为 curl=0、MSIX HTTP=206。HTTP 链接的 TLS 计时为 0。curl=28 表示超时。'
    return
}

# Use a normal GET like offline.ps1. A HEAD or Range request may behave differently.
$limit = if ($Full) { [long]::MaxValue } else { 1MB }
$received = 0L
$response = $null
$packageOK = $false
$hash = [Security.Cryptography.SHA256]::Create()
if ($Full) { '正在测试完整 MSIX 下载，只读入内存缓冲区，不保存文件…' }
else { '正在测试 MSIX 前 1 MiB…' }
$clock.Restart()
try {
    $request = [Net.HttpWebRequest]::Create($package)
    $request.AllowAutoRedirect = $false
    $request.Timeout = 20000
    $request.ReadWriteTimeout = 20000
    $response = $request.GetResponse()
    $size = $response.ContentLength
    "MSIX  HTTP $([int]$response.StatusCode)  文件长度 $size 字节  首次响应 $($clock.ElapsedMilliseconds) ms"
    if ($response.StatusCode -eq 200) {
        $stream = $response.GetResponseStream()
        $buffer = [byte[]]::new(131072)
        $next = 5
        while ($received -lt $limit) {
            $count = $stream.Read($buffer, 0, [int][Math]::Min([long]$buffer.Length, ($limit - $received)))
            if ($count -eq 0) { break }
            if ($received -eq 0) { $first = $buffer[0] }
            if ($received -lt 2 -and $received + $count -ge 2) { $second = $buffer[1 - $received] }
            if ($Full) { [void]$hash.TransformBlock($buffer, 0, $count, $null, 0) }
            $received += $count
            if ($received -ge 2 -and ($first -ne 0x50 -or $second -ne 0x4B)) { break }
            if ($clock.Elapsed.TotalSeconds -ge $next) {
                '已读取 {0:N1} MiB，耗时 {1:N0} 秒' -f ($received / 1MB), $clock.Elapsed.TotalSeconds
                $next = $clock.Elapsed.TotalSeconds + 5
            }
        }
        if ($Full) { [void]$hash.TransformFinalBlock($buffer, 0, 0) }
        if ($received -lt 2 -or $first -ne 0x50 -or $second -ne 0x4B) {
            '[失败] HTTP 200，但内容没有 MSIX 的 ZIP 文件头，请检查是否返回了拦截页。'
        } elseif ($received -lt 1MB -or ($Full -and $received -ne $metadata.Size)) {
            "[失败] MSIX 下载不完整，仅读取 $received 字节。"
        } elseif ($Full -and [Convert]::ToBase64String($hash.Hash) -cne $metadata.SHA256) {
            '[失败] 文件 SHA-256 与微软元数据不匹配。'
        } else {
            $packageOK = $true
            "[通过] MSIX 已读取 $received 字节，耗时 $($clock.ElapsedMilliseconds) ms。"
        }
    } else { '[失败] MSIX 下载未返回 HTTP 200，助手不会跟随重定向。' }
} catch { Write-DownloadFailure "MSIX 已读取 $received 字节，耗时 $($clock.ElapsedMilliseconds) ms" $_.Exception }
finally {
    $hash.Dispose()
    if ($response) { $response.Dispose() }
    if ($request) { $request.Abort() }
}

if ($packageOK) {
    if ($Full) { '[通过] 文件 SHA-256 与微软元数据一致。' }
    if (!$Full) { '抽样下载正常。如果大文件下载中途卡住，可加 -Full 复测，约消耗 0.8 GiB 流量。' }
    '本次未测试磁盘写入、数字签名或 Windows 部署。请对照助手日志中最后的离线安装阶段。'
} else {
    '请检查失败项。若助手使用了另一个管理员账户，请在该账户下复测以对比代理设置。'
}
