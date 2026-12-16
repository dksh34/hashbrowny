# Builds Hashbrowny (hsb.exe) and packages WiX .msi / Inno Setup .exe installers on Windows
$ErrorActionPreference = "Stop"

$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
Set-Location $RepoRoot

Write-Host "==> Building Hashbrowny (hsb.exe) release binary..."
cargo build --release --target x86_64-pc-windows-msvc

if (Get-Command wix -ErrorAction SilentlyContinue) {
    Write-Host "==> Building WiX .msi installer..."
    New-Item -ItemType Directory -Force -Path "target\windows-installer" | Out-Null
    wix build "installers\windows\hashbrowny.wxs" -o "target\windows-installer\Hashbrowny-0.1.0-x64.msi"
}

if (Get-Command iscc -ErrorAction SilentlyContinue) {
    Write-Host "==> Building Inno Setup .exe installer..."
    iscc "installers\windows\hashbrowny.iss"
}
