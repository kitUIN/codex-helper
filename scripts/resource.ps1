# Loaded by sign.ps1 under the same restricted ACLs as the signing adapter.
function Get-Digest([byte[]]$Bytes) {
    $sha = [Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($sha.ComputeHash($Bytes)).Replace('-', '') } finally { $sha.Dispose() }
}

function Assert-HelperOrigin([string]$Origin, [string[]]$AllowedOrigins) {
    $uri = $null
    if ($Origin -cnotmatch '\Ahttps://[a-z0-9.:\[\]-]+\z' -or
        ![Uri]::TryCreate($Origin, [UriKind]::Absolute, [ref]$uri) -or
        $uri.GetLeftPart([UriPartial]::Authority) -cne $Origin -or
        $AllowedOrigins -cnotcontains $Origin) {
        throw 'Untrusted configuration origin'
    }
}

function Assert-HelperImage([byte[]]$Data, $Asset, [string[]]$AllowedOrigins, [string]$Version, [string]$Arch) {
    $offset = [int]$Asset.offset
    if ($Data.Length -ne $Asset.size -or $offset -le 0 -or $offset + 4096 -gt $Data.Length) { throw 'Invalid resource bounds' }
    $block = [Text.Encoding]::ASCII.GetString($Data, $offset, 4096)
    # Only policies that require Authenticode may be submitted for signing.
    if ($block -cnotmatch '\ACODEX-HELPER-3\n([0-9]+\.[0-9]+\.[0-9]+)\n(x64|arm64)\n(?:ed25519\+)?authenticode\n([^\n]+)\nv1\.[A-Za-z][A-Za-z0-9_-]{0,63}\.[A-Za-z0-9_-]{80}(?:\n[A-Za-z0-9_-]+)?\x00+\z' -or
        $Matches[1] -cne $Version -or $Matches[2] -cne $Arch) {
        throw 'Bad resource'
    }
    Assert-HelperOrigin $Matches[3] $AllowedOrigins
    $blank = $Data.Clone()
    $start = "CODEX-HELPER-3".Length + 1
    [Array]::Clear($blank, ($offset + $start), (4096 - $start))
    if ((Get-Digest $blank) -ne $Asset.sha256) { throw 'Untrusted template' }
}
