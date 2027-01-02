# Mayon (`v0.3.0`)

**Invented & Developed by:** **BALAVIGNESH M**  
**Status:** Production Release (`v0.3.0`) — General-Purpose & MVM v2 Multi-Project Edition

**Mayon** (`.myn`) is a statically typed, compiled systems programming language with **Python syntax**, **near-Rust native execution speed and zero-GC memory safety**, **fast Cranelift compilation**, **built-in multithreading & multiprocessing**, **compile-time & runtime contracts** (`requires`/`ensures`), **Java-style opaque cross-team packages** (`.myni` + `.mylib`), **Python-like standard library modules** (`io`, `os`, `time`, `tempfile`, `net`, `json`, `pdb`), an interactive **source-level debugger (`mayon debug`)**, a **built-in LSP (`mayon lsp`)**, and a **Python-to-Mayon transpiler** (`mayon migrate`).

Supports **Windows, macOS, and Linux** as a standalone native toolchain — **no Rust installation required for end users**.

---

## Install Mayon (Standalone, No Rust Required)

<details open>
<summary><strong>Windows (Installer or PowerShell)</strong></summary>

1. **Windows `.msi` Installer (Recommended):** Download and run `mayon-0.3.0-x64.msi` from Releases — installs `mayon.exe` + `mayon_rt.lib` to `C:\Program Files\Mayon\bin` and adds `mayon` to your `PATH` automatically.
2. **PowerShell One-Liner:**
   ```powershell
   irm https://raw.githubusercontent.com/BALAVIGNESHDOSTRIX/mayon-lang/main/install.ps1 | iex
   ```

</details>

<details>
<summary><strong>macOS & Linux</strong></summary>

```bash
curl -fsSL https://raw.githubusercontent.com/BALAVIGNESHDOSTRIX/mayon-lang/main/install.sh | bash
```

</details>

Verify your installation from any terminal:

```bash
mayon --version
```

---

## Quick Start (Pure `mayon` CLI)

```bash
# Start the interactive Mayon shell (REPL)
mayon

# Create a new Mayon project (mayon.toml + main.myn)
mayon new hello_app
cd hello_app

# Run directly (just like `python main.myn`)
mayon main.myn

# Compile to a standalone native executable (AOT, no Rust required)
mayon build main.myn

# Build once, run anywhere via Mayon Virtual Machine (MVM v2)
mayon build --portable main.myn target/main.mync
mayon build --portable --strip-spans my_project/ target/app.mync
mvm inspect target/main.mync
mvm bench --iterations 5 target/main.mync
mvm host --isolate --parallel svc_a.mync svc_b.mync svc_c.mync
mvm cache list

# Launch the interactive source-level debugger (mdb)
mayon debug main.myn

# Start the built-in stdio Language Server (for VS Code / Neovim / Zed)
mayon lsp

# Build an opaque cross-team package (.myni interface + .mylib binary)
mayon build-lib payments.myn pkg_out

# Check multiple files in parallel
mayon check checkout.myn list_sum.myn

# Transpile an existing Python script to Mayon
mayon migrate app.py app.myn
```

---

## What's New in `v0.3.0`

- **General-Purpose Language Ergonomics:**
  - **F-Strings:** `f"hello {name}, sum={a + b}"` with arbitrary expressions and `{{`/`}}` escapes.
  - **Dict Literals:** `{"alice": 10, "bob": 25}` and `{}` (with `Dict[K, V]` type inference).
  - **Bitwise Operators:** Full systems-level `&`, `|`, `^`, `<<`, `>>`, `~` with Python/Rust precedence and `const` folding.
  - **Unified `print(...)`:** Polymorphic `print(x)` supporting `int`, `float`, `bool`, and `str`.
- **Mayon Virtual Machine (`MVM v2`) for Multiple Heavy Projects:**
  - **`.mync` Format v2:** SHA-256 integrity verification, `zlib` compression (`-76.9%` to `-79.9%` size reduction), deduplicated string table interning, `--strip-spans` (`-93.4%` to `-95.3%` size reduction), and full `v1` backward compatibility.
  - **`MvmEngine` JIT Cache & Benchmarking:** Content-addressed `~/.mayon/mvm-cache/` (`MAYON_MVM_CACHE_DIR`), `mvm bench --iterations N`, and `mvm cache <path|list|clear>`.
  - **`MvmHost` Multi-Project Supervisor:** `mvm host [--isolate] [--parallel] [--timeout-ms N] [--env K=V] <a.mync> [b.mync ...]` with per-app panic isolation and concurrent process isolation.
  - **Multi-File & `mayon.toml` Bundling:** Recursive local `.myn` module merging (`mayon build --portable <project_dir>`) while preserving `.myni`/`.mylib` opaque packages.
- **Tier 1–3 Standard Library & Dual-Scope Open-Core License:**
  - Added `math`, `re`, `datetime`, `logging`, `pathlib`, `sys`, `hashlib`, `secrets`, `base64`, `urllib`, `csv`, `zlib`, `uuid`, `subprocess`, bundled `sqlite3`, and `unittest`.
  - Core compiler, runtime, stdlib, LSP, and REPL licensed under **Apache-2.0**; `mayon-migrate` and `mayon-mvm` under proprietary source-available terms.

