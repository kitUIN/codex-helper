$ErrorActionPreference = 'Stop'
$package = Get-AppxPackage -Name OpenAI.Codex
if (!$package) { exit 0 }
if ($package.PackageFamilyName -ne 'OpenAI.Codex_2p2nqsd0c76g0' -or
    $package.Publisher -ne 'CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B' -or
    $package.Status -ne 'Ok' -or $package.SignatureKind -notin @('Store','System') -or
    [version]$package.Version -lt [version]'26.1218.0.0') { exit 1 }
$apps = @(($package | Get-AppxPackageManifest).Package.Applications.Application | Where-Object { $_.Id -eq 'App' -and [IO.Path]::GetFileName($_.Executable) -eq 'ChatGPT.exe' })
if ($apps.Count -ne 1) { exit 2 }
Write-Output ($package.PackageFamilyName + '!' + $apps[0].Id)
