# Mayon

**Mayon** (`.myn`) is a statically typed, compiled systems programming language with **Python syntax**, **Rust-level native speed and zero-GC memory safety**, **fast Cranelift compilation**, **compile-time contracts** (`requires`/`ensures`), **Java-style opaque cross-team packages** (`.myni` + `.mylib`), and a **Python-to-Mayon transpiler** (`mayon migrate`).

Supports **Windows, macOS, and Linux** builds.

---

## Quick Start

```powershell
# Run all workspace tests
cargo test --workspace

# Run an example via Cranelift JIT
cargo run -p mayon-driver -- run examples/fib.myn

# Run with release optimization & bounds-check elimination
cargo run --release -p mayon-driver -- run --release examples/list_sum.myn

# Build an opaque cross-team package (.myni interface + .mylib binary)
cargo run -p mayon-driver -- build-lib examples/payments.myn target/pkg

# Check multiple files in parallel (including .myni contract verification)
cargo run -p mayon-driver -- check examples/checkout.myn examples/list_sum.myn

# Transpile an existing Python script to Mayon
cargo run -p mayon-driver -- migrate benchmarks/bench_fib.py target/migrated_fib.myn
```

---

## Architecture & Crates

| Crate | Responsibility |
| :--- | :--- |
| `mayon-lexer` | Pythonic `INDENT`/`DEDENT` tokenizer |
| `mayon-parser` | Recursive-descent + Pratt AST parser (`export`, `own`/`ref`/`mut ref`, `requires`/`ensures`) |
| `mayon-hir` | High-level IR desugaring (`for ..`, `elif`, `+=`/`-=`) |
| `mayon-typeck` | Static type checker, local inference, and `.myni` interface loader |
| `mayon-borrowck` | Ownership/borrow checker (`Strict` & `Ergonomic` auto-`Rc` modes) |
| `mayon-verify` | Contract verifier, content-addressed `ProofCache`, and loop bounds-check elimination |
| `mayon-codegen-cranelift` | Cranelift JIT runner, `.myni`/`.mylib` emitter, and runtime shims (`List[int]`, `Drop`, `print_str`) |
| `mayon-migrate` | Python-to-Mayon transpiler + `migration-report.md` generator |
| `mayon-driver` | `mayon` CLI (`lex`, `parse`, `check`, `lint`, `run`, `build-lib`, `migrate`, `fmt`) |

---

## Documentation & Examples

- **Full Language Design:** [docs/README.md](file:///x:/BalaDev/pycompiler/docs/README.md)
- **Runnable Examples:** [examples/README.md](file:///x:/BalaDev/pycompiler/examples/README.md)

---

## License

Licensed under the **Business Source License 1.1 (BSL 1.1)** — see [LICENSE](file:///x:/BalaDev/pycompiler/LICENSE).

- **Free:** Non-production, personal/educational use, and commercial production use for organizations under **\$1,000,000 USD** annual gross revenue (excluding competing hosted compiler/registry services).
- **Commercial Enterprise Licenses:** Contact `balavignesh@infidos.com` or `crystelpheonix@gmail.com`.
- **Change Date:** Converts to Apache-2.0 on **2030-12-23**.
