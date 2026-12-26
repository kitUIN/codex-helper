$ErrorActionPreference = 'Stop'
$winget = Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\winget.exe'
if (!(Test-Path -LiteralPath $winget)) { exit 20 }
& $winget install --id 9PLM9XGG6VKS --exact --source msstore --accept-source-agreements --accept-package-agreements --disable-interactivity
$code = '{0:X8}' -f $LASTEXITCODE
# Retry only definite network/source failures after WinGet has exited.
if ($code -in @('80072EE7','80072EFD','80072EFE','801901F7','8A15000F')) { exit 20 }
if ($LASTEXITCODE -ne 0) { exit 1 }
