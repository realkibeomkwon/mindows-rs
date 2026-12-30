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
    function Set-MindowsSignature($file) {
        & "$sdk\signtool.exe" sign /fd sha256 /sha1 $cert.Thumbprint /s My $file
        if ($LASTEXITCODE) { throw "Signing failed: $file" }
        & "$sdk\signtool.exe" verify /pa $file
        if ($LASTEXITCODE -or (Get-AuthenticodeSignature $file).SignerCertificate.Thumbprint -ne $cert.Thumbprint) {
            throw "Unexpected signature: $file"
        }
    }
    Set-MindowsSignature $exe
    $script = Get-Content src\settings\task.ps1 -Raw
    $command = "& {`n$script`n} Remove (Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'Mindows\Mindows.exe')"
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($command))
    iscc "/DTaskCommand=$encoded" "/DCertId=$($cert.Thumbprint)" installer\Mindows.iss
    if ($LASTEXITCODE) { throw 'Packaging failed' }
    $version = (Get-Item $exe).VersionInfo.ProductVersion
    Set-MindowsSignature "target\installer\MindowsSetup-$version.exe"
} finally { Pop-Location }
