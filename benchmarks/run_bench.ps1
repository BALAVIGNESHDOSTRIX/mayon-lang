Write-Host "=== Building Mayon (release) ==="
cargo build --release -p mayon-driver
$mayon = ".\target\release\mayon.exe"

Write-Host "`n=== Mayon: fib(30) (compile + JIT + run) ==="
Measure-Command { & $mayon run examples/fib.myn } | Select-Object TotalMilliseconds

if (Get-Command python -ErrorAction SilentlyContinue) {
    Write-Host "`n=== CPython: fib(30) ==="
    Measure-Command { python benchmarks/bench_fib.py } | Select-Object TotalMilliseconds
} else {
    Write-Host "`nPython not found on PATH; skipping CPython comparison."
}
