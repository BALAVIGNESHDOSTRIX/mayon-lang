# Mayon Benchmarks

This directory contains CPython vs. Mayon benchmarks covering compute-intensive real-world algorithms (dense matrix multiplication, Mandelbrot escape-time rendering, Sieve of Eratosthenes, in-place quicksort) alongside tight numeric loops, bounds-check-eliminated heap arrays, and a Python batch-processing script transpiled directly via `mayon migrate`.

## Workloads

| Benchmark | Description | Files |
| :--- | :--- | :--- |
| `matmul(160x160)` | Dense 160x160 `float` matrix multiplication (`4,096,000` FMA operations) | `bench_matmul.py`, `bench_matmul.myn` |
| `mandelbrot(400)` | 400x400 Mandelbrot set escape-time grid (max 100 iterations per pixel) | `bench_mandelbrot.py`, `bench_mandelbrot.myn` |
| `sieve(1M)` | Sieve of Eratosthenes up to `1,000,000` using in-place `List[int]` mutation | `bench_sieve.py`, `bench_sieve.myn` |
| `quicksort(100k)` | Deterministic LCG generation of 100,000 integers + in-place recursive quicksort | `bench_quicksort.py`, `bench_quicksort.myn` |
| `primes(100k)` | Trial-division prime counter up to `100,000` | `bench_primes.py`, `bench_primes.myn` |
| `parallel(200k)` | 4-thread parallel prime counter up to `200,000` using built-in `thread_spawn` / `thread_join` | `bench_parallel.py`, `bench_parallel.myn` |
| `list_sum(500k)` | Builds a 500,000-element `List[int]` and sums it with `mayon-verify` bounds-check elimination | `bench_list_sum.py`, `bench_list_sum.myn` |
| `orders(262k)` | Order-pricing & batch aggregation (262,144 orders), transpiled from Python via `mayon migrate` with 0 manual edits | `bench_orders.py`, `bench_orders.myn` |

## Methodology & Running the Suite

On Windows (PowerShell):

```powershell
.\benchmarks\run_bench.ps1
```

The runner:
1. Builds `mayon` in release mode and transpiles `bench_orders.py` via `mayon migrate`.
2. Compiles standalone native executables via `mayon build`.
3. Performs **1 warmup run** and **3 timed runs**, reporting the **median** time for:
   - **CPython** (`python 3.12.10`)
   - **Mayon JIT** (`mayon run --release`, includes lex/parse/typecheck/borrowck/verify + Cranelift JIT + execution)
   - **Mayon AOT** (`mayon build` standalone native `.exe`)
4. Verifies that CPython and Mayon AOT produce identical output checksums.

## Measured Results (`v0.1.0-preview`, Windows, Python 3.12.10 & `rustc -C opt-level=3`)

### CPython 3.12.10 vs. Mayon JIT & AOT (3-run median)

| Benchmark | Checksum | CPython | Mayon JIT (`run --release`) | Mayon AOT (`.exe`) | JIT Speedup | AOT Speedup |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| `matmul(160x160)` | `1433664.25` | 1,334.4 ms | 59.3 ms | 55.1 ms | **22.5x** | **24.2x** |
| `mandelbrot(400)` | `4123565` | 1,682.6 ms | 64.9 ms | 46.7 ms | **25.9x** | **36.0x** |
| `sieve(1M)` | `78498` | 509.5 ms | 57.0 ms | 54.6 ms | **8.9x** | **9.3x** |
| `quicksort(100k)` | `527670` | 652.3 ms | 56.7 ms | 48.9 ms | **11.5x** | **13.3x** |
| `primes(100k)` | `9592` | 736.6 ms | 57.5 ms | 59.3 ms | **12.8x** | **12.4x** |
| `parallel(200k)` | `17984` | 1,643.0 ms | 67.2 ms | 56.6 ms | **24.5x** | **29.0x** |
| `list_sum(500k)` | `23998915` | 329.1 ms | 35.9 ms | 33.1 ms | **9.2x** | **10.0x** |
| `orders(262k)` | `9169761590` | 495.9 ms | 37.7 ms | 32.8 ms | **13.1x** | **15.1x** |

### Head-to-Head vs. Rust (`rustc -C opt-level=3`, after IR inlining & loop hoisting, 1 warmup + 5-run median)

| Benchmark | Checksum | Rust (`-C opt-level=3`) | Mayon AOT (`.exe`) | Mayon / Rust |
| :--- | ---: | ---: | ---: | ---: |
| `parallel(200k)` | `17984` | 62.3 ms | **52.3 ms** | **0.84x** |
| `primes(100k)` | `9592` | 53.7 ms | **52.2 ms** | **0.97x** |
| `mandelbrot(400)` | `4123565` | 45.3 ms | **45.8 ms** | **1.01x** |
| `quicksort(100k)` | `527670` | 38.6 ms | **43.1 ms** | **1.12x** |
| `list_sum(500k)` | `23998915` | 25.0 ms | **29.9 ms** | **1.19x** |
| `sieve(1M)` | `78498` | 39.7 ms | **49.3 ms** | **1.24x** |
| `orders(262k)` | `9169761590` | 23.2 ms | **30.3 ms** | **1.31x** |
| `matmul(160x160)` | `1433664.25` | 24.8 ms | **38.8 ms** | **1.57x** |

*(Wall-clock timings include OS process startup for both binaries.)*
