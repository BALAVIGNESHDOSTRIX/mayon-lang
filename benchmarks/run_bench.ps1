$ErrorActionPreference = "Stop"

Write-Host "=== Building Mayon (release) ==="
cargo build --release -p mayon-driver
$mayon = ".\target\release\mayon.exe"

Write-Host "`n=== Migrating Python Order Benchmark (mayon migrate) ==="
& $mayon migrate benchmarks\bench_orders.py benchmarks\bench_orders.myn

$hasPython = [bool](Get-Command python -ErrorAction SilentlyContinue)
if ($hasPython) {
    $pyVer = python --version 2>&1
    Write-Host "Found $pyVer"
} else {
    Write-Host "Python not found on PATH; CPython column will be skipped."
}

function Get-MedianMs {
    param([scriptblock]$Action, [int]$Runs = 3)
    $times = @()
    for ($i = 0; $i -lt $Runs; $i++) {
        $ms = (Measure-Command { & $Action | Out-Null }).TotalMilliseconds
        $times += $ms
    }
    $sorted = $times | Sort-Object
    return $sorted[[int]($Runs / 2)]
}

$benchmarks = @(
    @{ Name = "matmul(160x160)";  Py = "benchmarks\bench_matmul.py";     Myn = "benchmarks\bench_matmul.myn";     Exe = "target\bench_matmul.exe" },
    @{ Name = "mandelbrot(400)";  Py = "benchmarks\bench_mandelbrot.py"; Myn = "benchmarks\bench_mandelbrot.myn"; Exe = "target\bench_mandelbrot.exe" },
    @{ Name = "sieve(1M)";        Py = "benchmarks\bench_sieve.py";      Myn = "benchmarks\bench_sieve.myn";      Exe = "target\bench_sieve.exe" },
    @{ Name = "quicksort(100k)";  Py = "benchmarks\bench_quicksort.py";  Myn = "benchmarks\bench_quicksort.myn";  Exe = "target\bench_quicksort.exe" },
    @{ Name = "primes(100k)";     Py = "benchmarks\bench_primes.py";     Myn = "benchmarks\bench_primes.myn";     Exe = "target\bench_primes.exe" },
    @{ Name = "parallel(200k)";   Py = "benchmarks\bench_parallel.py";   Myn = "benchmarks\bench_parallel.myn";   Exe = "target\bench_parallel.exe" },
    @{ Name = "list_sum(500k)";   Py = "benchmarks\bench_list_sum.py";   Myn = "benchmarks\bench_list_sum.myn";   Exe = "target\bench_list_sum.exe" },
    @{ Name = "orders(262k)";     Py = "benchmarks\bench_orders.py";     Myn = "benchmarks\bench_orders.myn";     Exe = "target\bench_orders.exe" }
)

$results = @()

foreach ($b in $benchmarks) {
    Write-Host "`n--- Benchmarking $($b.Name) ---"

    & $mayon build $b.Myn $b.Exe | Out-Null
    $aotOut = (& ".\$($b.Exe)" | Select-Object -First 1).ToString().Trim()
    & $mayon run --release $b.Myn | Out-Null

    $jitMs = Get-MedianMs { & $mayon run --release $b.Myn }
    $aotMs = Get-MedianMs { & ".\$($b.Exe)" }

    if ($hasPython) {
        $pyOut = (python $b.Py | Select-Object -First 1).ToString().Trim()
        if ($pyOut -ne $aotOut) {
            Write-Warning "Output mismatch on $($b.Name): CPython='$pyOut' vs Mayon='$aotOut'"
        }
        $pyMs = Get-MedianMs { python $b.Py }
        $jitSpeedup = "{0:N1}x" -f ($pyMs / [Math]::Max($jitMs, 0.01))
        $aotSpeedup = "{0:N1}x" -f ($pyMs / [Math]::Max($aotMs, 0.01))
        $pyStr = "{0:N1} ms" -f $pyMs
    } else {
        $pyStr = "N/A"
        $jitSpeedup = "N/A"
        $aotSpeedup = "N/A"
    }

    $results += [PSCustomObject]@{
        Benchmark  = $b.Name
        Checksum   = $aotOut
        CPython    = $pyStr
        Mayon_JIT  = ("{0:N1} ms" -f $jitMs)
        Mayon_AOT  = ("{0:N1} ms" -f $aotMs)
        JIT_Speed  = $jitSpeedup
        AOT_Speed  = $aotSpeedup
    }
}

Write-Host "`n=== Benchmark Summary (3-run median) ==="
$results | Format-Table -AutoSize
