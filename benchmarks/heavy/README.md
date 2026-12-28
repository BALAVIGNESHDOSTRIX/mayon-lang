# Mayon Heavy-Lift Benchmark Suite (`H1`–`H4` vs. Rust `-O3`)

Production-scale benchmarks comparing **Mayon `v0.2.0` AOT** (`mayon build`) against **`rustc -C opt-level=3`** across speed, memory footprint (Start/Peak/End RSS), and compile-time/runtime memory-safety parity.

For full methodology, optimization history, and detailed tables, see [docs/guide/benchmarks/heavy-lift.mdx](../../docs/guide/benchmarks/heavy-lift.mdx).

## Categories & Runners

| Category | Focus | Workloads | Runner |
| :--- | :--- | :--- | :--- |
| **H1** | Heavy Numerical & Compute | `h1_1_gemm` (512×512), `h1_2_mandelbrot` (2048×2048, 8T), `h1_3_sieve` (100M), `h1_4_nbody` (500×200) | `.\benchmarks\heavy\run_h1.ps1` |
| **H2** | Algorithms, Graphs & Data Structures | `h2_1_sort` (5M Quick+Merge), `h2_2_dijkstra` (100k/1M), `h2_3_groupby` (1M rows, `Dict`), `h2_4_dp` (4000×4000) | `.\benchmarks\heavy\run_h2.ps1` |
| **H3** | Systems, VM & Concurrency | `h3_1_vm` (10M ops), `h3_2_json_io` (100k NDJSON), `h3_3_pipeline` (8T, 1M msgs) | `.\benchmarks\heavy\run_h3.ps1` |
| **H4** | Memory-Safety & Zero-GC Stress | `h4_1_churn` (10M allocs), `h4_2_ownership` (50 MB borrow), `h4_3_caller`/`pricing` (10M `.mylib` calls), `safety/` (5 negative tests) | `.\benchmarks\heavy\run_h4.ps1` |

## Quick Run

```powershell
cargo build --release -p mayon-driver
.\benchmarks\heavy\run_h1.ps1
.\benchmarks\heavy\run_h2.ps1
.\benchmarks\heavy\run_h3.ps1
.\benchmarks\heavy\run_h4.ps1
```
