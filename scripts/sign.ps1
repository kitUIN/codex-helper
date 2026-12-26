# Place sign.ps1, resource.ps1 and signer.psd1 under administrator-only write ACLs.
param(
    [Parameter(Mandatory)][ValidateSet('check','sign','verify')][string]$Action,
    [string]$File,
    [Parameter(Mandatory)][string]$Target
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'resource.ps1')
$config = Import-PowerShellDataFile -LiteralPath (Join-Path $PSScriptRoot 'signer.psd1')
$tool = $config.SignTool
if (!(Test-Path -LiteralPath $tool -PathType Leaf) -or $config.Thumbprint -notmatch '^[a-fA-F0-9]{40}$') { throw 'Signer configuration' }
$cert = Get-Item -LiteralPath ('Cert:\CurrentUser\My\' + $config.Thumbprint)
if (!$cert.HasPrivateKey -or $cert.NotAfter -le (Get-Date) -or $config.Timestamp -notmatch '^https?://') { throw 'Signing certificate or timestamp service unavailable' }
$manifestBytes = [IO.File]::ReadAllBytes($config.Manifest)
if ((Get-Digest $manifestBytes) -ne $config.ManifestSHA256) { throw 'Manifest pin mismatch' }
$manifest = [Text.Encoding]::UTF8.GetString($manifestBytes) | ConvertFrom-Json
if ($manifest.resource_version -ne 3 -or $manifest.resource_id -ne 501 -or $manifest.capacity -ne 4096) { throw 'Unsupported resource format' }
if ($Action -eq 'check') {
    if ($File -ne $config.ManifestSHA256 -or !(Test-Path -LiteralPath $config.WorkDir -PathType Container)) { throw 'Wrong release pin or missing signing directory' }
    Assert-HelperOrigin $Target $config.AllowedOrigins
    exit 0
}
if ($Target -cnotin @('x64','arm64') -or !$File) { throw 'Missing image or invalid architecture' }
if ($Action -eq 'sign') {
    $data = [IO.File]::ReadAllBytes($File)
    Assert-HelperImage $data $manifest.assets.$Target $config.AllowedOrigins $manifest.version $Target
    # Only sign the verified buffer in a directory controlled by the signing identity.
    $tmp = Join-Path $config.WorkDir ([Guid]::NewGuid().ToString() + '.exe')
    try {
        [IO.File]::WriteAllBytes($tmp, $data)
        & $tool sign /sha1 $config.Thumbprint /fd SHA256 /tr $config.Timestamp /td SHA256 $tmp
        if ($LASTEXITCODE) { throw 'Signing failed' }
        [IO.File]::WriteAllBytes($File, [IO.File]::ReadAllBytes($tmp))
    } finally { Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue }
}
& $tool verify /pa /all /tw $File
if ($LASTEXITCODE) { throw 'Signature verification failed' }
$sig = Get-AuthenticodeSignature -LiteralPath $File
if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Thumbprint -ne $config.Thumbprint -or !$sig.TimeStamperCertificate) { throw 'Untrusted signature' }
