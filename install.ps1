param(
    [switch]$FromSource,
    [string]$Version = "v0.2.0"
)

$ErrorActionPreference = "Stop"

$installDir = Join-Path $env:USERPROFILE ".mayon\bin"
New-Item -ItemType Directory -Force -Path $installDir | Out-Null

$cargoToml = if ($PSScriptRoot) { Join-Path $PSScriptRoot "Cargo.toml" } else { "" }
$buildLocal = $FromSource -or ($cargoToml -and (Test-Path $cargoToml))

if ($buildLocal) {
    Write-Host "=== Building Mayon Compiler & MVM from source (release) ==="
    cargo build --release -p mayon-driver -p mayon-mvm -p mayon-rt
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $exeSrc = Join-Path $PSScriptRoot "target\release\mayon.exe"
    if (-not (Test-Path $exeSrc)) {
        Write-Error "Could not find built binary at $exeSrc"
        exit 1
    }
    Copy-Item -Force $exeSrc (Join-Path $installDir "mayon.exe")

    $mvmSrc = Join-Path $PSScriptRoot "target\release\mvm.exe"
    if (-not (Test-Path $mvmSrc)) {
        Write-Error "Could not find built binary at $mvmSrc"
        exit 1
    }
    Copy-Item -Force $mvmSrc (Join-Path $installDir "mvm.exe")

    $libSrc = Join-Path $PSScriptRoot "target\release\mayon_rt.lib"
    if (Test-Path $libSrc) {
        Copy-Item -Force $libSrc (Join-Path $installDir "mayon_rt.lib")
    }

    $rlibCandidates = @()
    $depsDir = Join-Path $PSScriptRoot "target\release\deps"
    if (Test-Path $depsDir) {
        $rlibCandidates += Get-ChildItem -Path $depsDir -Filter "libmayon_rt*.rlib" -File
    }
    $buildDir = Join-Path $PSScriptRoot "target\release\build\mayon-rt"
    if (Test-Path $buildDir) {
        $rlibCandidates += Get-ChildItem -Path $buildDir -Filter "libmayon_rt*.rlib" -Recurse -File
    }
    if ($rlibCandidates.Count -gt 0) {
        $latestRlib = $rlibCandidates | Sort-Object LastWriteTime -Descending | Select-Object -First 1
        Copy-Item -Force $latestRlib.FullName (Join-Path $installDir "libmayon_rt.rlib")
    }
} else {
    $baseUrl = "https://github.com/BALAVIGNESHDOSTRIX/mayon-lang/releases/download/$Version"
    Write-Host "=== Downloading standalone Mayon $Version (no Rust required) ==="
    Invoke-WebRequest -Uri "$baseUrl/mayon-windows-x86_64.exe" -OutFile (Join-Path $installDir "mayon.exe")
    try {
        Invoke-WebRequest -Uri "$baseUrl/mvm-windows-x86_64.exe" -OutFile (Join-Path $installDir "mvm.exe")
    } catch {
        Write-Warning "mvm-windows-x86_64.exe not found in release assets; `mayon` still supports running .mync bundles directly."
    }
    try {
        Invoke-WebRequest -Uri "$baseUrl/mayon_rt.lib" -OutFile (Join-Path $installDir "mayon_rt.lib")
    } catch {
        Write-Warning "mayon_rt.lib not found in release assets; JIT/REPL/LSP/debug work without it, and AOT `mayon build` will use rustc fallback if installed."
    }
}

# Add $installDir to persistent User PATH if missing
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
$pathParts = @()
if ($userPath) {
    $pathParts = $userPath -split ";" | Where-Object { $_ -ne "" }
}
if ($pathParts -notcontains $installDir) {
    $newUserPath = ($pathParts + $installDir) -join ";"
    [Environment]::SetEnvironmentVariable("Path", $newUserPath, "User")
    Write-Host "Added '$installDir' to User PATH."
} else {
    Write-Host "'$installDir' is already in User PATH."
}

# Also update current session PATH
if (($env:Path -split ";") -notcontains $installDir) {
    $env:Path = "$installDir;$env:Path"
}

Write-Host "`n=== Mayon installed globally ==="
Write-Host "Binary:  $installDir\mayon.exe"
if (Test-Path (Join-Path $installDir "mvm.exe")) {
    Write-Host "Runtime: $installDir\mvm.exe (Mayon Virtual Machine)"
}
if (Test-Path (Join-Path $installDir "mayon_rt.lib")) {
    Write-Host "Staticlib: $installDir\mayon_rt.lib (direct AOT linking enabled)"
}
Write-Host "`nOpen a new cmd or PowerShell window and run:"
Write-Host "  mayon --help"
Write-Host "  mayon helloworld.myn"
