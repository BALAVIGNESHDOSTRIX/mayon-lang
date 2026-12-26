<p align="center">
  <img src="docs/assets/mayon-logo.svg" alt="Mayon Logo" width="128" height="128" />
</p>

# Mayon (`v0.2.0`)

**Invented & Developed by:** **BALAVIGNESH M**  
**Status:** Initial Production Release (`v0.2.0`)

**Mayon** (`.myn`) is a statically typed, compiled systems programming language with **Python syntax**, **near-Rust native execution speed and zero-GC memory safety**, **fast Cranelift compilation**, **built-in multithreading & multiprocessing**, **compile-time & runtime contracts** (`requires`/`ensures`), **Java-style opaque cross-team packages** (`.myni` + `.mylib`), **Python-like standard library modules** (`io`, `os`, `time`, `tempfile`, `net`, `json`, `pdb`), an interactive **source-level debugger (`mayon debug`)**, a **built-in LSP (`mayon lsp`)**, and a **Python-to-Mayon transpiler** (`mayon migrate`).

Supports **Windows, macOS, and Linux** builds.

---

## Quick Start

```powershell
# Run all workspace tests (94 tests)
cargo test --workspace

# Run an example via Cranelift JIT
cargo run -p mayon-driver -- run examples/12_stdlib_and_debugger.myn

# Run with release optimization & bounds-check elimination
cargo run --release -p mayon-driver -- run --release examples/list_sum.myn

# Build a standalone native executable (AOT, direct system linker or rustc fallback)
cargo run --release -p mayon-driver -- build benchmarks/bench_parallel.myn target/bench_parallel.exe

# Launch the interactive source-level debugger (mdb)
cargo run -p mayon-driver -- debug examples/12_stdlib_and_debugger.myn

# Start the built-in stdio Language Server (LSP)
cargo run -p mayon-driver -- lsp

# Build an opaque cross-team package (.myni interface + .mylib binary)
cargo run -p mayon-driver -- build-lib examples/payments.myn target/pkg

# Check multiple files in parallel (aggregates diagnostics across all files)
cargo run -p mayon-driver -- check examples/checkout.myn examples/list_sum.myn

# Transpile an existing Python script to Mayon
cargo run -p mayon-driver -- migrate benchmarks/bench_orders.py target/migrated_orders.myn
```

---

## What's New in `v0.2.0`

