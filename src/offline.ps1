$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
try {
    $pipe = [IO.Pipes.NamedPipeClientStream]::new('.', $name, 'Out', 'None', 'Anonymous')
    $pipe.Connect(2000)
    $writer = [IO.StreamWriter]::new($pipe)
    $writer.AutoFlush = $true
} catch {
    # An alternate administrator account may not have access to the user's pipe.
    $writer = $null
}
function Send-Stage([string]$message) {
    if ($writer) {
        try { $writer.WriteLine($message) } catch { $script:writer = $null }
    }
}

function Receive-Package($url, $path) {
    $request = [Net.HttpWebRequest]::Create($url)
    $request.AllowAutoRedirect = $false
    $request.Timeout = $request.ReadWriteTimeout = 60000
    $response = $request.GetResponse()
    try {
        if ($response.StatusCode -ne 200) { throw 'Unexpected HTTP status' }
        $total = $response.ContentLength
        $stream = $response.GetResponseStream()
        $file = [IO.File]::Create($path)
        try {
            $buffer = [byte[]]::new(131072)
            $clock = [Diagnostics.Stopwatch]::StartNew()
            while (($count = $stream.Read($buffer, 0, $buffer.Length)) -gt 0) {
                $file.Write($buffer, 0, $count)
                if ($clock.ElapsedMilliseconds -ge 1000) {
                    Send-Stage "bytes $($file.Position) $total"
                    $clock.Restart()
                }
            }
            Send-Stage "bytes $($file.Position) $total"
            if ($total -ge 0 -and $file.Position -ne $total) { throw 'Incomplete download' }
        } finally { $file.Dispose() }
    } finally { $response.Dispose() }
}

$arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
if ($arch -notin @('x64','arm64')) { exit 1 }
$dir = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) ('CodexHelper-' + [Guid]::NewGuid())
New-Item -ItemType Directory -Path $dir | Out-Null
$failureCode = 1
try {
    $msix = Join-Path $dir 'ChatGPT.msix'
    $license = Join-Path $dir 'ChatGPT-License.xml'
    $source = 'https://persistent.oaistatic.com/codex-app-prod'
    # Only a failed download before verification permits a Store attempt.
    $failureCode = 20
    Send-Stage 'package'
    Receive-Package "$source/ChatGPT-$arch.msix" $msix
    Send-Stage 'license'
    Invoke-WebRequest -UseBasicParsing "$source/ChatGPT-License.xml" -MaximumRedirection 0 -TimeoutSec 60 -OutFile $license
    $failureCode = 21
    Send-Stage 'signature'
    if ((Get-AuthenticodeSignature -FilePath $msix).Status -ne 'Valid') { throw 'Untrusted MSIX' }
    Send-Stage 'identity'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead($msix)
    try {
        $reader = [IO.StreamReader]::new($archive.GetEntry('AppxManifest.xml').Open())
        try { $identity = ([xml]$reader.ReadToEnd()).Package.Identity } finally { $reader.Dispose() }
    } finally { $archive.Dispose() }
    if ($identity.Name -ne 'OpenAI.Codex' -or $identity.Publisher -ne 'CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B' -or
        $identity.ProcessorArchitecture -ne $arch -or [version]$identity.Version -lt [version]'26.1218.0.0') { throw 'Unexpected MSIX identity' }
    $failureCode = 1
    Send-Stage 'deploy'
    Add-AppxProvisionedPackage -Online -PackagePath $msix -LicensePath $license | Out-Null
} catch {
    $cause = $_.Exception.GetBaseException()
    if ($cause.Response) { Send-Stage ('http ' + [int]$cause.Response.StatusCode) }
    Send-Stage ('error {0:X8}' -f $cause.HResult)
    exit $failureCode
} finally {
    Remove-Item -LiteralPath $msix,$license -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $dir -ErrorAction SilentlyContinue
    if ($pipe) { $pipe.Dispose() }
}
