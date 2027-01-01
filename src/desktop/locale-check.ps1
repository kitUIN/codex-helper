$ErrorActionPreference = 'Stop'
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $request = [Net.WebRequest]::Create('https://ab.chatgpt.com/v1/initialize')
    $request.Method = 'OPTIONS'
    $request.Proxy = [Net.WebRequest]::GetSystemWebProxy()
    $request.AllowAutoRedirect = $false
    $request.UseDefaultCredentials = $false
    $request.Timeout = 4000
    $response = $request.GetResponse()
    $status = [int]$response.StatusCode
    $response.Close()
    if ($status -ge 200 -and $status -lt 300) { exit 0 }
    exit $status
} catch {
    exit 1
}