- **Language Core:** Top-level `const` (compile-time folded), tagged `enum` (unit & payload variants), exhaustive `match` / `case` pattern matching, and `Option[T]` / `Result[T, E]` with `?` propagation.
- **Runtime Hardening:** Refcounted per-scope `str` reclamation (zero leaks in long-running loops/servers), exact `line:col` runtime trap diagnostics, and crash-isolated recoverable REPL sessions.
- **Toolchain & DX:** Direct system-linker AOT (`cc`/`clang`/`gcc` + `mayon_rt` staticlib without requiring `rustc`), built-in `mayon lsp` (JSON-RPC 2.0 diagnostics, hover, document symbols), and interactive `(mdb)` debugger (`mayon debug`, `breakpoint()`, `pdb.set_trace()`).
- **Python-Like Stdlib (`import io`, `os`, `time`, `tempfile`, `net`, `json`, `pdb`):** Streaming file handles (`io.open`, `readline`, `readlines`, `seek`, `tell`), recursive directory ops (`os.makedirs`, `os.rmtree`, `os.args`), monotonic/UTC clocks (`time.perf_counter`, `utc_iso`, `format_utc`), tempfiles (`tempfile.mkstemp`, `mkdtemp`, `write_temp`), zero-dependency JSON, and TCP/UDP/DNS/HTTP (`GET` & `POST`).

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
| `mayon-parser` | Recursive-descent + Pratt AST parser (`const`, `enum`, `match`/`case`, `?`, `export`, `own`/`ref`/`mut ref`, `requires`/`ensures`, generics, `impl`) |
| `mayon-hir` | High-level IR desugaring (`for ..`, `elif`, `+=`/`-=`, `impl` method mangling) |
| `mayon-typeck` | Static type checker, `const` folding, exhaustive `match`, `Option`/`Result`/`?`, stdlib module resolution, generic monomorphization, `.myni` interface loader |
| `mayon-mir` | CFG-based mid-level IR with explicit `Drop` insertion and fixed-point forward dataflow move/borrow analysis |
| `mayon-borrowck` | Ownership/borrow checker (`Strict` & `Ergonomic` auto-`Rc` modes) |
| `mayon-verify` | Contract verifier, checked constant folding, content-addressed `ProofCache`, and loop bounds-check elimination |
| `mayon-codegen-cranelift` | Cranelift JIT (including `jit_run_debug`) & AOT (`.obj`/`.o`/`.mylib` + C-ABI `main`) backend with inline `#[repr(C)]` `List` access, loop-invariant hoisting, and IR inlining |
| `mayon-rt` | Thread-safe C-ABI runtime (refcounted `str`/`List`/`Dict`/`Struct`/`Enum`, OS threads, `Mutex`, `AtomicI64`, MPMC `Channel`, async `proc_spawn`, streaming `io`, `os`, `time`, `tempfile`, `json`, TCP/UDP/DNS/HTTP, `(mdb)` debugger) |
| `mayon-migrate` | Python-to-Mayon transpiler + `migration-report.md` generator |
| `mayon-driver` | `mayon` CLI (`repl`, `debug`, `lsp`, `lex`, `parse`, `check`, `lint`, `run`, `build`, `build-lib`, `migrate`, `fmt`) |

---

## Built-in Concurrency & Multiprocessing

- **OS Threads:** `cpu_count()`, `thread_id()`, `thread_sleep_ms(ms)`, `thread_spawn(worker, arg)`, `thread_join(handle)`, `thread_is_finished(handle)`
- **Synchronization:** `mutex_new`/`lock`/`unlock`/`free`, `atomic_new`/`load`/`store`/`add`/`cas`/`free`, `chan_new`/`send`/`recv`/`try_recv`/`len`/`close`/`free`
- **Multiprocessing:** `proc_spawn(cmd)`, `proc_pid(handle)`, `proc_wait(handle)`, `proc_try_wait(handle)`, `proc_kill(handle)`, `proc_run(cmd)`, `proc_output(cmd)`

See [docs/07-runtime-stdlib-interop.md](docs/07-runtime-stdlib-interop.md) for the complete C-ABI specification and worker-pool examples.

---

## Upcoming (`v0.3.0+`)

- `interface` definitions & `impl Interface for Struct` blocks, compiler-checked `@decorators`, and comment-preserving `mayon fmt`.
- Alias-aware bounds-check elimination under `Ergonomic` mode and persistent on-disk `ProofCache`.
- LLVM `--release` backend (LTO, PGO, auto-SIMD for `matmul`), `async`/`await`, TLS/HTTPS, and DWARF/PDB native debug info — see [docs/09-roadmap.md](docs/09-roadmap.md).

---

## Documentation & Examples

- **Full Language Design:** [docs/README.md](docs/README.md)
- **Benchmarks (CPython & Rust `-C opt-level=3`):** [benchmarks/README.md](benchmarks/README.md)
- **Runnable Examples:** [examples/README.md](examples/README.md)

---

## License & Attribution

Created and maintained by **BALAVIGNESH M**.

Licensed under the **Business Source License 1.1 (BSL 1.1)** — see [LICENSE](LICENSE).

- **Free:** Non-production, personal/educational use, and commercial production use for organizations under **\$1,000,000 USD** annual gross revenue (excluding competing hosted compiler/registry services).
- **Commercial Enterprise Licenses:** Contact `balavignesh@infidos.com` or `crystelpheonix@gmail.com`.
- **Change Date:** Converts to Apache-2.0 on **2030-12-23**.
