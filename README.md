<p align="center">
  <img src="docs/assets/mayon-logo.svg" alt="Mayon Logo" width="128" height="128" />
</p>

# Mayon (`v0.1.0-preview`)

**Invented & Developed by:** **BALAVIGNESH M**  
**Status:** Developer Preview (`v0.1.0-preview`)

**Mayon** (`.myn`) is a statically typed, compiled systems programming language with **Python syntax**, **near-Rust native execution speed and zero-GC memory safety**, **fast Cranelift compilation**, **built-in multithreading & multiprocessing**, **compile-time & runtime contracts** (`requires`/`ensures`), **Java-style opaque cross-team packages** (`.myni` + `.mylib`), and a **Python-to-Mayon transpiler** (`mayon migrate`).

Supports **Windows, macOS, and Linux** builds.

---

## Quick Start

```powershell
# Run all workspace tests (77 tests)
cargo test --workspace

# Run an example via Cranelift JIT
cargo run -p mayon-driver -- run examples/fib.myn

# Run with release optimization & bounds-check elimination
cargo run --release -p mayon-driver -- run --release examples/list_sum.myn

# Build a standalone native executable (AOT)
cargo run --release -p mayon-driver -- build benchmarks/bench_parallel.myn target/bench_parallel.exe

# Build an opaque cross-team package (.myni interface + .mylib binary)
cargo run -p mayon-driver -- build-lib examples/payments.myn target/pkg

# Check multiple files in parallel (aggregates diagnostics across all files)
cargo run -p mayon-driver -- check examples/checkout.myn examples/list_sum.myn

# Transpile an existing Python script to Mayon
cargo run -p mayon-driver -- migrate benchmarks/bench_orders.py target/migrated_orders.myn
```

---

## Measured Performance (`rustc -C opt-level=3` & CPython 3.12.10)

All checksums match identically across CPython, Mayon JIT, Mayon AOT, and Rust (`-C opt-level=3`):

| Benchmark | Checksum | Rust (`-C opt-level=3`) | Mayon AOT | Mayon / Rust | CPython 3.12.10 | AOT vs. CPython |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| `parallel(200k)` (4 threads) | `17984` | 62.3 ms | **52.3 ms** | **0.84×** | 1,643.0 ms | **~29× faster** |
| `primes(100k)` | `9592` | 53.7 ms | **52.2 ms** | **0.97×** | 736.6 ms | **~14× faster** |
| `mandelbrot(400)` | `4123565` | 45.3 ms | **45.8 ms** | **1.01×** | 1,682.6 ms | **~36× faster** |
| `quicksort(100k)` | `527670` | 38.6 ms | **43.1 ms** | **1.12×** | 652.3 ms | **~15× faster** |
| `list_sum(500k)` | `23998915` | 25.0 ms | **29.9 ms** | **1.19×** | 329.1 ms | **~11× faster** |
| `sieve(1M)` | `78498` | 39.7 ms | **49.3 ms** | **1.24×** | 509.5 ms | **~10× faster** |
| `orders(262k)` | `9169761590` | 23.2 ms | **30.3 ms** | **1.31×** | 495.9 ms | **~16× faster** |
| `matmul(160x160)` | `1433664.25` | 24.8 ms | **38.8 ms** | **1.57×** | 1,334.4 ms | **~34× faster** |

---

## Architecture & Crates (11-Crate Workspace)

