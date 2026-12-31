$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot

try {
    Write-Host "=== 1. Building Mayon Compiler & MVM (release) ==="
    cargo build --release -p mayon-driver -p mayon-mvm -p mayon-rt --features mayon-driver/proprietary
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $stageDir = Join-Path $repoRoot "target\msi_stage"
    New-Item -ItemType Directory -Force -Path $stageDir | Out-Null

    $exeSrc = Join-Path $repoRoot "target\release\mayon.exe"
    if (-not (Test-Path $exeSrc)) {
        Write-Error "Missing $exeSrc"
        exit 1
    }
    Copy-Item -Force $exeSrc (Join-Path $stageDir "mayon.exe")

    $mvmSrc = Join-Path $repoRoot "target\release\mvm.exe"
    if (-not (Test-Path $mvmSrc)) {
        Write-Error "Missing $mvmSrc"
        exit 1
    }
    Copy-Item -Force $mvmSrc (Join-Path $stageDir "mvm.exe")

    $libSrc = Join-Path $repoRoot "target\release\mayon_rt.lib"
    if (-not (Test-Path $libSrc)) {
        Write-Error "Missing $libSrc"
        exit 1
    }
    Copy-Item -Force $libSrc (Join-Path $stageDir "mayon_rt.lib")

    $rlibCandidates = @()
    $depsDir = Join-Path $repoRoot "target\release\deps"
    if (Test-Path $depsDir) {
        $rlibCandidates += Get-ChildItem -Path $depsDir -Filter "libmayon_rt*.rlib" -File
    }
    $buildDir = Join-Path $repoRoot "target\release\build\mayon-rt"
    if (Test-Path $buildDir) {
        $rlibCandidates += Get-ChildItem -Path $buildDir -Filter "libmayon_rt*.rlib" -Recurse -File
    }
    if ($rlibCandidates.Count -eq 0) {
        Write-Error "Could not locate libmayon_rt*.rlib in target\release"
        exit 1
    }
    $latestRlib = $rlibCandidates | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    Copy-Item -Force $latestRlib.FullName (Join-Path $stageDir "libmayon_rt.rlib")

    $licensesStageDir = Join-Path $stageDir "licenses"
    New-Item -ItemType Directory -Force -Path $licensesStageDir | Out-Null
    $licenseFiles = @(
        @{ Src = (Join-Path $repoRoot "LICENSE"); Dst = "LICENSE" },
        @{ Src = (Join-Path $repoRoot "crates\mayon-migrate\LICENSE"); Dst = "LICENSE-mayon-migrate.txt" },
        @{ Src = (Join-Path $repoRoot "crates\mayon-mvm\LICENSE"); Dst = "LICENSE-mayon-mvm.txt" },
        @{ Src = (Join-Path $repoRoot "REGISTRY_TOS.md"); Dst = "REGISTRY_TOS.md" },
        @{ Src = (Join-Path $repoRoot "THIRD_PARTY_NOTICES.md"); Dst = "THIRD_PARTY_NOTICES.md" }
    )
    foreach ($lf in $licenseFiles) {
        if (-not (Test-Path $lf.Src)) {
            Write-Error "Missing license/notice file: $($lf.Src)"
            exit 1
        }
        Copy-Item -Force $lf.Src (Join-Path $licensesStageDir $lf.Dst)
    }

    Write-Host "`n=== 2. Locating WiX Toolset (candle.exe / light.exe) ==="
    $candle = (Get-Command candle.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -ErrorAction SilentlyContinue)
    $light = (Get-Command light.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -ErrorAction SilentlyContinue)

    if (-not $candle -or -not $light) {
        $wixBin = Get-ChildItem "C:\Program Files (x86)\WiX Toolset*\bin" -Directory -ErrorAction SilentlyContinue |
            Sort-Object Name -Descending |
            Select-Object -First 1
        if ($wixBin) {
            $candle = Join-Path $wixBin.FullName "candle.exe"
            $light = Join-Path $wixBin.FullName "light.exe"
        }
    }

    if (-not $candle -or -not (Test-Path $candle) -or -not $light -or -not (Test-Path $light)) {
        $portableWix = Join-Path $repoRoot "target\wix"
        $candle = Join-Path $portableWix "candle.exe"
        $light = Join-Path $portableWix "light.exe"
        if (-not (Test-Path $candle) -or -not (Test-Path $light)) {
            Write-Host "Downloading portable WiX v3.14.1 binaries into target\wix..."
            New-Item -ItemType Directory -Force -Path $portableWix | Out-Null
            $wixZip = Join-Path $repoRoot "target\wix314-binaries.zip"
            $wixUrl = "https://github.com/wixtoolset/wix3/releases/download/wix3141rtm/wix314-binaries.zip"
            Invoke-WebRequest -Uri $wixUrl -OutFile $wixZip
            Expand-Archive -Path $wixZip -DestinationPath $portableWix -Force
        }
    }

    if (-not $candle -or -not (Test-Path $candle) -or -not $light -or -not (Test-Path $light)) {
        Write-Error "WiX Toolset v3 (candle.exe / light.exe) not found."
        exit 1
    }

    Write-Host "Using candle: $candle"
    Write-Host "Using light:  $light"

    Write-Host "`n=== 3. Building MSI Installer ==="
    $coreLicenseText = Get-Content -Raw -Path (Join-Path $repoRoot "LICENSE")
    $migrateLicenseText = Get-Content -Raw -Path (Join-Path $repoRoot "crates\mayon-migrate\LICENSE")
    $mvmLicenseText = Get-Content -Raw -Path (Join-Path $repoRoot "crates\mayon-mvm\LICENSE")
    $combinedLicenseText = @"
MAYON INSTALLER LICENSE SUMMARY
===============================
- Core Mayon Compiler & Runtime (mayon, mayon_rt, stdlib):
  Apache License, Version 2.0 (free for commercial & non-commercial use).
- Add-on Components (mayon-migrate, mayon-mvm):
  Mayon Proprietary Source-Available License v1.0 (free for non-commercial
  and non-production use; paid license required for commercial/production use).
- Official Package Registry Terms (REGISTRY_TOS.md) and Third-Party
  Attributions (THIRD_PARTY_NOTICES.md) are installed in the licenses\ folder.

================================================================================
SECTION 1: CORE COMPILER & RUNTIME -- APACHE LICENSE, VERSION 2.0
================================================================================

$coreLicenseText

================================================================================
SECTION 2: mayon-migrate -- PROPRIETARY SOURCE-AVAILABLE LICENSE (v1.0)
================================================================================

$migrateLicenseText

================================================================================
SECTION 3: mayon-mvm -- PROPRIETARY SOURCE-AVAILABLE LICENSE (v1.0)
================================================================================

$mvmLicenseText
"@
    $licenseRtf = Join-Path $stageDir "LICENSE.rtf"
    $licenseBody = $combinedLicenseText -replace '\\', '\\' -replace '\{', '\{' -replace '\}', '\}' -replace "`r?`n", "\par`r`n"
    $rtfContent = "{\rtf1\ansi\deff0{\fonttbl{\f0 Segoe UI;}}\f0\fs20 $licenseBody}"
    Set-Content -Path $licenseRtf -Value $rtfContent -Encoding Ascii

    $wxsPath = Join-Path $PSScriptRoot "mayon.wxs"
    $wixobjPath = Join-Path $stageDir "mayon.wixobj"
    $msiOut = Join-Path $repoRoot "target\mayon-0.2.0-x64.msi"

    & $candle -arch x64 "-dStageDir=$stageDir" "-dLicenseRtf=$licenseRtf" -out $wixobjPath $wxsPath
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    & $light -ext WixUIExtension -out $msiOut $wixobjPath
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $msiInfo = Get-Item $msiOut
    Write-Host "`n=== MSI Built Successfully ==="
    Write-Host ("Path: {0} ({1:N2} MB)" -f $msiInfo.FullName, ($msiInfo.Length / 1MB))
} finally {
    Pop-Location
}
