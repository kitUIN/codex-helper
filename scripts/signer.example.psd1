@{
    SignTool = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\signtool.exe'
    Thumbprint = 'REPLACE_WITH_CODE_SIGNING_CERTIFICATE_THUMBPRINT'
    Timestamp = 'http://timestamp.digicert.com'
    WorkDir = 'C:\Signer\work'
    Manifest = 'C:\Signer\manifest.json'
    ManifestSHA256 = 'REPLACE_WITH_CI_PIN'
    AllowedOrigins = @('https://gateway.example.com')
}
