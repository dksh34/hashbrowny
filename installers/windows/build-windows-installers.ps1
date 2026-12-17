# Builds Hashbrowny (hsb.exe) and packages WiX .msi / Inno Setup .exe installers on Windows
$ErrorActionPreference = "Stop"

$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
Set-Location $RepoRoot

Write-Host "==> Building Hashbrowny (hsb.exe) release binary..."
cargo build --release --target x86_64-pc-windows-msvc

$OutDir = "target\windows-installer"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

# Propagate canonical minimalist #_ icon from installers\linux\hashbrowny.svg
$CanonicalSvg = "installers\linux\hashbrowny.svg"
if (Test-Path $CanonicalSvg) {
    Copy-Item $CanonicalSvg (Join-Path $OutDir "hashbrowny.svg") -Force
    if (Get-Command magick -ErrorAction SilentlyContinue) {
        Write-Host "==> Rasterizing canonical SVG -> hashbrowny.ico via ImageMagick..."
        magick -background none $CanonicalSvg -define icon:auto-resize=256,128,64,48,32,16 (Join-Path $OutDir "hashbrowny.ico")
    } elseif (Get-Command rsvg-convert -ErrorAction SilentlyContinue) {
        rsvg-convert -w 256 -h 256 $CanonicalSvg -o (Join-Path $OutDir "hashbrowny.png")
    }
}

if (Get-Command wix -ErrorAction SilentlyContinue) {
    Write-Host "==> Building WiX .msi installer..."
    wix build "installers\windows\hashbrowny.wxs" -o "target\windows-installer\Hashbrowny-0.1.0-x64.msi"
}

if (Get-Command iscc -ErrorAction SilentlyContinue) {
    Write-Host "==> Building Inno Setup .exe installer..."
    iscc "installers\windows\hashbrowny.iss"
}
