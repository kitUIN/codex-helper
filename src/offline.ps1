$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
try {
    $pipe = [IO.Pipes.NamedPipeClientStream]::new('.', $name, 'InOut', 'None', 'Anonymous')
    $pipe.Connect(2000)
    $writer = [IO.StreamWriter]::new($pipe)
    $inbox = [IO.StreamReader]::new($pipe)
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

function Invoke-DownloadRequest([scriptblock]$requestAction, $partial = $null) {
    for ($attempt = 1; $attempt -le 3; $attempt++) {
        if ($attempt -gt 1) {
            if ($partial -and $partial.File.Position -gt 0) {
                Send-Stage "resume $($partial.File.Position) $($partial.Total) $attempt"
            } else { Send-Stage "retry package $attempt" }
        }
        try { return (& $requestAction) } catch {
            $web = $_.Exception
            while ($web -and $web -isnot [Net.WebException]) { $web = $web.InnerException }
            if (!$web) { throw }
            $status = $web.Status.ToString()
            $http = [int]$web.Response.StatusCode
            if ($http) {
                Send-Stage "http $http"
                $web.Response.Dispose()
            }
            if ($status -eq 'Timeout') { Send-Stage 'timeout' }
            $transient = $status -in @('Timeout','ConnectFailure','NameResolutionFailure','ConnectionClosed','ReceiveFailure','SendFailure','KeepAliveFailure')
            if ($attempt -eq 3 -or (!$transient -and $http -notin @(408,500,502,503,504))) { throw }
            if ($partial -and $partial.File.Position -gt 0 -and
                ($partial.Total -le $partial.File.Position -or $partial.Tag -notmatch '^"[^"]+"$')) {
                Send-Stage 'resume-unavailable'
                throw
            }
            Start-Sleep -Seconds $attempt
        }
    }
}

function Receive-PackagePart($url, $partial) {
    $file = $partial.File
    $offset = $file.Position
    $request = [Net.HttpWebRequest]::Create($url)
    $request.AllowAutoRedirect = $false
    $request.Timeout = $request.ReadWriteTimeout = 20000
    if ($offset -gt 0) {
        $request.AddRange([long]$offset)
        $request.Headers['If-Range'] = $partial.Tag
    }
    $response = $request.GetResponse()
    try {
        Send-Stage ('http ' + [int]$response.StatusCode)
        if ($offset -eq 0) {
            if ($response.StatusCode -ne 200) { throw [Net.WebException]::new('Unexpected HTTP status') }
            $partial.Total = $response.ContentLength
            $partial.Tag = $response.Headers['ETag']
        } else {
            # The stable URL may point to a newer release between requests.
            $expected = "bytes $offset-$($partial.Total - 1)/$($partial.Total)"
            if ($response.StatusCode -ne 206 -or $response.Headers['ETag'] -cne $partial.Tag -or
                $response.Headers['Content-Range'] -ne $expected -or
                $response.ContentLength -ne ($partial.Total - $offset)) {
                Send-Stage 'resume-unavailable'
                throw [Net.WebException]::new('Unexpected partial response')
            }
        }
        $total = $partial.Total
        $stream = $response.GetResponseStream()
        $buffer = [byte[]]::new(131072)
        $clock = [Diagnostics.Stopwatch]::StartNew()
        while ($true) {
            # Convert only network read failures, never disk errors, into retries.
            try { $count = $stream.Read($buffer, 0, $buffer.Length) }
            catch [IO.IOException] {
                $status = [Net.WebExceptionStatus]::ReceiveFailure
                if ($_.Exception.GetBaseException().SocketErrorCode -eq 'TimedOut') {
                    $status = [Net.WebExceptionStatus]::Timeout
                }
                throw [Net.WebException]::new('MSIX read failed', $status)
            }
            if (!$count) { break }
            $file.Write($buffer, 0, $count)
            if ($clock.ElapsedMilliseconds -ge 1000) {
                Send-Stage "bytes $($file.Position) $total"
                $clock.Restart()
            }
        }
        Send-Stage "bytes $($file.Position) $total"
        if (!$file.Position -or ($total -ge 0 -and $file.Position -ne $total)) {
            throw [Net.WebException]::new('Incomplete MSIX', [Net.WebExceptionStatus]::ConnectionClosed)
        }
    } finally { $response.Dispose() }
}

function Receive-Package($url, $path) {
    $partial = @{ File = [IO.File]::Create($path); Total = -1; Tag = $null }
    try {
        Invoke-DownloadRequest { Receive-PackagePart $url $partial } $partial
    } finally { $partial.File.Dispose() }
}

function Request-HelperData($question, $timeout) {
    if (!$writer) { throw 'Backup unavailable' }
    Send-Stage $question
    $line = $inbox.ReadLineAsync()
    if (!$line.Wait($timeout)) { throw 'Backup timeout' }
    return $line.Result
}

function Request-Backup($architecture) {
    $link = Request-HelperData "backup $architecture" 330000
    # Independently constrain unprivileged input. Never evaluate it or follow redirects.
    if (!(Test-DeliveryLink $link)) { throw 'No eligible Microsoft URL' }
    return $link
}

function Receive-StorePackage($architecture, $path) {
    $package = $null
    $link = $null
    try {
        $package = Get-StorePackage $architecture
        $link = Get-StoreLink $package
    } catch {
        # Do not log exception text, which can include signed URLs or cookies.
        if ($_.Exception.Response.StatusCode) { Send-Stage ('http ' + [int]$_.Exception.Response.StatusCode) }
        Send-Stage ('lookup-error {0:X8}' -f $_.Exception.GetBaseException().HResult)
    }
    if ($link) {
        Send-Stage 'package'
        try {
            Receive-Package $link $path
            return $package
        } catch [Net.WebException] {
            Send-Stage ('download-error {0:X8}' -f $_.Exception.GetBaseException().HResult)
        }
    }

    $link = Request-Backup $architecture
    $fileId = ([uri]$link).Segments[-1] + '.msix'
    if (!$package -or $package.FileId -ne $fileId) {
        $package = $null
        if ($link -match '^http:') {
            Send-Stage 'metadata'
            try { $package = Get-BackupMetadata $fileId $architecture } catch { $package = $null }
            if (!$package) {
                Send-Stage 'https-only'
                $link = $link -replace '^http:', 'https:'
            }
        }
    }
    Send-Stage 'cdn'
    # Always truncate the file when switching sources.
    Receive-Package $link $path
    return $package
}

function Confirm-PackageHash($path, $package) {
    Send-Stage 'digest'
    $stream = [IO.File]::OpenRead($path)
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        if ($stream.Length -ne $package.Size -or [Convert]::ToBase64String($sha.ComputeHash($stream)) -cne $package.SHA256) {
            throw 'MSIX digest mismatch'
        }
    } finally { $sha.Dispose(); $stream.Dispose() }
}

