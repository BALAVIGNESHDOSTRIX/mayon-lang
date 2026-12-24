# Mayon Language Examples

Run any executable example with:
```powershell
cargo run -p mayon-driver -- run examples/<file>.myn
```

| File | Feature Covered | Command | Status |
| :--- | :--- | :--- | :--- |
| [01_types.myn](file:///x:/BalaDev/pycompiler/examples/01_types.myn) | `int`, `float`, `bool`, `str`, `List[int]`, inference | `mayon run examples/01_types.myn` | Runs natively |
| [02_if_else.myn](file:///x:/BalaDev/pycompiler/examples/02_if_else.myn) | `if`/`elif`/`else`, `and`/`or`/`not`, comparisons | `mayon run examples/02_if_else.myn` | Runs natively |
| [03_loops.myn](file:///x:/BalaDev/pycompiler/examples/03_loops.myn) | `for ..`, `while`, `+=`/`-=`, bounds-check elimination | `mayon run examples/03_loops.myn` | Runs natively |
| [04_functions.myn](file:///x:/BalaDev/pycompiler/examples/04_functions.myn) | Functions, parameters, recursion | `mayon run examples/04_functions.myn` | Runs natively |
| [05_ownership.myn](file:///x:/BalaDev/pycompiler/examples/05_ownership.myn) | `own`, `ref`, `mut ref` borrowing | `mayon run examples/05_ownership.myn` | Runs natively |
| [06_contracts.myn](file:///x:/BalaDev/pycompiler/examples/06_contracts.myn) | `requires` / `ensures` compile-time contracts | `mayon run examples/06_contracts.myn` | Runs natively |
| [07_custom_types_struct.myn](file:///x:/BalaDev/pycompiler/examples/07_custom_types_struct.myn) | Custom `struct` instantiation & field access | `mayon run examples/07_custom_types_struct.myn` | Runs natively |
| [08_opaque_export.myn](file:///x:/BalaDev/pycompiler/examples/08_opaque_export.myn) | `export def` + `.myni`/`.mylib` opaque build | `mayon build-lib examples/08_opaque_export.myn target/pkg` | Emits `.myni` + `.mylib` |
| [09_dict.myn](file:///x:/BalaDev/pycompiler/examples/09_dict.myn) | `Dict[str, int]` (`dict_new`, `.set`, `.get`, `.has`) | `mayon run examples/09_dict.myn` | Runs natively |

## Features Not Yet in Codegen
- **Class Inheritance:** Mayon intentionally uses `struct` composition + `interface`/`impl` (like Rust/Go) rather than class inheritance; `interface`/`impl` is designed in [01-language-spec.md](file:///x:/BalaDev/pycompiler/docs/01-language-spec.md) and not yet implemented in the parser/codegen.
- **Runtime Parallelism / Multiprocessing:** Compiler checking (`mayon check f1.myn f2.myn`) runs in parallel across CPU cores today, while in-language `std.thread` / `parallel for` / `std.process` are designed in [07-runtime-stdlib-interop.md](file:///x:/BalaDev/pycompiler/docs/07-runtime-stdlib-interop.md) and not yet wired into the runtime.
