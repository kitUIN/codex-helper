$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
if ($arch -notin @('x64','arm64')) { exit 1 }
$dir = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) ('CodexHelper-' + [Guid]::NewGuid())
New-Item -ItemType Directory -Path $dir | Out-Null
try {
    $msix = Join-Path $dir 'ChatGPT.msix'
    $license = Join-Path $dir 'ChatGPT-License.xml'
    $source = 'https://persistent.oaistatic.com/codex-app-prod'
    Invoke-WebRequest -UseBasicParsing "$source/ChatGPT-$arch.msix" -MaximumRedirection 0 -OutFile $msix
    Invoke-WebRequest -UseBasicParsing "$source/ChatGPT-License.xml" -MaximumRedirection 0 -OutFile $license
    if ((Get-AuthenticodeSignature -FilePath $msix).Status -ne 'Valid') { throw 'Untrusted MSIX' }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead($msix)
    try {
        $reader = [IO.StreamReader]::new($archive.GetEntry('AppxManifest.xml').Open())
        try { $identity = ([xml]$reader.ReadToEnd()).Package.Identity } finally { $reader.Dispose() }
    } finally { $archive.Dispose() }
    if ($identity.Name -ne 'OpenAI.Codex' -or $identity.Publisher -ne 'CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B' -or
        $identity.ProcessorArchitecture -ne $arch -or [version]$identity.Version -lt [version]'26.1218.0.0') { throw 'Unexpected MSIX identity' }
    Add-AppxProvisionedPackage -Online -PackagePath $msix -LicensePath $license | Out-Null
} finally {
    Remove-Item -LiteralPath $msix,$license -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $dir -ErrorAction SilentlyContinue
}
