$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot)
try {
    $sdk = (Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" | Sort-Object FullName | Select-Object -Last 1).DirectoryName
    if (!$sdk) { throw 'Windows SDK required' }
    $exe = 'target\publish\Mindows.exe'
    $cert = [Security.Cryptography.X509Certificates.X509Certificate2]::new("$PSScriptRoot\MindowsSigning.cer")
    cargo build --release --locked
    if ($LASTEXITCODE) { throw 'Build failed' }
    New-Item -ItemType Directory target\publish -Force | Out-Null
    Copy-Item target\release\mindows-rs.exe $exe
    & "$sdk\mt.exe" -nologo -manifest installer\app.uiaccess.manifest "-outputresource:$exe;#1"
    if ($LASTEXITCODE) { throw 'Manifest failed' }
    & "$sdk\signtool.exe" sign /fd sha256 /sha1 $cert.Thumbprint /s My $exe
    if ($LASTEXITCODE) { throw 'Signing failed' }
    iscc installer\Mindows.iss
    if ($LASTEXITCODE) { throw 'Packaging failed' }
} finally { Pop-Location }
