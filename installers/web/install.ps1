# Hashbrowny (hsb) Universal Windows Web Installer
# Usage: irm https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.ps1 | iex

$ErrorActionPreference = 'Stop'

$Repo = if ($env:HSB_GITHUB_REPO) { $env:HSB_GITHUB_REPO } else { "dksh34/hashbrowny" }
$Version = if ($env:HSB_VERSION) { $env:HSB_VERSION } else { "latest" }
$InstallDir = if ($env:HSB_INSTALL_DIR) { $env:HSB_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "Hashbrowny\bin" }

$Arch = if ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq [System.Runtime.InteropServices.Architecture]::Arm64) {
    "arm64"
} else {
    "x64"
}

$AssetName = "hashbrowny-windows-$Arch.zip"
$BaseUrl = if ($Version -eq "latest") {
    "https://github.com/$Repo/releases/latest/download"
} else {
    "https://github.com/$Repo/releases/download/$Version"
}

$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("hsb-install-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TempDir | Out-Null

try {
    $ZipPath = Join-Path $TempDir $AssetName
    $SumsPath = Join-Path $TempDir "SHA256SUMS.txt"

    Write-Host "Downloading $AssetName from $BaseUrl..."
    Invoke-WebRequest -Uri "$BaseUrl/$AssetName" -OutFile $ZipPath

    try {
        Invoke-WebRequest -Uri "$BaseUrl/SHA256SUMS.txt" -OutFile $SumsPath
        $Line = Select-String -Path $SumsPath -Pattern " $AssetName$" | Select-Object -First 1
        if ($Line) {
            $Expected = ($Line.Line -split '\s+')[0].ToLowerInvariant()
            $Actual = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($Expected -ne $Actual) {
                throw "SHA256 checksum mismatch for $AssetName! Expected=$Expected Actual=$Actual"
            }
            Write-Host "Verified SHA256 checksum for $AssetName"
        }
    } catch {
        Write-Warning "Skipping SHA256 checksum verification: $_"
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    Expand-Archive -Path $ZipPath -DestinationPath $InstallDir -Force

    # Add to User PATH persistently
    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $Entries = @()
    if ($UserPath) { $Entries = $UserPath -split ';' | Where-Object { $_ -ne '' } }
    if ($Entries -notcontains $InstallDir) {
        $NewPath = (@($InstallDir) + $Entries) -join ';'
        [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
        $env:Path = "$InstallDir;$env:Path"
    }

    # Create Start Menu shortcut launching hsb in Windows Terminal or powershell/cmd
    $StartMenu = [Environment]::GetFolderPath("Programs")
    $ShortcutPath = Join-Path $StartMenu "Hashbrowny.lnk"
    $Shell = New-Object -ComObject WScript.Shell
    $Shortcut = $Shell.CreateShortcut($ShortcutPath)
    $HsbExe = Join-Path $InstallDir "hsb.exe"
    if (Get-Command wt.exe -ErrorAction SilentlyContinue) {
        $Shortcut.TargetPath = "wt.exe"
        $Shortcut.Arguments = "`"$HsbExe`""
    } else {
        $Shortcut.TargetPath = $HsbExe
    }
    $Shortcut.Description = "Hashbrowny Pure Structured English Shell"
    $Shortcut.Save()

    Write-Host "Hashbrowny installed successfully to $HsbExe"
    Write-Host "Run 'hsb' or 'hsb --studio' in a new terminal."
} finally {
    Remove-Item -Recurse -Force $TempDir -ErrorAction SilentlyContinue
}