## What's New in `v0.2.0`

- **Language Core:** Top-level `const` (compile-time folded), tagged `enum` (unit & payload variants), exhaustive `match` / `case` pattern matching, and `Option[T]` / `Result[T, E]` with `?` propagation.
- **Runtime Hardening:** Refcounted per-scope `str` reclamation (zero leaks in long-running loops/servers), exact `line:col` runtime trap diagnostics, and crash-isolated recoverable REPL sessions.
- **Toolchain & DX:** Standalone installers (`.msi`, `install.ps1`, `install.sh`), `mayon new <project>`, `mayon --version`, direct system-linker AOT (`cc`/`clang`/`gcc` + `mayon_rt` staticlib), built-in `mayon lsp`, and interactive `(mdb)` debugger (`mayon debug`, `breakpoint()`, `pdb.set_trace()`).
- **Python-Like Stdlib:** `io`, `os`, `time`, `tempfile`, `net`, `json`, `pdb`, plus Tier 1–3 modules (`math`, `re`, `datetime`, `logging`, `pathlib`, `sys`, `hashlib`, `secrets`, `base64`, `urllib`, `csv`, `zlib`, `uuid`, `subprocess`, bundled `sqlite3`, and `unittest`).
- **Async & Concurrency:** `async def` / `await`, OS threads, `Mutex`, `AtomicI64`, MPMC `Channel`, and async `proc_spawn` (see [examples/14_async_sync_pipeline.myn](examples/14_async_sync_pipeline.myn)).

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

> **Heavy-Lift Suite (`v0.2.0` H1–H4 vs. Rust `-O3`):** See [benchmarks/heavy/README.md](benchmarks/heavy/README.md) for 14 production-scale workloads (512×512 GEMM, 5M Sort, 100k-node Dijkstra, 8-thread MPMC channels, 10M zero-GC heap churn) and 5 memory-safety parity checks.

### MVM v2 Benchmarks (`v0.3.0`)

Measured on Windows `x86_64` (`--release`):

| Workload | Bundle Size (v2 / Stripped) | Decode + Verify | Cold JIT | Warm Runs (5×) / Host Wall Time |
| :--- | :--- | ---: | ---: | :--- |
| `h1_1_gemm` (512×512) | 1,904 B (-76.9%) / 545 B (-93.4%) | 1.12 ms | 6 ms | min 219.19 ms / avg 244.50 ms (83.3% hit rate) |
| `h3_1_vm` (10M ops) | 2,508 B (-79.9%) / 590 B (-95.3%) | 0.78 ms | 5 ms | min 246.14 ms / avg 252.28 ms (83.3% hit rate) |
| `heavy_matrix_app` (`mayon.toml` + 3 `.myn`) | 1,222 B (4 merged fns) | 0.77 ms | 4 ms | min 20.53 ms / avg 20.92 ms |
| `xorshift_bench` (10M bitwise ops) | 500 B | — | 13 ms | min 51.09 ms / avg 52.37 ms |
| `dict_fstr_bench` (50k Dict literals + f-strings) | 546 B | 0.99 ms | 16 ms | min 43.56 ms / avg 45.20 ms |
| 3-Project Host (`h1_1_gemm` + `h3_1_vm` + `h1_4_nbody`) | 3 `.mync` v2 bundles | — | — | **945 ms** in-process → **668 ms** `--isolate --parallel` (**1.41×**) |

---

## Architecture & Crates (12-Crate Workspace)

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
| `mayon-migrate` | *(Proprietary add-on)* Python-to-Mayon transpiler (`rustpython-parser` + `num-bigint`) + `migration-report.md` generator |
| `mayon-mvm` | *(Proprietary add-on)* **Mayon Virtual Machine (`mvm`)** — portable `.mync` binary bundle codec, FNV-1a integrity verifier, and Cranelift JIT runner |
| `mayon-driver` | `mayon` CLI (`repl`, `new`, `debug`, `lsp`, `lex`, `parse`, `check`, `lint`, `run`, `build`, `build-lib`, `fmt`; optional `--features migrate`, `mvm`, or `proprietary`) |

---

## Built-in Concurrency & Multiprocessing

- **OS Threads:** `cpu_count()`, `thread_id()`, `thread_sleep_ms(ms)`, `thread_spawn(worker, arg)`, `thread_join(handle)`, `thread_is_finished(handle)`
- **Synchronization:** `mutex_new`/`lock`/`unlock`/`free`, `atomic_new`/`load`/`store`/`add`/`cas`/`free`, `chan_new`/`send`/`recv`/`try_recv`/`len`/`close`/`free`
- **Multiprocessing:** `proc_spawn(cmd)`, `proc_pid(handle)`, `proc_wait(handle)`, `proc_try_wait(handle)`, `proc_kill(handle)`, `proc_run(cmd)`, `proc_output(cmd)`

