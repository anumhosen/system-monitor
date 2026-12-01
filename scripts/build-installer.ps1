$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    $cargoToml = Get-Content -Path "Cargo.toml" -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $version = $Matches[1]
    } else {
        $version = "0.1.0"
    }

    Write-Host "Building release binary (v$version)..."
    cargo build --release
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }

    $iscc = Get-Command "iscc" -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source
    if (-not $iscc) {
        $candidates = @(
            "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
            "${env:ProgramFiles}\Inno Setup 6\ISCC.exe",
            "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
        )
        $iscc = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
    }

    if (-not $iscc) {
        Write-Warning "Inno Setup (ISCC.exe) was not found."
        Write-Host "Install it with: winget install JRSoftware.InnoSetup"
        Write-Host "Release binary is ready at: target\release\system-monitor.exe"
        exit 1
    }

    Write-Host "Packaging installer with Inno Setup..."
    & $iscc "/DMyAppVersion=$version" "installer\setup.iss"
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }

    Write-Host "Installer created at: target\installer\SystemMonitor-Setup-$version.exe"
} finally {
    Pop-Location
}
