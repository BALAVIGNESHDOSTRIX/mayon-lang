$ErrorActionPreference = "Stop"

Write-Host "=== Building Mayon Compiler (release) ==="
cargo build --release -p mayon-driver
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$installDir = Join-Path $env:USERPROFILE ".mayon\bin"
New-Item -ItemType Directory -Force -Path $installDir | Out-Null

$exeSrc = Join-Path $PSScriptRoot "target\release\mayon.exe"
if (-not (Test-Path $exeSrc)) {
    Write-Error "Could not find built binary at $exeSrc"
    exit 1
}
Copy-Item -Force $exeSrc (Join-Path $installDir "mayon.exe")

# Locate libmayon_rt*.rlib so `mayon build` works globally from any folder
$rlibCandidates = @()
$depsDir = Join-Path $PSScriptRoot "target\release\deps"
if (Test-Path $depsDir) {
    $rlibCandidates += Get-ChildItem -Path $depsDir -Filter "libmayon_rt*.rlib" -File
}
$buildDir = Join-Path $PSScriptRoot "target\release\build\mayon-rt"
if (Test-Path $buildDir) {
    $rlibCandidates += Get-ChildItem -Path $buildDir -Filter "libmayon_rt*.rlib" -Recurse -File
}

if ($rlibCandidates.Count -eq 0) {
    Write-Error "Could not locate libmayon_rt*.rlib in target\release"
    exit 1
}

$latestRlib = $rlibCandidates | Sort-Object LastWriteTime -Descending | Select-Object -First 1
Copy-Item -Force $latestRlib.FullName (Join-Path $installDir "libmayon_rt.rlib")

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
Write-Host "Runtime: $installDir\libmayon_rt.rlib"
Write-Host "`nOpen a new cmd or PowerShell window and run:"
Write-Host "  mayon --help"
Write-Host "  mayon helloworld.myn"