See the [Official Documentation](https://docs.mayon-lang.infidos.com) for full stdlib and concurrency guides.

---

## Building from Source (Compiler Contributors)

Only needed if you are hacking on `mayonc` itself:

```powershell
# Run all workspace tests
cargo test --workspace

# Build pure Apache-2.0 `mayon` CLI (default)
cargo build --release -p mayon-driver -p mayon-rt

# Build with proprietary add-ons (`mayon migrate` + `mayon build --portable`)
cargo build --release -p mayon-driver -p mayon-mvm -p mayon-rt --features mayon-driver/proprietary

# Install locally from source into ~/.mayon/bin
.\install.ps1          # Windows
./install.sh           # macOS / Linux

# Build the Windows .msi installer
.\installer\build_msi.ps1
```

---

## Upcoming (`v0.4.0+`)

- `interface` definitions & `impl Interface for Struct` blocks, closures/lambdas, tuples `(A, B)` with destructuring, compiler-checked `@decorators`, and comment-preserving `mayon fmt`.
- Alias-aware bounds-check elimination under `Ergonomic` mode and persistent on-disk `ProofCache`.
- LLVM `--release` backend (LTO, PGO, auto-SIMD for `matmul`), TLS/HTTPS, and DWARF/PDB native debug info.
- **Coming Soon — Ecosystem & Platform:** Official **Mayon Package Registry** (`registry.mayon-lang.infidos.com`, Git-indexed free public OSS + Pro/Team hosted private & prebuilt `.mylib` packages), Cross-OS `.mylib` Build Farm, **`mayon deploy`** managed hosting, and hosted `mayon-migrate` SaaS / `mayon-mvm` Enterprise (see [REGISTRY_TOS.md](REGISTRY_TOS.md)).

---

## Documentation & Examples

- **Official Documentation:** [docs.mayon-lang.infidos.com](https://docs.mayon-lang.infidos.com)
- **Benchmarks (CPython & Rust `-C opt-level=3`):** [benchmarks/README.md](benchmarks/README.md)
- **Runnable Examples:** [examples/README.md](examples/README.md)

---

## License, Open-Core Model & Attribution

Created and maintained by **BALAVIGNESH M** (Salem, Tamil Nadu, India).

This repository uses a **dual-scope open-core license**:
- **Core Compiler & Runtime (`Apache-2.0`):** All core crates (`mayon-lexer`, `mayon-parser`, `mayon-hir`, `mayon-typeck`, `mayon-mir`, `mayon-borrowck`, `mayon-verify`, `mayon-codegen-cranelift`, `mayon-rt`, and `mayon-driver`) are free and open source under the [Apache License 2.0](LICENSE) — use, modify, and ship commercial native apps built with `mayon build` with **no revenue limits and no royalties**.
- **Proprietary Add-Ons (`mayon-migrate` & `mayon-mvm`):** **Free for non-commercial and non-production use only** (personal, student, academic, hobby, evaluation). Commercial or production use requires a paid license — see [crates/mayon-migrate/LICENSE](crates/mayon-migrate/LICENSE) and [crates/mayon-mvm/LICENSE](crates/mayon-mvm/LICENSE).

*(The **"Mayon"** name and brand remain trademarks reserved for official releases; see Section 6 of [LICENSE](LICENSE). Third-party dependency attributions are documented in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).)*

### Free Tier vs. Paid Tier

| Area | Free Tier (Open Source & Evaluation) | Paid Tier (Commercial & Teams) |
| --- | --- | --- |
| **Compiler, Runtime & Stdlib** ([LICENSE](LICENSE)) | Full `Apache-2.0` compiler (`mayon run` / `mayon build`), `mayon_rt`, stdlib, LSP, REPL & installers — commercial native apps free forever | — *(always free & open source)* |
| **Mayon MVM (`mayon-mvm`)** ([LICENSE](crates/mayon-mvm/LICENSE)) | Free for **non-commercial & non-production** use (personal, student, evaluation) | Paid commercial/production license + Enterprise security (sandboxing, signed `.mync`, audit logs) |
| **Python → Mayon (`mayon-migrate`)** ([LICENSE](crates/mayon-migrate/LICENSE)) | Free for **non-commercial & non-production** use (personal, student, evaluation) | Paid commercial/production license, whole-repo migration & test-parity services |
| **Package Registry** ([REGISTRY_TOS.md](REGISTRY_TOS.md)) | Free browsing & **free Git-indexed public OSS packages** (metadata + commit SHA + checksum) | **Pro / Team** (₹499/mo or ₹4,999/yr): hosted private packages, cached tarballs, prebuilt `.mylib` binaries, 25 GB storage, team seats, scoped tokens, security scans & signed artifacts |
| **Verification & Compliance (`mayon-verify`)** | Built-in compiler checks | Paid audit/proof reports & CI compliance dashboards *(planned)* |
| **Cloud Deploy** | Self-host compiled native binaries anywhere | Managed one-click hosting tuned for Mayon apps *(planned)* |
| **Enterprise Support & SLAs** | Community GitHub issues & docs | Annual support contracts, SLAs, custom native bindings & training |

Contact: `balavignesh@infidos.com` | `crystelpheonix@gmail.com`
