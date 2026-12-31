# Changelog

All notable changes to **Mayon** are documented in this file.

## [Unreleased]

### Added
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
