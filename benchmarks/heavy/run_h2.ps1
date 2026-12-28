$ErrorActionPreference = "Stop"

$mayon = ".\target\release\mayon.exe"
$outDir = "target\heavy"
if (-not (Test-Path $outDir)) {
    New-Item -ItemType Directory -Path $outDir | Out-Null
}

function Invoke-TimedProcess {
    param([string]$ExePath)

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = (Resolve-Path $ExePath).Path
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    [void]$proc.Start()

    $peakBytes = 0L
    while (-not $proc.HasExited) {
        try {
            $proc.Refresh()
            if ($proc.PeakWorkingSet64 -gt $peakBytes) {
                $peakBytes = $proc.PeakWorkingSet64
            }
        } catch {}
        Start-Sleep -Milliseconds 10
    }
    try {
        $proc.Refresh()
        if ($proc.PeakWorkingSet64 -gt $peakBytes) {
            $peakBytes = $proc.PeakWorkingSet64
        }
    } catch {}

    $stdout = (($proc.StandardOutput.ReadToEnd() -split "\r?\n")[0]).Trim()
    $stderr = $proc.StandardError.ReadToEnd().Trim()
    $proc.WaitForExit()
    $sw.Stop()
    $exitCode = $proc.ExitCode
    $proc.Dispose()

    if ($exitCode -ne 0) {
        throw "Process $ExePath exited with code $exitCode. Stderr: $stderr"
    }

    return [PSCustomObject]@{
        Ms     = $sw.Elapsed.TotalMilliseconds
        PeakMB = $peakBytes / 1MB
        Stdout = $stdout
    }
}

function Get-BenchmarkStats {
    param([string]$ExePath, [int]$Runs = 5)
    $warm = Invoke-TimedProcess -ExePath $ExePath
    $times = @()
    $peakMax = $warm.PeakMB
    for ($i = 0; $i -lt $Runs; $i++) {
        $r = Invoke-TimedProcess -ExePath $ExePath
        $times += $r.Ms
        if ($r.PeakMB -gt $peakMax) { $peakMax = $r.PeakMB }
    }
    $sorted = $times | Sort-Object
    $median = $sorted[[int]($Runs / 2)]
    return [PSCustomObject]@{
        MedianMs = $median
        PeakMB   = $peakMax
        Checksum = $warm.Stdout
    }
}

$benchmarks = @(
    @{ Id = "H2-1"; Name = "5M Sort (Quick+Merge)";    Myn = "benchmarks\heavy\h2_1_sort.myn";     Rs = "benchmarks\heavy\h2_1_sort.rs";     Ops = 10000000.0; Unit = "Melem/s" },
    @{ Id = "H2-2"; Name = "Dijkstra (100k, 1M edge)"; Myn = "benchmarks\heavy\h2_2_dijkstra.myn"; Rs = "benchmarks\heavy\h2_2_dijkstra.rs"; Ops = 1000000.0;  Unit = "Medge/s" },
    @{ Id = "H2-3"; Name = "Group-By (1M rows, 10k)";  Myn = "benchmarks\heavy\h2_3_groupby.myn";  Rs = "benchmarks\heavy\h2_3_groupby.rs";  Ops = 1000000.0;  Unit = "Mrow/s" },
    @{ Id = "H2-4"; Name = "2D Edit Dist (4000x4000)"; Myn = "benchmarks\heavy\h2_4_dp.myn";       Rs = "benchmarks\heavy\h2_4_dp.rs";       Ops = 16000000.0; Unit = "Mcell/s" }
)

$results = @()

foreach ($b in $benchmarks) {
    Write-Host "`n=== $($b.Id): $($b.Name) ==="

    & $mayon check $b.Myn
    if ($LASTEXITCODE -ne 0) { throw "mayon check failed for $($b.Myn)" }

    $mynExe = "$outDir\$($b.Id.ToLower())_myn.exe"
    $rsExe  = "$outDir\$($b.Id.ToLower())_rs.exe"

    $mynCompMs = (Measure-Command { & $mayon build $b.Myn $mynExe | Out-Null }).TotalMilliseconds
    if ($LASTEXITCODE -ne 0) { throw "mayon build failed for $($b.Myn)" }

    $rsCompMs = (Measure-Command { rustc --crate-type bin -C opt-level=3 $b.Rs -o $rsExe }).TotalMilliseconds
    if ($LASTEXITCODE -ne 0) { throw "rustc failed for $($b.Rs)" }

    $mynStats = Get-BenchmarkStats -ExePath $mynExe -Runs 5
    $rsStats  = Get-BenchmarkStats -ExePath $rsExe  -Runs 5

    $match = ($mynStats.Checksum -eq $rsStats.Checksum)

    $mynThroughput = ($b.Ops / 1e6) / ($mynStats.MedianMs / 1000.0)
    $rsThroughput  = ($b.Ops / 1e6) / ($rsStats.MedianMs / 1000.0)
    $ratio = $mynStats.MedianMs / [Math]::Max($rsStats.MedianMs, 0.01)

    $row = [PSCustomObject]@{
        ID            = $b.Id
        Benchmark     = $b.Name
        MynCompileMs  = [Math]::Round($mynCompMs, 1)
        RsCompileMs   = [Math]::Round($rsCompMs, 1)
        MynMedianMs   = [Math]::Round($mynStats.MedianMs, 1)
        RsMedianMs    = [Math]::Round($rsStats.MedianMs, 1)
        MynVsRust     = ("{0:N2}x" -f $ratio)
        MynThru       = ("{0:N1} {1}" -f $mynThroughput, $b.Unit)
        RsThru        = ("{0:N1} {1}" -f $rsThroughput, $b.Unit)
        MynPeakMB     = [Math]::Round($mynStats.PeakMB, 2)
        RsPeakMB      = [Math]::Round($rsStats.PeakMB, 2)
        MynChecksum   = $mynStats.Checksum
        RsChecksum    = $rsStats.Checksum
        Status        = $(if ($match) { "PASS" } else { "FAIL" })
    }
    Write-Host ("  -> {0}: Mayon={1} ms ({2} MB), Rust={3} ms ({4} MB), Ratio={5}, Checksum={6}/{7}, Status={8}" -f $row.ID, $row.MynMedianMs, $row.MynPeakMB, $row.RsMedianMs, $row.RsPeakMB, $row.MynVsRust, $row.MynChecksum, $row.RsChecksum, $row.Status)
    $results += $row
}

Write-Host "`n=== H2 Heavy-Lift Scorecard ==="
$results | Format-Table -AutoSize
