# Changelog

All notable changes to **Mayon** are documented in this file.

## [Unreleased]

## [0.3.0] - 2027-01-02

### Added
- **F-Strings & Dict Literals (`v0.3.0` Phase 6):**
  - Added Pythonic f-strings (`f"..."` with arbitrary expressions and `{{`/`}}` escapes) and Dict literals (`{"k": v}`, `{}`) across `mayon-lexer`, `mayon-parser`, `mayon-hir`, `mayon-typeck`, `mayon-mir`, `mayon-verify`, `mayon-codegen-cranelift`, and `mayon-mvm`.
- **Bitwise Operators & Unified `print(...)` (`v0.3.0` Phase 5):**
  - Added full systems bitwise operators (`&`, `|`, `^`, `<<`, `>>`, `~`) with Python/Rust precedence across `mayon-lexer`, `mayon-parser`, `mayon-typeck` (including `const` folding), `mayon-verify`, `mayon-codegen-cranelift`, and `mayon-mvm`.
  - Added polymorphic `print(x)` supporting `int`, `float`, `bool`, and `str`.
- **Portable Multi-Module & `mayon.toml` Project Bundling (`v0.3.0` Phase 4):**
  - Added recursive local `.myn` module merging (`merge_local_modules`) in `mayon-driver` so multi-file projects compile into self-contained `.mync` v2 bundles (as well as `mayon run` and `mayon build`) while preserving `.myni`/`.mylib` opaque package imports.
  - Added `mayon.toml` project directory resolution (`resolve_project_entry`) supporting `mayon build --portable <project_dir>` and `mayon run <project_dir>`.
  - Measured 3-file `heavy_matrix_app` (`mayon.toml` + `vec_ops.myn` + `matrix_kernel.myn` + `main.myn`): **1,222 B** `.mync` v2 bundle (`4` merged functions), `0.77 ms` decode+verify, `4 ms` cold JIT, `20.53 ms` min / `20.92 ms` avg warm run.
- **MVM Multi-Project Host & Isolation (`v0.3.0` Phase 3):**
  - Added `MvmHost` (`crates/mayon-mvm/src/host.rs`) supporting multi-bundle loading, in-process shared `MvmEngine` execution with `catch_unwind` panic isolation, and out-of-process isolated execution (`--isolate`, `--parallel`, `--timeout-ms`, `--env K=V`).
  - Added `mvm host [--release|--fast] [--isolate] [--parallel] [--timeout-ms N] [--env K=V] <a.mync> [b.mync ...]` and `--env K=V` support to `mvm run`.
  - Measured 3-project heavy benchmark (`h1_1_gemm` + `h3_1_vm` + `h1_4_nbody`): `945 ms` total wall time in-process vs. `668 ms` with `--isolate --parallel` (**1.41×** wall-time speedup with full process isolation).
- **MVM `MvmEngine` JIT Cache & Benchmarking (`v0.3.0` Phase 2):**
  - Separated Cranelift JIT compilation from execution via `CompiledJitProgram` and `jit_compile_with_opt` in `mayon-codegen-cranelift`.
  - Added `MvmEngine` in `mayon-mvm::cache` with in-memory compiled-program caching, deterministic `CacheKey` (bundle hash + arch/os + opt level + `MVM_RT_ABI_VERSION`), and persistent metadata tracking in `~/.mayon/mvm-cache/` (overridable via `MAYON_MVM_CACHE_DIR`).
  - Added `mvm bench [--iterations N] [--release|--fast] <file.mync>` and `mvm cache <path|list|clear>` CLI commands.
  - Measured `mvm bench --iterations 5` on heavy workloads: `h1_1_gemm` (`1.12 ms` decode, `6 ms` cold JIT, `219.19 ms` min / `244.50 ms` avg warm, `83.3%` hit rate) and `h3_1_vm` (`0.78 ms` decode, `5 ms` cold JIT, `246.14 ms` min / `252.28 ms` avg warm, `83.3%` hit rate).
- **MVM `.mync` Format v2 (`v0.3.0` Phase 1):**
  - Upgraded `.mync` bundles to Format `v2` (`MVM_FORMAT_VERSION = 2`) with **SHA-256** payload integrity verification, **zlib** compression (`FLAG_COMPRESSED`), deduplicated **string table** interning (`FLAG_STRING_TABLE`), and optional **`--strip-spans`** (`FLAG_STRIP_SPANS`) while preserving full backward compatibility with Format `v1` bundles.
  - Added `--strip-spans` and `--no-compress` flags to `mayon build --portable`, and updated `mvm inspect` / `mayon inspect` to display SHA-256, compression, string table, and span metadata.
  - Measured bundle size reduction on heavy benchmarks: `h1_1_gemm` (`8,227 B` → `1,904 B` default `-76.9%`, `545 B` stripped `-93.4%`) and `h3_1_vm` (`12,464 B` → `2,508 B` default `-79.9%`, `590 B` stripped `-95.3%`).
