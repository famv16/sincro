# Construye Sincro para Windows x64 + instalador NSIS (doble clic y listo).
# Uso (en Windows, con Rust y NSIS 3 instalados):
#   powershell -ExecutionPolicy Bypass -File build\package_windows.ps1
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot
$Root = Split-Path -Parent $PSScriptRoot
$Version = (Select-String -Path (Join-Path $Root "Cargo.toml") -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
$Dist = Join-Path $Root "dist"

Write-Host "==> cargo build --release"
Push-Location $Root
cargo build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build fallo" }
Pop-Location

New-Item -ItemType Directory -Force -Path $Dist | Out-Null

# Portable zip (programa + iconos + README)
$Portable = Join-Path $Dist "Sincro-$Version-windows-x64-portable"
if (Test-Path $Portable) { Remove-Item -Recurse -Force $Portable }
New-Item -ItemType Directory -Force -Path $Portable | Out-Null
Copy-Item (Join-Path $Root "target\release\sincro.exe") (Join-Path $Portable "sincro.exe")
Copy-Item (Join-Path $Root "assets\icon.ico") $Portable
Copy-Item (Join-Path $PSScriptRoot "README_windows.txt") (Join-Path $Portable "README.txt")
Compress-Archive -Path (Join-Path $Portable "*") -DestinationPath (Join-Path $Dist "Sincro-$Version-windows-x64-portable.zip") -Force
Write-Host "==> Portable: $(Join-Path $Dist "Sincro-$Version-windows-x64-portable.zip")"

# Instalador NSIS
$Makensis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
if (-not $Makensis) {
    foreach ($p in @("${env:ProgramFiles(x86)}\NSIS\makensis.exe", "${env:ProgramFiles}\NSIS\makensis.exe", "$env:LOCALAPPDATA\Programs\NSIS\makensis.exe")) {
        if (Test-Path $p) { $Makensis = $p; break }
    }
}
if (-not $Makensis) {
    throw "No se encontro NSIS (makensis). Instalalo con:  winget install NSIS.NSIS  (o https://nsis.sourceforge.io)  y volve a ejecutar este script."
}
Write-Host "==> makensis (instalador)"
& $Makensis (Join-Path $PSScriptRoot "installer_windows.nsi")
if ($LASTEXITCODE -ne 0) { throw "makensis fallo" }
$Setup = Join-Path $Dist "Sincro-$Version-windows-x64-setup.exe"
Write-Host "==> Instalador listo: $Setup"
Get-FileHash $Setup -Algorithm SHA256 | Format-List
