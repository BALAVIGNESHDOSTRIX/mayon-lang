# Contributing to Mayon

Thank you for your interest in contributing to **Mayon**! We welcome bug reports, documentation improvements, benchmarks, and compiler/runtime pull requests.

Please read our [Code of Conduct](CODE_OF_CONDUCT.md) before participating.

---

## Development Setup

### Prerequisites
- **Rust stable toolchain** (`rustup` + `cargo`)
- **System C linker** (`cc`/`clang`/`gcc` or MSVC Build Tools on Windows) for AOT linking tests

### Build & Test Commands

```bash
# Run all workspace unit & integration tests
cargo test --workspace

# Run Clippy with strict warnings-as-errors (matches CI)
cargo clippy --workspace --all-targets -- -D warnings

# Check formatting
cargo fmt --all -- --check
```

---

## 12-Crate Workspace Overview

| Crate | Purpose |
| :--- | :--- |
| `crates/mayon-lexer` | Indentation-aware tokenizer (`INDENT`/`DEDENT`) with source spans |
| `crates/mayon-parser` | Recursive-descent + Pratt AST parser |
| `crates/mayon-hir` | High-level IR desugaring |
| `crates/mayon-typeck` | Static type checker, `const` folding, `.myni` interface loader |
| `crates/mayon-mir` | CFG mid-level IR, explicit `Drop` insertion, dataflow analysis |
| `crates/mayon-borrowck` | Ownership & borrow checker (`Strict` & `Ergonomic` modes) |
| `crates/mayon-verify` | Contract verifier (`requires`/`ensures`), `ProofCache`, bounds-check elimination |
| `crates/mayon-codegen-cranelift` | Cranelift JIT & AOT object/library backend |
| `crates/mayon-rt` | Thread-safe C-ABI runtime & stdlib (`io`, `os`, `net`, `json`, threads) |
| `crates/mayon-migrate` | Python-to-Mayon transpiler |
| `crates/mayon-mvm` | **Mayon Virtual Machine (`mvm`)** — `.mync` codec & portable JIT runner |
| `crates/mayon-driver` | `mayon` CLI, REPL, LSP, and `mdb` debugger |

---

## Pull Request Checklist

1. **Keep PRs focused:** One feature or bug fix per pull request.
2. **Add tests:** Include unit tests in the relevant crate for any new syntax, type rule, runtime function, or bug fix.
3. **Pass all checks:**
   - `cargo test --workspace` passes
   - `cargo clippy --workspace --all-targets -- -D warnings` passes with 0 warnings
   - `cargo fmt --all` applied
4. **No generated artifacts:** Do not commit `target/`, `.exe`, `.msi`, `.mylib`, `.myni`, or `.mync` files.

---

## Licensing of Contributions

- **Core crates** (everything except `crates/mayon-migrate` and `crates/mayon-mvm`) are licensed under the **Apache License, Version 2.0**; see [LICENSE](LICENSE). By submitting a pull request to those crates, you agree that your contributions are licensed under the **Apache License, Version 2.0**.
- **Proprietary add-on crates** (`crates/mayon-migrate` and `crates/mayon-mvm`) are licensed under their own proprietary source-available licenses (free for non-commercial & non-production use; paid for commercial/production use); see [crates/mayon-migrate/LICENSE](crates/mayon-migrate/LICENSE) and [crates/mayon-mvm/LICENSE](crates/mayon-mvm/LICENSE). By submitting a pull request to those crates, you agree to grant Licensor rights to license your contribution under those terms.