- **Tier 1–3 Standard Library:** Added `math`, `re`, `datetime`, `logging`, `pathlib`, `sys`, `hashlib`, `secrets`, `base64`, `urllib`, `csv`, `zlib`, `uuid`, `subprocess`, `sqlite3` (bundled), and `unittest`, plus examples `16_tier1_stdlib.myn`–`18_tier3_stdlib.myn`.
- **Licensing, Terms & Notices:** Added [REGISTRY_TOS.md](REGISTRY_TOS.md) (draft `v1.0.0` registry terms), [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) (`143` crates, `0` copyleft-only), [crates/mayon-migrate/LICENSE](crates/mayon-migrate/LICENSE), and [crates/mayon-mvm/LICENSE](crates/mayon-mvm/LICENSE).
- **Installer License Bundling:** Bundled all licenses, `REGISTRY_TOS.md`, and `THIRD_PARTY_NOTICES.md` into the Windows `.msi` (combined 3-license EULA RTF + `licenses\`), Linux `.deb` (`/usr/share/doc/mayon/`), and macOS `.pkg` (`/usr/local/share/doc/mayon/`).
- **Cargo Feature Separation:** Added optional `migrate`, `mvm`, and `proprietary` features to `mayon-driver` (`default = []` produces a pure `Apache-2.0` compiler binary).

### Changed
- **License Update:** Switched the core compiler and runtime (`mayon_rt`, stdlib, LSP, REPL) from BSL 1.1 to **Apache License, Version 2.0**; `mayon-migrate` and `mayon-mvm` are licensed separately under proprietary source-available terms (free for non-commercial and non-production use).
- **Permissive Dependency Cleanup:** Configured `rustpython-parser` in `mayon-migrate` to use `num-bigint` (`MIT OR Apache-2.0`) instead of `malachite-bigint` (`LGPL-3.0-only`), removing all 5 `malachite*` crates and 6 unused transitive helpers.

### Fixed
- **Windows Linking & Fallback:** Linked dynamic MSVC CRT (`msvcrt`, `ucrt`, `vcruntime`) with `/NODEFAULTLIB` for static CRT libs under MSVC `clang`, and updated `rustc` linker fallback to scan Cargo `build/<crate>/<hash>/out/` directories with Tier 1–3 runtime symbols.
- **Clippy Cleanups:** Resolved `manual_clamp`, unused `label`, and `collapsible_if` lints across `mayon-rt`, `mayon-codegen-cranelift`, and `mayon-migrate`.

## [0.2.0] - 2026-12-28

### Added
- **Mayon Virtual Machine (`mayon-mvm` / `mvm`):**
  - Added portable `.mync` binary bundle format (`MYNC` magic header, format version `1`, `FLAG_RELEASE_OPT`, 64-bit FNV-1a checksum).
  - Added standalone `mvm` runtime binary (`mvm <file.mync>`, `mvm run [--release|--fast] <file.mync>`, `mvm inspect <file.mync>`).
  - Integrated `mayon build --portable <file.myn> [out.mync]`, `mayon inspect <file.mync>`, and direct `.mync` execution into `mayon`.
- **Language Core:**
  - Top-level `const` declarations (compile-time folded).
  - Tagged `enum` (unit and payload variants) and exhaustive `match` / `case` pattern matching.
  - `Option[T]` / `Result[T, E]` with `?` error propagation.
- **Standard Library & Concurrency:**
  - Python-like modules: `io`, `os`, `time`, `tempfile`, `net`, `json`, `pdb`.
  - Streaming file handles, recursive directory ops, monotonic/UTC clocks, tempfiles, TCP/UDP/DNS/HTTP (`GET`/`POST`), OS threads, `Mutex`, `AtomicI64`, MPMC `Channel`, and async `proc_spawn`.
- **Tooling & Installers:**
  - Interactive source-level debugger (`mayon debug` / `mdb`, `breakpoint()`, `pdb.set_trace()`).
  - Built-in stdio Language Server (`mayon lsp`), `mayon new <project>`, `mayon --version`.
  - Standalone Windows `.msi`, `install.ps1`, and `install.sh` installers (no Rust required for end users).
- **Benchmarks:**
  - Added `benchmarks/heavy/` suite (14 production-scale workloads + 5 memory-safety parity checks).

### Changed
- **Runtime Hardening:** Per-scope refcounted `str` reclamation (zero leaks in long-running loops/servers), exact `line:col` runtime trap diagnostics, and crash-isolated recoverable REPL sessions.
- **Direct System-Linker AOT:** `mayon build` links directly via `cc`/`clang`/`gcc` + `mayon_rt` staticlib when available, with `rustc` fallback.
- **License:** Updated BSL 1.1 commercial threshold to **USD $1,200,000 (approx. INR 10 Crore)** annual gross revenue (converts to Apache-2.0 on **2041-12-23**).

## [0.1.0-preview] - Initial Developer Preview

### Added
- Initial 11-crate compiler pipeline (`mayon-lexer`, `mayon-parser`, `mayon-hir`, `mayon-typeck`, `mayon-mir`, `mayon-borrowck`, `mayon-verify`, `mayon-codegen-cranelift`, `mayon-rt`, `mayon-migrate`, `mayon-driver`).
- Cranelift JIT and AOT backends, `requires`/`ensures` contracts, bounds-check elimination, and `.myni`/`.mylib` opaque packages.
