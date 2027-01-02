# Exercise the signing policy on the release assets without a signing key.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'resource.ps1')
$dist = Join-Path $PSScriptRoot '../dist'
$manifest = Get-Content -LiteralPath (Join-Path $dist 'manifest.json') -Raw | ConvertFrom-Json
$allowed = @('https://first.example.org', 'https://second.example.org:8443')
$grant = 'v1.test.' + ('a' * 80)
$signature = 'A' * 86
$version = $manifest.version

function Assert-Rejected([scriptblock]$Operation, [string]$Reason) {
    try { & $Operation } catch {
        if ($_.Exception.Message -ceq $Reason) { return }
        throw
    }
    throw "Expected rejection: $Reason"
}

foreach ($arch in 'x64','arm64') {
    $asset = $manifest.assets.$arch
    $image = [IO.File]::ReadAllBytes((Join-Path $dist $asset.name))
    $offset = [int]$asset.offset
    Assert-Rejected { Assert-HelperImage $image $asset $allowed $version $arch } 'Bad resource'
    foreach ($origin in $allowed) {
        foreach ($payload in @(
            "CODEX-HELPER-3`n$version`n$arch`nauthenticode`n$origin`n$grant",
            "CODEX-HELPER-3`n$version`n$arch`ned25519+authenticode`n$origin`n$grant`n$signature"
        )) {
            $body = [Text.Encoding]::ASCII.GetBytes($payload)
            [Array]::Clear($image, $offset, 4096)
            $body.CopyTo($image, $offset)
            Assert-HelperImage $image $asset $allowed $version $arch
        }
    }
    $body = [Text.Encoding]::ASCII.GetBytes("CODEX-HELPER-3`n$version`n$arch`nauthenticode`n$($allowed[1])`n$grant")
    [Array]::Clear($image, $offset, 4096)
    $body.CopyTo($image, $offset)
    Assert-Rejected { Assert-HelperImage $image $asset @($allowed[0]) $version $arch } 'Untrusted configuration origin'
    Assert-Rejected { Assert-HelperImage $image $asset @() $version $arch } 'Untrusted configuration origin'
    Assert-Rejected { Assert-HelperImage $image $asset $allowed 'wrong' $arch } 'Bad resource'
    Assert-Rejected { Assert-HelperImage $image $asset $allowed $version 'wrong' } 'Bad resource'
    $image[$offset] = [byte][char]'X'
    Assert-Rejected { Assert-HelperImage $image $asset $allowed $version $arch } 'Bad resource'
    $image[$offset] = $body[0]
    foreach ($rejectedMode in @(
        "CODEX-HELPER-3`n$version`n$arch`nnone`n$($allowed[0])`n$grant",
        "CODEX-HELPER-3`n$version`n$arch`ned25519`n$($allowed[0])`n$grant`n$signature"
    )) {
        $unsignedPolicy = [Text.Encoding]::ASCII.GetBytes($rejectedMode)
        [Array]::Clear($image, $offset, 4096)
        $unsignedPolicy.CopyTo($image, $offset)
        Assert-Rejected { Assert-HelperImage $image $asset $allowed $version $arch } 'Bad resource'
    }
    [Array]::Clear($image, $offset, 4096)
    $body.CopyTo($image, $offset)
    $image[$offset + 4095] = 1
    Assert-Rejected { Assert-HelperImage $image $asset $allowed $version $arch } 'Bad resource'
    $image[$offset + 4095] = 0
    $image[$offset + $body.Length] = 10
    Assert-Rejected { Assert-HelperImage $image $asset $allowed $version $arch } 'Bad resource'
    $image[$offset + $body.Length] = 0
    $image[0] = 0
    Assert-Rejected { Assert-HelperImage $image $asset $allowed $version $arch } 'Untrusted template'
    Write-Output "$arch signing policy passed"
}
