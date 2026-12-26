# Shared by the embedded Windows PowerShell installer and the network diagnostic.
# Only contact the public Store and Windows Update endpoints. No account ticket,
# browser cookies, local device inventory or helper credentials are sent.
function Invoke-UpdateQuery([string]$operation, [string]$body) {
    $url = 'https://fe3.delivery.mp.microsoft.com/ClientWebService/client.asmx'
    if ($operation -eq 'GetExtendedUpdateInfo2') { $url += '/secured' }
    $ns = 'http://www.microsoft.com/SoftwareDistribution/Server/ClientWebService'
    $now = [DateTime]::UtcNow
    $created = $now.ToString('yyyy-MM-ddTHH:mm:ss.fffZ')
    $expires = $now.AddMinutes(5).ToString('yyyy-MM-ddTHH:mm:ss.fffZ')
    $envelope = @"
<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:a="http://www.w3.org/2005/08/addressing">
<s:Header>
<a:Action s:mustUnderstand="1">$ns/$operation</a:Action>
<a:MessageID>urn:uuid:$([Guid]::NewGuid())</a:MessageID>
<a:To s:mustUnderstand="1">$url</a:To>
<o:Security s:mustUnderstand="1" xmlns:o="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd">
<Timestamp xmlns="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd"><Created>$created</Created><Expires>$expires</Expires></Timestamp>
<w:WindowsUpdateTicketsToken u:id="ClientMSA" xmlns:u="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd" xmlns:w="http://schemas.microsoft.com/msus/2014/10/WindowsUpdateAuthorization">
<TicketType Name="MSA" Version="1.0" Policy="MBI_SSL"><User/></TicketType>
</w:WindowsUpdateTicketsToken>
</o:Security></s:Header><s:Body><$operation xmlns="$ns">$body</$operation></s:Body></s:Envelope>
"@
    $response = Invoke-WebRequest -UseBasicParsing -Uri $url -Method Post -Body $envelope -ContentType 'application/soap+xml; charset=utf-8' -TimeoutSec 12 -MaximumRedirection 0
    if ($response.StatusCode -ne 200) { throw 'Update service unavailable' }
    return [xml]$response.Content
}

function Find-StorePackage($result, [string]$architecture) {
    $best = $null
    foreach ($entry in $result.NewUpdates.ChildNodes) {
        if ($entry.Xml -notlike '*OpenAI.Codex_*') { continue }
        $update = ([xml]("<root>" + $entry.Xml + "</root>")).root
        $moniker = $update.ApplicabilityRules.Metadata.AppxPackageMetadata.AppxMetadata.PackageMoniker
        if ($moniker -notmatch '^OpenAI\.Codex_([0-9]+(?:\.[0-9]+){3})_(x64|arm64)__2p2nqsd0c76g0$' -or $Matches[2] -ne $architecture) { continue }
        $version = [version]$Matches[1]
        if ($version -lt [version]'26.1218.0.0' -or ($best -and $version -le $best.Version)) { continue }
        # Pair the update and file by ID. Each update also has a metadata CAB.
        $details = $result.ExtendedUpdateInfo.Updates.ChildNodes | Where-Object ID -eq $entry.ID
        if (!$details) { continue }
        $files = ([xml]("<root>" + $details.Xml + "</root>")).root.Files.File
        foreach ($file in $files) {
            if ($file.InstallerSpecificIdentifier -ne $moniker -or $file.FileName -notlike '*.msix') { continue }
            $hash = $file.AdditionalDigest | Where-Object Algorithm -eq 'SHA256'
            if (!$file.Digest -or [long]$file.Size -le 0 -or $hash.InnerText -cnotmatch '^[A-Za-z0-9+/]{43}=$') { continue }
            $best = @{
                Version = $version
                UpdateId = [guid]$update.UpdateIdentity.UpdateID
                Revision = [int]$update.UpdateIdentity.RevisionNumber
                Digest = $file.Digest
                FileId = $file.FileName
                SHA256 = $hash.InnerText
                Size = [long]$file.Size
            }
        }
    }
    return $best
}

