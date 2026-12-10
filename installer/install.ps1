[CmdletBinding()]
param(
    [switch]$Interactive,
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"

$Repo = "zev-lang/zev"
$InstallDir = "$env:USERPROFILE\.zev"
$BinDir = "$InstallDir\bin"

if ($Uninstall) {
    Write-Host "-> Uninstalling Zev Toolchain..." -ForegroundColor Cyan
    if ($Interactive) {
        $Title = "Uninstall Zev"
        $Message = "Are you sure you want to remove $InstallDir?"
        $Choices = [System.Management.Automation.Host.ChoiceDescription[]]@(
            "&Yes",
            "&No"
        )
        $Decision = $Host.UI.PromptForChoice($Title, $Message, $Choices, 1)
        if ($Decision -ne 0) {
            Write-Host "Uninstall cancelled." -ForegroundColor Gray
            exit
        }
    }

    if (Test-Path $InstallDir) {
        Remove-Item -Recurse -Force $InstallDir
        Write-Host "✅ Zev Toolchain removed from $InstallDir" -ForegroundColor Green
    } else {
        Write-Host "Zev Toolchain is not installed at $InstallDir" -ForegroundColor Gray
    }
    Write-Host "⚠️  Note: You may need to manually remove the PATH entry from your environment variables." -ForegroundColor Yellow
    exit
}

Write-Host "✨ Installing Zev Toolchain..." -ForegroundColor Cyan

# Detect Architecture
$Arch = $env:PROCESSOR_ARCHITECTURE
$ArchName = "x86_64"
if ($Arch -eq "ARM64") {
    $ArchName = "aarch64"
} elseif ($Arch -ne "AMD64") {
    Write-Error "Unsupported architecture: $Arch"
    exit 1
}

# Fetch latest release version
Write-Host "-> Detecting latest version..." -ForegroundColor Gray
$LatestRelease = "v0.1.0"
try {
    $ApiResponse = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -UseBasicParsing
    $LatestRelease = $ApiResponse.tag_name
} catch {
    Write-Warning "Could not determine the latest release version from GitHub API. Falling back to $LatestRelease."
}

if ($Interactive) {
    $Title = "Install Zev"
    $Message = "Install Zev $LatestRelease to $InstallDir?"
    $Choices = [System.Management.Automation.Host.ChoiceDescription[]]@(
        "&Yes",
        "&No"
    )
    $Decision = $Host.UI.PromptForChoice($Title, $Message, $Choices, 0)
    if ($Decision -ne 0) {
        Write-Host "Installation cancelled." -ForegroundColor Gray
        exit
    }
}

$FileName = "zev-${LatestRelease}-windows-${ArchName}.exe"
$DownloadUrl = "https://github.com/$Repo/releases/download/$LatestRelease/$FileName"

Write-Host "-> Downloading Zev $LatestRelease for windows-$ArchName..." -ForegroundColor Gray

# Create temp dir for download
$TempDir = Join-Path $env:TEMP "zev-installer-$(New-Guid)"
New-Item -ItemType Directory -Force -Path $TempDir | Out-Null

try {
    $ExePath = Join-Path $TempDir $FileName
    $ChecksumPath = "$ExePath.sha256"

    Invoke-WebRequest -Uri $DownloadUrl -OutFile $ExePath -UseBasicParsing
    Invoke-WebRequest -Uri "$DownloadUrl.sha256" -OutFile $ChecksumPath -UseBasicParsing

    $ExpectedHash = ((Get-Content -Path $ChecksumPath -Raw).Trim() -split '\s+')[0].ToLowerInvariant()
    if ($ExpectedHash -notmatch '^[0-9a-f]{64}$') {
        throw "Invalid SHA-256 checksum format in $ChecksumPath"
    }
    $ActualHash = (Get-FileHash -Path $ExePath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($ActualHash -ne $ExpectedHash) {
        throw "SHA-256 checksum mismatch for $FileName (expected $ExpectedHash, got $ActualHash)"
    }
    Write-Host "-> Verified SHA-256 checksum." -ForegroundColor Gray

    Write-Host "-> Installing toolchain..." -ForegroundColor Gray
    if (-not (Test-Path $BinDir)) {
        New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
    }

    $TargetExe = Join-Path $BinDir "zev.exe"
    $OldExe = Join-Path $BinDir "zev.exe.old"
    if (Test-Path $OldExe) {
        Remove-Item -Path $OldExe -Force -ErrorAction SilentlyContinue
    }
    if (Test-Path $TargetExe) {
        # Rename running binary aside so in-place upgrades succeed on Windows
        Move-Item -Path $TargetExe -Destination $OldExe -Force
    }
    Move-Item -Path $ExePath -Destination $TargetExe -Force
    if (Test-Path $OldExe) {
        Remove-Item -Path $OldExe -Force -ErrorAction SilentlyContinue
    }

} catch {
    Write-Error "❌ Error during installation: $_"
    exit 1
} finally {
    # Clean up
    if (Test-Path $TempDir) {
        Remove-Item -Recurse -Force $TempDir
    }
}

Write-Host "-> Configuring PATH..." -ForegroundColor Gray
$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
$BinDirPattern = [regex]::Escape($BinDir)

if ([string]::IsNullOrWhiteSpace($UserPath) -or ($UserPath -notmatch "(^|;)$BinDirPattern($|;)")) {
    $UpdatePath = $true
    if ($Interactive) {
        $Title = "Update PATH"
        $Message = "Do you want to automatically add Zev to your user PATH variable?"
        $Choices = [System.Management.Automation.Host.ChoiceDescription[]]@(
            "&Yes",
            "&No"
        )
        $Decision = $Host.UI.PromptForChoice($Title, $Message, $Choices, 0)
        if ($Decision -ne 0) {
            $UpdatePath = $false
        }
    }

    if ($UpdatePath) {
        $NewPath = if ([string]::IsNullOrWhiteSpace($UserPath)) {
            $BinDir
        } elseif ($UserPath.EndsWith(";")) {
            "$UserPath$BinDir"
        } else {
            "$UserPath;$BinDir"
        }
        [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
        $env:Path = if ([string]::IsNullOrWhiteSpace($env:Path)) {
            $BinDir
        } elseif ($env:Path.EndsWith(";")) {
            "$env:Path$BinDir"
        } else {
            "$env:Path;$BinDir"
        }

        Write-Host ""
        Write-Host "✅ Zev Toolchain installed successfully!" -ForegroundColor Green
        Write-Host "Please restart your PowerShell terminal for the PATH changes to take full effect." -ForegroundColor Yellow
    } else {
        Write-Host ""
        Write-Host "✅ Zev Toolchain installed successfully!" -ForegroundColor Green
        Write-Host "⚠️  You chose not to update PATH automatically." -ForegroundColor Yellow
        Write-Host "Please add the following path to your environment variables:"
        Write-Host "    $BinDir"
    }
} else {
    Write-Host ""
    Write-Host "✅ Zev Toolchain installed successfully!" -ForegroundColor Green
    Write-Host "PATH is already configured." -ForegroundColor Gray
}

# Check for C compiler
$compilerFound = $false
foreach ($cmd in @("clang", "cc", "gcc", "cl.exe")) {
    if (Get-Command $cmd -ErrorAction SilentlyContinue) {
        $compilerFound = $true
        break
    }
}

if (-not $compilerFound) {
    Write-Host ""
    Write-Host "⚠️  WARNING: A C compiler (clang, cl.exe, or gcc) was not found in your PATH." -ForegroundColor Yellow
    Write-Host "Zev requires a C compiler (clang recommended) to compile and link executables." -ForegroundColor Yellow
    Write-Host "Please install LLVM (clang), Visual Studio Build Tools, or MSYS2 before running Zev projects." -ForegroundColor Yellow
}

Write-Host ""
Write-Host "Try running:"
Write-Host "    zev --help" -ForegroundColor Cyan
Write-Host "    zev new hello" -ForegroundColor Cyan
