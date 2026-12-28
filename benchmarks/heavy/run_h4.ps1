$ErrorActionPreference = "Continue"

$mayon = ".\target\release\mayon.exe"
$outDir = "target\heavy"
if (-not (Test-Path $outDir)) {
    New-Item -ItemType Directory -Path $outDir | Out-Null
}
if (-not (Test-Path "target\pkg")) {
    New-Item -ItemType Directory -Path "target\pkg" | Out-Null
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

    $startMB = 0.0
    $peakBytes = 0L
    $endMB = 0.0
    $first = $true
    while (-not $proc.HasExited) {
        try {
            $proc.Refresh()
            $ws = $proc.WorkingSet64
            if ($first) { $startMB = $ws / 1MB; $first = $false }
            $endMB = $ws / 1MB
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
        Ms      = $sw.Elapsed.TotalMilliseconds
        StartMB = $startMB
        PeakMB  = $peakBytes / 1MB
        EndMB   = $endMB
        Stdout  = $stdout
    }
}

function Get-BenchmarkStats {
    param([string]$ExePath, [int]$Runs = 5)
    $warm = Invoke-TimedProcess -ExePath $ExePath
    $times = @()
    $peakMax = $warm.PeakMB
    $startAvg = $warm.StartMB
    $endMax = $warm.EndMB
    for ($i = 0; $i -lt $Runs; $i++) {
        $r = Invoke-TimedProcess -ExePath $ExePath
        $times += $r.Ms
        if ($r.PeakMB -gt $peakMax) { $peakMax = $r.PeakMB }
        if ($r.EndMB -gt $endMax) { $endMax = $r.EndMB }
    }
    $sorted = $times | Sort-Object
    $median = $sorted[[int]($Runs / 2)]
    return [PSCustomObject]@{
        MedianMs = $median
        StartMB  = $startAvg
        PeakMB   = $peakMax
        EndMB    = $endMax
        Checksum = $warm.Stdout
    }
}

$perfResults = @()

# --- H4-1: 10M Allocation Churn ---
Write-Host "`n=== H4-1: 10M Heap Allocation Churn (Zero-Leak Flat-RSS) ==="
& $mayon check benchmarks\heavy\h4_1_churn.myn
if ($LASTEXITCODE -ne 0) { throw "mayon check failed for h4_1_churn.myn" }
$mynComp = (Measure-Command { & $mayon build benchmarks\heavy\h4_1_churn.myn "$outDir\h4-1_myn.exe" | Out-Null }).TotalMilliseconds
$rsComp  = (Measure-Command { rustc --crate-type bin -C opt-level=3 benchmarks\heavy\h4_1_churn.rs -o "$outDir\h4-1_rs.exe" }).TotalMilliseconds
$m1 = Get-BenchmarkStats -ExePath "$outDir\h4-1_myn.exe" -Runs 5
$r1 = Get-BenchmarkStats -ExePath "$outDir\h4-1_rs.exe"  -Runs 5
$p1 = ($m1.Checksum -eq $r1.Checksum) -and ($m1.PeakMB -lt 25.0)
$perfResults += [PSCustomObject]@{
    ID = "H4-1"; Benchmark = "10M Heap Churn"; MynCompileMs = [Math]::Round($mynComp,1); RsCompileMs = [Math]::Round($rsComp,1)
    MynMedianMs = [Math]::Round($m1.MedianMs,1); RsMedianMs = [Math]::Round($r1.MedianMs,1)
    MynVsRust = ("{0:N2}x" -f ($m1.MedianMs / $r1.MedianMs))
    MynRSS = ("{0:N2}/{1:N2}/{2:N2}" -f $m1.StartMB, $m1.PeakMB, $m1.EndMB)
    RsRSS  = ("{0:N2}/{1:N2}/{2:N2}" -f $r1.StartMB, $r1.PeakMB, $r1.EndMB)
    Checksum = "$($m1.Checksum)/$($r1.Checksum)"; Status = $(if ($p1) { "PASS" } else { "FAIL" })
}
Write-Host "  -> H4-1: Mayon=$($perfResults[-1].MynMedianMs) ms (Start/Peak/End=$($perfResults[-1].MynRSS) MB), Rust=$($perfResults[-1].RsMedianMs) ms ($($perfResults[-1].RsRSS) MB), Status=$($perfResults[-1].Status)"

# --- H4-2: 50 MB Ownership Transfer ---
Write-Host "`n=== H4-2: 50 MB Ownership & Zero-Copy Borrowing ==="
& $mayon check benchmarks\heavy\h4_2_ownership.myn
if ($LASTEXITCODE -ne 0) { throw "mayon check failed for h4_2_ownership.myn" }
$mynComp = (Measure-Command { & $mayon build benchmarks\heavy\h4_2_ownership.myn "$outDir\h4-2_myn.exe" | Out-Null }).TotalMilliseconds
$rsComp  = (Measure-Command { rustc --crate-type bin -C opt-level=3 benchmarks\heavy\h4_2_ownership.rs -o "$outDir\h4-2_rs.exe" }).TotalMilliseconds
$m2 = Get-BenchmarkStats -ExePath "$outDir\h4-2_myn.exe" -Runs 5
$r2 = Get-BenchmarkStats -ExePath "$outDir\h4-2_rs.exe"  -Runs 5
$p2 = ($m2.Checksum -eq $r2.Checksum) -and ($m2.PeakMB -lt 75.0)
$perfResults += [PSCustomObject]@{
    ID = "H4-2"; Benchmark = "50 MB Ownership"; MynCompileMs = [Math]::Round($mynComp,1); RsCompileMs = [Math]::Round($rsComp,1)
    MynMedianMs = [Math]::Round($m2.MedianMs,1); RsMedianMs = [Math]::Round($r2.MedianMs,1)
    MynVsRust = ("{0:N2}x" -f ($m2.MedianMs / $r2.MedianMs))
    MynRSS = ("{0:N2}/{1:N2}/{2:N2}" -f $m2.StartMB, $m2.PeakMB, $m2.EndMB)
    RsRSS  = ("{0:N2}/{1:N2}/{2:N2}" -f $r2.StartMB, $r2.PeakMB, $r2.EndMB)
    Checksum = "$($m2.Checksum)/$($r2.Checksum)"; Status = $(if ($p2) { "PASS" } else { "FAIL" })
}
Write-Host "  -> H4-2: Mayon=$($perfResults[-1].MynMedianMs) ms (Peak=$($m2.PeakMB.ToString('N2')) MB), Rust=$($perfResults[-1].RsMedianMs) ms (Peak=$($r2.PeakMB.ToString('N2')) MB), Status=$($perfResults[-1].Status)"

# --- H4-3: Opaque Cross-Team Package Boundary (10M calls) ---
Write-Host "`n=== H4-3: Opaque Package Boundary (10M calls) ==="
$mynComp = (Measure-Command {
    & $mayon build-lib benchmarks\heavy\h4_3_pricing.myn target\pkg | Out-Null
    & $mayon build benchmarks\heavy\h4_3_caller.myn "$outDir\h4-3_myn.exe" | Out-Null
}).TotalMilliseconds
$rsComp = (Measure-Command {
    rustc --crate-type rlib -C opt-level=3 benchmarks\heavy\h4_3_pricing.rs -o "$outDir\libh4_3_pricing.rlib"
    rustc --crate-type bin -C opt-level=3 benchmarks\heavy\h4_3_caller.rs --extern h4_3_pricing="$outDir\libh4_3_pricing.rlib" -o "$outDir\h4-3_rs.exe"
}).TotalMilliseconds
$m3 = Get-BenchmarkStats -ExePath "$outDir\h4-3_myn.exe" -Runs 5
$r3 = Get-BenchmarkStats -ExePath "$outDir\h4-3_rs.exe"  -Runs 5
$p3 = ($m3.Checksum -eq $r3.Checksum)
$perfResults += [PSCustomObject]@{
    ID = "H4-3"; Benchmark = "10M Opaque Pkg Calls"; MynCompileMs = [Math]::Round($mynComp,1); RsCompileMs = [Math]::Round($rsComp,1)
    MynMedianMs = [Math]::Round($m3.MedianMs,1); RsMedianMs = [Math]::Round($r3.MedianMs,1)
    MynVsRust = ("{0:N2}x" -f ($m3.MedianMs / $r3.MedianMs))
    MynRSS = ("{0:N2}/{1:N2}/{2:N2}" -f $m3.StartMB, $m3.PeakMB, $m3.EndMB)
    RsRSS  = ("{0:N2}/{1:N2}/{2:N2}" -f $r3.StartMB, $r3.PeakMB, $r3.EndMB)
    Checksum = "$($m3.Checksum)/$($r3.Checksum)"; Status = $(if ($p3) { "PASS" } else { "FAIL" })
}
Write-Host "  -> H4-3: Mayon=$($perfResults[-1].MynMedianMs) ms, Rust=$($perfResults[-1].RsMedianMs) ms, Ratio=$($perfResults[-1].MynVsRust), Checksum=$($perfResults[-1].Checksum), Status=$($perfResults[-1].Status)"

# --- H4 Safety Parity Suite ---
Write-Host "`n=== H4 Memory-Safety Parity Suite ==="
$safetyResults = @()

function Test-CompileReject {
    param([string]$Name, [scriptblock]$MayonCmd, [scriptblock]$RustCmd)
    $null = & $MayonCmd 2>&1
    $mRejected = ($LASTEXITCODE -ne 0)
    $rRejected = $true
    if ($null -ne $RustCmd) {
        $null = & $RustCmd 2>&1
        $rRejected = ($LASTEXITCODE -ne 0)
    }
    $ok = $mRejected -and $rRejected
    return [PSCustomObject]@{
        Test = $Name
        Mayon = $(if ($mRejected) { "REJECTED" } else { "ALLOWED (BUG)" })
        Rust  = $(if ($null -eq $RustCmd) { "N/A (Contract)" } elseif ($rRejected) { "REJECTED" } else { "ALLOWED" })
        Status = $(if ($ok) { "PASS" } else { "FAIL" })
    }
}

$safetyResults += Test-CompileReject -Name "Use-After-Move (Strict)" `
    -MayonCmd { & $mayon build-lib benchmarks\heavy\safety\neg_use_after_move.myn target\pkg } `
    -RustCmd  { rustc --crate-type bin benchmarks\heavy\safety\neg_use_after_move.rs -o "$outDir\neg_uam.exe" }

$safetyResults += Test-CompileReject -Name "Immutable Reassign" `
    -MayonCmd { & $mayon check benchmarks\heavy\safety\neg_immut_assign.myn } `
    -RustCmd  { rustc --crate-type bin benchmarks\heavy\safety\neg_immut_assign.rs -o "$outDir\neg_immut.exe" }

$safetyResults += Test-CompileReject -Name "Non-Exhaustive Match" `
    -MayonCmd { & $mayon check benchmarks\heavy\safety\neg_non_exhaustive.myn } `
    -RustCmd  { rustc --crate-type bin benchmarks\heavy\safety\neg_non_exhaustive.rs -o "$outDir\neg_match.exe" }

$safetyResults += Test-CompileReject -Name "Violated requires Contract" `
    -MayonCmd { & $mayon check benchmarks\heavy\safety\neg_contract.myn } `
    -RustCmd  $null

# OOB Runtime Trap Parity
& $mayon build benchmarks\heavy\safety\neg_oob_trap.myn "$outDir\neg_oob_myn.exe" 2>&1 | Out-Null
rustc --crate-type bin -C opt-level=3 benchmarks\heavy\safety\neg_oob_trap.rs -o "$outDir\neg_oob_rs.exe" 2>&1 | Out-Null
$null = & "$outDir\neg_oob_myn.exe" 2>&1
$mTrap = ($LASTEXITCODE -ne 0)
$null = & "$outDir\neg_oob_rs.exe" 2>&1
$rTrap = ($LASTEXITCODE -ne 0)
$safetyResults += [PSCustomObject]@{
    Test   = "OOB Index Runtime Trap"
    Mayon  = $(if ($mTrap) { "TRAPPED" } else { "NO TRAP (BUG)" })
    Rust   = $(if ($rTrap) { "PANICKED" } else { "NO TRAP" })
    Status = $(if ($mTrap -and $rTrap) { "PASS" } else { "FAIL" })
}

Write-Host "`n=== H4 Stress & Package Scorecard ==="
$perfResults | Format-Table ID, Benchmark, MynMedianMs, RsMedianMs, MynVsRust, MynRSS, RsRSS, Checksum, Status -AutoSize

Write-Host "`n=== H4 Safety Parity Scorecard ==="
$safetyResults | Format-Table -AutoSize