| Crate | Responsibility |
| :--- | :--- |
| `mayon-lexer` | Pythonic `INDENT`/`DEDENT` tokenizer with source spans |
| `mayon-parser` | Recursive-descent + Pratt AST parser (`export`, `own`/`ref`/`mut ref`, `requires`/`ensures`, generics, `impl`) |
| `mayon-hir` | High-level IR desugaring (`for ..`, `elif`, `+=`/`-=`, `impl` method mangling) |
| `mayon-typeck` | Static type checker, generic monomorphization, duplicate-definition checks, `.myni` interface loader, and `FuncAddr` validation for `thread_spawn` |
| `mayon-mir` | CFG-based mid-level IR with explicit `Drop` insertion and fixed-point forward dataflow move/borrow analysis |
| `mayon-borrowck` | Ownership/borrow checker (`Strict` & `Ergonomic` auto-`Rc` modes) |
| `mayon-verify` | Contract verifier, checked constant folding, content-addressed `ProofCache`, and loop bounds-check elimination |
| `mayon-codegen-cranelift` | Cranelift JIT & AOT (`.obj`/`.o`/`.mylib`) backend with inline `#[repr(C)]` `List` access, loop-invariant `(data_ptr, len)` hoisting, and 2-level IR leaf-function inlining |
| `mayon-rt` | Thread-safe C-ABI runtime (`SyncCell<T>` containers, overwrite drops, OS threads, `Mutex`, `AtomicI64`, MPMC `Channel`, async `proc_spawn`/`wait`/`try_wait`/`kill`, FS/env/path/time) |
| `mayon-migrate` | Python-to-Mayon transpiler + `migration-report.md` generator |
| `mayon-driver` | `mayon` CLI (`repl`, `lex`, `parse`, `check`, `lint`, `run`, `build`, `build-lib`, `migrate`, `fmt`) |

---

## Built-in Concurrency & Multiprocessing

- **OS Threads:** `cpu_count()`, `thread_id()`, `thread_sleep_ms(ms)`, `thread_spawn(worker, arg)`, `thread_join(handle)`, `thread_is_finished(handle)`
- **Synchronization:** `mutex_new`/`lock`/`unlock`/`free`, `atomic_new`/`load`/`store`/`add`/`cas`/`free`, `chan_new`/`send`/`recv`/`try_recv`/`len`/`close`/`free`
- **Multiprocessing:** `proc_spawn(cmd)`, `proc_pid(handle)`, `proc_wait(handle)`, `proc_try_wait(handle)`, `proc_kill(handle)`, `proc_run(cmd)`, `proc_output(cmd)`

See [docs/07-runtime-stdlib-interop.md](file:///x:/BalaDev/pycompiler/docs/07-runtime-stdlib-interop.md) for the complete C-ABI specification and production worker-pool examples.

---

## Known Preview Limitations (`v0.1.0-preview`)

This release is a **Developer Preview**, not yet recommended for mission-critical production services:
- Runtime traps (division by zero, contract failures, OOB/null handles) currently terminate the process via `std::process::exit` rather than recoverable unwinding/exceptions.
- No structured `Result`/`Option`/`try`/`except` syntax yet; stdlib errors are exposed via thread-local `last_error()`.
- Bounds-check elimination does not yet track list aliasing under `Ergonomic` borrow mode, and `ProofCache` is in-memory per invocation.
- `mayon build` currently invokes `rustc` as the linker; `mayon fmt` strips comments; `mayon migrate` uses line heuristics rather than a full Python AST parser.
- LLVM `--release` backend (for auto-SIMD on workloads like `matmul`), networking (`std.net`), async/await runtime, and LSP/DWARF debugging are planned in [docs/09-roadmap.md](file:///x:/BalaDev/pycompiler/docs/09-roadmap.md).

---

## Documentation & Examples

- **Full Language Design:** [docs/README.md](file:///x:/BalaDev/pycompiler/docs/README.md)
- **Benchmarks (CPython & Rust `-C opt-level=3`):** [benchmarks/README.md](file:///x:/BalaDev/pycompiler/benchmarks/README.md)
- **Runnable Examples:** [examples/README.md](file:///x:/BalaDev/pycompiler/examples/README.md)

---

## License & Attribution

Created and maintained by **BALAVIGNESH M**.

Licensed under the **Business Source License 1.1 (BSL 1.1)** — see [LICENSE](file:///x:/BalaDev/pycompiler/LICENSE).

- **Free:** Non-production, personal/educational use, and commercial production use for organizations under **\$1,000,000 USD** annual gross revenue (excluding competing hosted compiler/registry services).
- **Commercial Enterprise Licenses:** Contact `balavignesh@infidos.com` or `crystelpheonix@gmail.com`.
- **Change Date:** Converts to Apache-2.0 on **2030-12-23**.