function Get-LocalLicense($path) {
    if (!$writer) { return $false }
    $encoded = Request-HelperData 'local-license' 10000
    if (!$encoded) { return $false }
    if ($encoded.Length -ne 3496) { throw 'Unexpected license size' }
    $bytes = [Convert]::FromBase64String($encoded)
    $sha = [Security.Cryptography.SHA256]::Create()
    try { $digest = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '') }
    finally { $sha.Dispose() }
    # SHA-256 of the official ChatGPT-License.xml fetched on 2026-12-26.
    if ($digest -ne 'C26569DBC30C1F630D49A9BD305B6496B1A467319F495B21D1FC7919D3C0481A') { throw 'Unexpected license' }
    [IO.File]::WriteAllBytes($path, $bytes)
    return $true
}

$arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
if ($arch -notin @('x64','arm64')) { exit 1 }
$dir = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) ('CodexHelper-' + [Guid]::NewGuid())
New-Item -ItemType Directory -Path $dir | Out-Null
$failureCode = 1
try {
    $msix = Join-Path $dir 'ChatGPT.msix'
    $license = Join-Path $dir 'ChatGPT-License.xml'
    # Only a failed download before verification permits a Store attempt.
    $failureCode = 20
    [Net.ServicePointManager]::EnableDnsRoundRobin = $true
    try { $package = Receive-StorePackage $arch $msix }
    catch [IO.IOException], [UnauthorizedAccessException] {
        $failureCode = 23
        throw
    }
    $failureCode = 21
    if ($package) { Confirm-PackageHash $msix $package }
    Send-Stage 'signature'
    $signature = Get-AuthenticodeSignature -FilePath $msix
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -ne 'CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B') { throw 'Untrusted MSIX' }
    Send-Stage 'identity'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead($msix)
    try {
        $reader = [IO.StreamReader]::new($archive.GetEntry('AppxManifest.xml').Open())
        try { $identity = ([xml]$reader.ReadToEnd()).Package.Identity } finally { $reader.Dispose() }
    } finally { $archive.Dispose() }
    if ($identity.Name -ne 'OpenAI.Codex' -or $identity.Publisher -ne $signature.SignerCertificate.Subject -or
        $identity.ProcessorArchitecture -ne $arch -or [version]$identity.Version -lt [version]'26.1218.0.0') { throw 'Unexpected MSIX identity' }
    $failureCode = 22
    $provision = Get-LocalLicense $license
    $failureCode = 1
    if ($provision) {
        Send-Stage 'provision'
        Add-AppxProvisionedPackage -Online -PackagePath $msix -LicensePath $license | Out-Null
    } else {
        Send-Stage 'deploy'
        Add-AppxPackage -Path $msix
    }
} catch {
    $cause = $_.Exception.GetBaseException()
    Send-Stage ('error {0:X8}' -f $cause.HResult)
    exit $failureCode
} finally {
    Remove-Item -LiteralPath $msix,$license -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $dir -ErrorAction SilentlyContinue
    if ($pipe) { $pipe.Dispose() }
}
