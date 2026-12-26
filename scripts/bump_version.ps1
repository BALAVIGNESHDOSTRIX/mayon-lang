<#
.SYNOPSIS
    Bumps the Mayon workspace version and updates Mintlify versioned docs (docs/guide/docs.json).

.EXAMPLE
    .\scripts\bump_version.ps1 -Version "0.2.0-preview"
    .\scripts\bump_version.ps1 -Version "0.2.0-preview" -SnapshotDocs
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [switch]$SnapshotDocs
)

$ErrorActionPreference = "Stop"
$cleanVer = $Version.TrimStart("v")
$tagVer = "v$cleanVer"

# 1. Update workspace version in Cargo.toml
$cargoPath = "Cargo.toml"
$cargo = Get-Content $cargoPath -Raw
$oldMatch = [regex]::Match($cargo, '(?m)^version\s*=\s*"([^"]+)"')
if (-not $oldMatch.Success) {
    throw "Could not find version in $cargoPath"
}
$oldVer = "v$($oldMatch.Groups[1].Value)"
if ($oldVer -eq $tagVer) {
    Write-Host "Version is already $tagVer."
    exit 0
}
$updatedCargo = [regex]::Replace($cargo, '(?m)^version\s*=\s*"[^"]+"', "version = `"$cleanVer`"", 1)
Set-Content -Path $cargoPath -Value $updatedCargo -NoNewline
Write-Host "Updated Cargo.toml: $oldVer -> $tagVer"

# 2. Update Mintlify docs.json versions dropdown
$docsPath = "docs\guide\docs.json"
$docsJson = Get-Content $docsPath -Raw | ConvertFrom-Json
$versions = @($docsJson.navigation.versions)

if ($versions | Where-Object { $_.version -eq $tagVer }) {
    Write-Host "docs.json already contains version $tagVer."
} else {
    $currentDefault = $versions | Where-Object { $_.default -eq $true } | Select-Object -First 1
    if (-not $currentDefault) { $currentDefault = $versions[0] }

    # Optionally snapshot current MDX files under docs/guide/versions/<oldVer>/
    if ($SnapshotDocs -and $currentDefault) {
        $snapName = $currentDefault.version
        $snapRoot = "docs\guide\versions\$snapName"
        New-Item -ItemType Directory -Force -Path $snapRoot | Out-Null

        Get-ChildItem "docs\guide" -Directory | Where-Object { $_.Name -notin @("logo", "versions") } | ForEach-Object {
            Copy-Item $_.FullName -Destination (Join-Path $snapRoot $_.Name) -Recurse -Force
        }

        # Rewrite old version page paths to point at versions/<snapName>/...
        foreach ($tab in $currentDefault.tabs) {
            foreach ($group in $tab.groups) {
                $group.pages = @($group.pages | ForEach-Object {
                    if ($_ -like "versions/*") { $_ } else { "versions/$snapName/$_" }
                })
            }
        }
        Write-Host "Snapshotted docs for $snapName -> $snapRoot"
    }

    # Deep-clone current default tabs for the new version entry
    $clonedTabs = ($currentDefault.tabs | ConvertTo-Json -Depth 20 | ConvertFrom-Json)
    if ($SnapshotDocs) {
        foreach ($tab in $clonedTabs) {
            foreach ($group in $tab.groups) {
                $group.pages = @($group.pages | ForEach-Object {
                    $_ -replace "^versions/[^/]+/", ""
                })
            }
        }
    }

    foreach ($v in $versions) {
        $v.default = $false
    }

    $newEntry = [ordered]@{
        version = $tagVer
        default = $true
        tabs    = $clonedTabs
    }
    $docsJson.navigation.versions = @($newEntry) + $versions
    $docsJson | ConvertTo-Json -Depth 25 | Set-Content -Path $docsPath -Encoding UTF8
    Write-Host "Added $tagVer (default) to $docsPath"
}

Write-Host ""
Write-Host "Done! Next steps:"
Write-Host "  1. cargo test --workspace"
Write-Host "  2. git add -A && git commit -m `"release: $tagVer`""
Write-Host "  3. git tag $tagVer && git push origin main --tags"