function Get-StorePackage([string]$architecture) {
    Send-Stage 'catalog'
    $url = 'https://storeedgefd.dsx.mp.microsoft.com/v9.0/products/9PLM9XGG6VKS?market=CN&locale=zh-CN&deviceFamily=Windows.Desktop'
    $product = (Invoke-RestMethod -UseBasicParsing -Uri $url -TimeoutSec 12 -MaximumRedirection 0).Payload
    if ($product.ProductId -ne '9PLM9XGG6VKS') { throw 'Unexpected product' }
    $category = $null
    foreach ($sku in $product.Skus) {
        if (!$sku.FulfillmentData) { continue }
        $data = $sku.FulfillmentData | ConvertFrom-Json
        if ($data.PackageFamilyName -eq 'OpenAI.Codex_2p2nqsd0c76g0' -and $data.WuCategoryId) {
            $category = [guid]$data.WuCategoryId
            break
        }
    }
    if (!$category) { throw 'No matching category' }
    Send-Stage 'cookie'
    $now = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ss.fffZ')
    $response = Invoke-UpdateQuery 'GetCookie' "<oldCookie/><lastChange>2015-10-21T17:01:07.147Z</lastChange><currentTime>$now</currentTime><protocolVersion>1.40</protocolVersion>"
    $cookie = $response.Envelope.Body.GetCookieResponse.GetCookieResult
    # Resolve prerequisites from this session instead of hardcoding update IDs.
    $installed = ''
    $cached = ''
    for ($round = 1; $round -le 6 -and $cookie.EncryptedData; $round++) {
        Send-Stage "sync $round"
        $response = Invoke-UpdateQuery 'SyncUpdates' @"
<cookie><Expiration>$($cookie.Expiration)</Expiration><EncryptedData>$($cookie.EncryptedData)</EncryptedData></cookie>
<parameters><ExpressQuery>false</ExpressQuery><InstalledNonLeafUpdateIDs>$installed</InstalledNonLeafUpdateIDs><OtherCachedUpdateIDs>$cached</OtherCachedUpdateIDs>
<SkipSoftwareSync>false</SkipSoftwareSync><NeedTwoGroupOutOfScopeUpdates>true</NeedTwoGroupOutOfScopeUpdates>
<FilterAppCategoryIds><CategoryIdentifier><Id>$category</Id></CategoryIdentifier></FilterAppCategoryIds><TreatAppCategoryIdsAsInstalled>true</TreatAppCategoryIdsAsInstalled>
<AlsoPerformRegularSync>false</AlsoPerformRegularSync><ComputerSpec/>
<ExtendedUpdateInfoParameters><XmlUpdateFragmentTypes><XmlUpdateFragmentType>Extended</XmlUpdateFragmentType></XmlUpdateFragmentTypes></ExtendedUpdateInfoParameters>
<ProductsParameters><SyncCurrentVersionOnly>false</SyncCurrentVersionOnly><DeviceAttributes>FlightRing=Retail;DeviceFamily=Windows.Desktop;</DeviceAttributes>
<CallerAttributes>Interactive=1;IsSeeker=0;</CallerAttributes><Products/></ProductsParameters></parameters>
"@
        $result = $response.Envelope.Body.SyncUpdatesResponse.SyncUpdatesResult
        if (!$result.NewUpdates.ChildNodes.Count) { break }
        $package = Find-StorePackage $result $architecture
        if ($package) { return $package }
        foreach ($entry in $result.NewUpdates.ChildNodes) {
            $id = "<int>$([int]$entry.ID)</int>"
            if ($entry.IsLeaf -eq 'false') { $installed += $id } else { $cached += $id }
        }
        $cookie = $result.NewCookie
    }
    throw 'No eligible MSIX'
}

function Test-DeliveryLink([string]$url) {
    return $url.Length -le 4096 -and $url -match '\Ahttps?://(?:[a-z0-9-]+\.)*dl\.delivery\.mp\.microsoft\.com/filestreamingservice/files/[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}(?:\?[a-z0-9._~%=&+/-]+)?\z'
}

function Get-StoreLink($package) {
    Send-Stage 'resolve'
    $response = Invoke-UpdateQuery 'GetExtendedUpdateInfo2' @"
<updateIDs><UpdateIdentity><UpdateID>$($package.UpdateId)</UpdateID><RevisionNumber>$($package.Revision)</RevisionNumber></UpdateIdentity></updateIDs>
<infoTypes><XmlUpdateFragmentType>FileUrl</XmlUpdateFragmentType></infoTypes><deviceAttributes>FlightRing=Retail;DeviceFamily=Windows.Desktop;</deviceAttributes>
"@
    foreach ($location in $response.SelectNodes("//*[local-name()='FileLocation']")) {
        if ($location.FileDigest -ceq $package.Digest -and (Test-DeliveryLink $location.Url)) { return $location.Url }
    }
    throw 'No matching file location'
}

# A third-party directory cannot supply a trusted digest. When Windows Update
# was unreachable, try Microsoft's separate Store file metadata for HTTP links.
function Get-BackupMetadata($fileId, $architecture) {
    $api = 'https://storeapps.api.cdp.microsoft.com/api/v2/contents/storeapps/namespaces/default/names/fdf7dba1-a7bc-4592-ad8e-04aa3b974675/versions'
    $options = @{ UseBasicParsing = $true; Method = 'Post'; ContentType = 'application/json'; TimeoutSec = 12; MaximumRedirection = 0 }
    $release = Invoke-RestMethod @options -Uri "$api/latest?action=select" -Body '{"TargetingAttributes":{}}'
    $version = $release.ContentId.Version
    if ($version -notmatch '^[0-9]+(\.[0-9]+){3}$') { throw 'No Store version' }
    $files = Invoke-RestMethod @options -Uri "$api/$version/files?action=GenerateDownloadInfo" -Body ''
    foreach ($file in $files) {
        if ($file.FileId -ne $fileId -or $file.FileMoniker -notmatch '^OpenAI\.Codex_([0-9]+(?:\.[0-9]+){3})_(x64|arm64)__2p2nqsd0c76g0$') { continue }
        if ($Matches[2] -ne $architecture -or [version]$Matches[1] -lt [version]'26.1218.0.0') { continue }
        if ([long]$file.SizeInBytes -gt 0 -and $file.Hashes.Sha256 -cmatch '^[A-Za-z0-9+/]{43}=$') {
            return @{ SHA256 = $file.Hashes.Sha256; Size = [long]$file.SizeInBytes }
        }
    }
}
