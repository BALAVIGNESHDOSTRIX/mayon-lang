# Third-Party Notices

This file documents the third-party open-source components used by the Mayon Compiler and runtime library (`mayon_rt`), generated from `cargo metadata`. Each component remains governed by its own respective license. Nothing in [LICENSE](LICENSE) restricts any rights granted to you directly under those third-party licenses.

## License Compatibility Summary

All direct and transitive dependencies in the current dependency graph offer permissive licenses compatible with the **Apache License 2.0** ([LICENSE](LICENSE)) and commercial distribution (MIT, Apache-2.0, Apache-2.0 WITH LLVM-exception, BSD, Zlib, Unlicense, CC0-1.0, Unicode-3.0/DFS-2016, and Public Domain). There are **no copyleft-only (GPL/LGPL-only)** crates in the dependency tree.

- `mayon-migrate` configures `rustpython-parser` `0.4` with `default-features = false, features = ["location", "num-bigint"]` to use `num-bigint` (`MIT OR Apache-2.0`) instead of `malachite-bigint` (`LGPL-3.0-only`).

## Direct Workspace Dependencies

| Crate | Used By | License | Purpose |
| --- | --- | --- | --- |
| `cranelift-codegen`, `cranelift-frontend`, `cranelift-jit`, `cranelift-module`, `cranelift-native`, `cranelift-object` | `mayon-codegen-cranelift` | `Apache-2.0 WITH LLVM-exception` | Native JIT & AOT machine-code generation |
| `regex` | `mayon-rt` | `MIT OR Apache-2.0` | Regular expressions (`re`) |
| `sha2` | `mayon-rt` | `MIT OR Apache-2.0` | SHA-256 / SHA-512 hashing (`hashlib`) |
| `hmac` | `mayon-rt` | `MIT OR Apache-2.0` | HMAC-SHA256 (`hashlib`) |
| `base64` | `mayon-rt` | `MIT OR Apache-2.0` | Base64 encoding/decoding (`base64`) |
| `flate2` | `mayon-rt` | `MIT OR Apache-2.0` | Zlib compression/decompression (`zlib`) |
| `getrandom` | `mayon-rt` | `MIT OR Apache-2.0` | OS CSPRNG (`secrets`, `uuid`) |
| `rusqlite` (bundled SQLite3) | `mayon-rt` | `MIT` (SQLite3 is Public Domain) | Embedded SQLite database (`sqlite3`) |
| `rustpython-parser` (`num-bigint`) | `mayon-migrate` | `MIT` | Python AST parser for migration tool |

## Dual-License Choices

Where a dependency offers multiple license choices (such as `MIT OR Apache-2.0`, or `MIT OR Apache-2.0 OR LGPL-2.1-or-later` for `r-efi`), Mayon elects the permissive **MIT** or **Apache-2.0** license option.

## Complete Dependency List (143 Crates)

| Crate | Version | SPDX License | Repository |
| --- | --- | --- | --- |
| `adler2` | `2.0.1` | `0BSD OR MIT OR Apache-2.0` | [link](https://github.com/oyvindln/adler2) |
| `adler32furious` | `0.1.2` | `MIT OR Apache-2.0` | [link](https://github.com/srijs/adler32furious) |
| `ahash` | `0.8.17` | `MIT OR Apache-2.0` | [link](https://github.com/tkaitchuck/ahash) |
| `aho-corasick` | `1.1.5` | `Unlicense OR MIT` | [link](https://github.com/BurntSushi/aho-corasick) |
| `allocator-api2` | `0.2.22` | `MIT OR Apache-2.0` | [link](https://github.com/zakarumych/allocator-api2) |
| `anyhow` | `1.0.105` | `MIT OR Apache-2.0` | [link](https://github.com/dtolnay/anyhow) |
| `arbitrary` | `1.5.0` | `MIT OR Apache-2.0` | [link](https://github.com/rust-fuzz/arbitrary/) |
| `autocfg` | `1.5.2` | `Apache-2.0 OR MIT` | [link](https://github.com/cuviper/autocfg) |
| `base64` | `0.22.1` | `MIT OR Apache-2.0` | [link](https://github.com/marshallpierce/rust-base64) |
| `bitflags` | `1.3.2` | `MIT/Apache-2.0` | [link](https://github.com/bitflags/bitflags) |
| `bitflags` | `2.13.3` | `MIT OR Apache-2.0` | [link](https://github.com/bitflags/bitflags) |
| `block-buffer` | `0.10.4` | `MIT OR Apache-2.0` | [link](https://github.com/RustCrypto/utils) |
| `bumpalo` | `3.20.4` | `MIT OR Apache-2.0` | [link](https://github.com/fitzgen/bumpalo) |
| `cc` | `1.16.0` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/cc-rs) |
| `cfg-if` | `1.0.5` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/cfg-if) |
| `cpufeatures` | `0.2.17` | `MIT OR Apache-2.0` | [link](https://github.com/RustCrypto/utils) |
| `cranelift-bforest` | `0.116.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime) |
| `cranelift-bitset` | `0.116.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime) |
| `cranelift-codegen` | `0.116.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime) |
| `cranelift-codegen-meta` | `0.116.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime) |
| `cranelift-codegen-shared` | `0.116.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime) |
| `cranelift-control` | `0.116.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime) |
| `cranelift-entity` | `0.116.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime) |
| `cranelift-frontend` | `0.116.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime) |
| `cranelift-isle` | `0.116.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime/tree/main/cranelift/isle) |
| `cranelift-jit` | `0.116.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime) |
| `cranelift-module` | `0.116.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime) |
| `cranelift-native` | `0.116.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime) |
| `cranelift-object` | `0.116.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime) |
| `crc32fast` | `1.5.6` | `MIT OR Apache-2.0` | [link](https://github.com/srijs/rust-crc32fast) |
| `crunchy` | `0.2.4` | `MIT` | [link](https://github.com/eira-fransham/crunchy) |
| `crypto-common` | `0.1.7` | `MIT OR Apache-2.0` | [link](https://github.com/RustCrypto/traits) |
| `digest` | `0.10.7` | `MIT OR Apache-2.0` | [link](https://github.com/RustCrypto/traits) |
| `either` | `1.19.0` | `MIT OR Apache-2.0` | [link](https://github.com/rayon-rs/either) |
| `equivalent` | `1.0.3` | `Apache-2.0 OR MIT` | [link](https://github.com/indexmap-rs/equivalent) |
| `fallible-iterator` | `0.3.0` | `MIT/Apache-2.0` | [link](https://github.com/sfackler/rust-fallible-iterator) |
| `fallible-streaming-iterator` | `0.1.9` | `MIT/Apache-2.0` | [link](https://github.com/sfackler/fallible-streaming-iterator) |
| `find-msvc-tools` | `0.1.18` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/cc-rs) |
| `flate2` | `1.2.0` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/flate2-rs) |
| `foldhash` | `0.1.5` | `Zlib` | [link](https://github.com/orlp/foldhash) |
| `generic-array` | `0.14.7` | `MIT` | [link](https://github.com/fizyk20/generic-array.git) |
| `getopts` | `0.2.24` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/getopts) |
| `getrandom` | `0.2.17` | `MIT OR Apache-2.0` | [link](https://github.com/rust-random/getrandom) |
| `getrandom` | `0.4.4` | `MIT OR Apache-2.0` | [link](https://github.com/rust-random/getrandom) |
| `gimli` | `0.31.1` | `MIT OR Apache-2.0` | [link](https://github.com/gimli-rs/gimli) |
| `hashbrown` | `0.14.5` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/hashbrown) |
| `hashbrown` | `0.15.5` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/hashbrown) |
| `hashbrown` | `0.17.2` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/hashbrown) |
| `hashlink` | `0.9.1` | `MIT OR Apache-2.0` | [link](https://github.com/kyren/hashlink) |
| `heck` | `0.5.0` | `MIT OR Apache-2.0` | [link](https://github.com/withoutboats/heck) |
| `hmac` | `0.12.1` | `MIT OR Apache-2.0` | [link](https://github.com/RustCrypto/MACs) |
| `indexmap` | `2.15.0` | `Apache-2.0 OR MIT` | [link](https://github.com/indexmap-rs/indexmap) |
| `is-macro` | `0.3.8` | `Apache-2.0` | [link](https://github.com/dudykr/ddbase.git) |
| `itertools` | `0.11.0` | `MIT OR Apache-2.0` | [link](https://github.com/rust-itertools/itertools) |
| `js-sys` | `0.3.108` | `MIT OR Apache-2.0` | [link](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/js-sys) |
| `lalrpop-util` | `0.20.2` | `Apache-2.0 OR MIT` | [link](https://github.com/lalrpop/lalrpop) |
| `libc` | `0.2.192` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/libc) |
| `libsqlite3-sys` | `0.30.1` | `MIT` | [link](https://github.com/rusqlite/rusqlite) |
| `log` | `0.4.35` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/log) |
| `mach2` | `0.4.3` | `BSD-2-Clause OR MIT OR Apache-2.0` | [link](https://github.com/JohnTitor/mach2) |
| `memchr` | `2.8.4` | `Unlicense OR MIT` | [link](https://github.com/BurntSushi/memchr) |
| `miniz_oxide` | `0.9.1` | `MIT OR Zlib OR Apache-2.0` | [link](https://github.com/Frommi/miniz_oxide/tree/master/miniz_oxide) |
| `num-bigint` | `0.4.8` | `MIT OR Apache-2.0` | [link](https://github.com/rust-num/num-bigint) |
| `num-integer` | `0.1.47` | `MIT OR Apache-2.0` | [link](https://github.com/rust-num/num-integer) |
| `num-traits` | `0.2.19` | `MIT OR Apache-2.0` | [link](https://github.com/rust-num/num-traits) |
| `object` | `0.36.7` | `Apache-2.0 OR MIT` | [link](https://github.com/gimli-rs/object) |
| `once_cell` | `1.21.4` | `MIT OR Apache-2.0` | [link](https://github.com/matklad/once_cell) |
| `phf` | `0.11.3` | `MIT` | [link](https://github.com/rust-phf/rust-phf) |
| `phf_codegen` | `0.11.3` | `MIT` | [link](https://github.com/rust-phf/rust-phf) |
| `phf_generator` | `0.11.3` | `MIT` | [link](https://github.com/rust-phf/rust-phf) |
| `phf_shared` | `0.11.3` | `MIT` | [link](https://github.com/rust-phf/rust-phf) |
| `pin-project-lite` | `0.2.19` | `Apache-2.0 OR MIT` | [link](https://github.com/taiki-e/pin-project-lite) |
| `pkg-config` | `0.3.34` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/pkg-config-rs) |
| `ppv-lite86` | `0.2.21` | `MIT OR Apache-2.0` | [link](https://github.com/cryptocorrosion/cryptocorrosion) |
| `proc-macro2` | `1.0.107` | `MIT OR Apache-2.0` | [link](https://github.com/dtolnay/proc-macro2) |
| `quote` | `1.0.47` | `MIT OR Apache-2.0` | [link](https://github.com/dtolnay/quote) |
| `rand` | `0.8.8` | `MIT OR Apache-2.0` | [link](https://github.com/rust-random/rand) |
| `rand_chacha` | `0.3.1` | `MIT OR Apache-2.0` | [link](https://github.com/rust-random/rand) |
| `rand_core` | `0.6.4` | `MIT OR Apache-2.0` | [link](https://github.com/rust-random/rand) |
| `r-efi` | `7.2.0` | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` | [link](https://github.com/r-efi/r-efi) |
| `regalloc2` | `0.11.2` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/regalloc2) |
| `regex` | `1.13.2` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/regex) |
| `regex-automata` | `0.4.19` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/regex) |
| `regex-syntax` | `0.8.12` | `MIT OR Apache-2.0` | [link](https://github.com/rust-lang/regex) |
| `region` | `3.0.2` | `MIT` | [link](https://github.com/darfink/region-rs) |
| `rusqlite` | `0.32.1` | `MIT` | [link](https://github.com/rusqlite/rusqlite) |
| `rustc-hash` | `1.1.0` | `Apache-2.0/MIT` | [link](https://github.com/rust-lang-nursery/rustc-hash) |
| `rustc-hash` | `2.1.5` | `Apache-2.0 OR MIT` | [link](https://github.com/rust-lang/rustc-hash) |
| `rustpython-ast` | `0.4.0` | `MIT` | [link](https://github.com/RustPython/Parser) |
| `rustpython-parser` | `0.4.0` | `MIT` | [link](https://github.com/RustPython/Parser) |
| `rustpython-parser-core` | `0.4.0` | `MIT` | [link](https://github.com/RustPython/Parser) |
| `rustpython-parser-vendored` | `0.4.0` | `MIT` | [link](https://github.com/RustPython/Parser) |
| `rustversion` | `1.0.23` | `MIT OR Apache-2.0` | [link](https://github.com/dtolnay/rustversion) |
| `serde` | `1.0.230` | `MIT OR Apache-2.0` | [link](https://github.com/serde-rs/serde) |
| `serde_core` | `1.0.230` | `MIT OR Apache-2.0` | [link](https://github.com/serde-rs/serde) |
| `serde_derive` | `1.0.230` | `MIT OR Apache-2.0` | [link](https://github.com/serde-rs/serde) |
| `sha2` | `0.10.9` | `MIT OR Apache-2.0` | [link](https://github.com/RustCrypto/hashes) |
| `shlex` | `2.0.1` | `MIT OR Apache-2.0` | [link](https://github.com/comex/rust-shlex) |
| `simd-adler32` | `0.3.10` | `MIT` | [link](https://github.com/mcountryman/simd-adler32) |
| `siphasher` | `1.0.6` | `MIT OR Apache-2.0` | [link](https://github.com/jedisct1/rust-siphash) |
| `sirocco` | `0.4.3` | `MIT OR Apache-2.0` | [link](https://github.com/srijs/sirocco) |
| `smallvec` | `1.16.7` | `MIT OR Apache-2.0` | [link](https://github.com/smallvec/smallvec) |
| `stable_deref_trait` | `1.2.1` | `MIT OR Apache-2.0` | [link](https://github.com/storyyeller/stable_deref_trait) |
| `static_assertions` | `1.1.0` | `MIT OR Apache-2.0` | [link](https://github.com/nvzqz/static-assertions-rs) |
| `subtle` | `2.6.1` | `BSD-3-Clause` | [link](https://github.com/dalek-cryptography/subtle) |
| `syn` | `2.0.119` | `MIT OR Apache-2.0` | [link](https://github.com/dtolnay/syn) |
| `syn` | `3.0.10` | `MIT OR Apache-2.0` | [link](https://github.com/dtolnay/syn) |
| `target-lexicon` | `0.13.6` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/target-lexicon) |
| `tiny-keccak` | `2.0.2` | `CC0-1.0` | - |
| `tokio` | `1.55.1` | `MIT` | [link](https://github.com/tokio-rs/tokio) |
| `typenum` | `1.20.1` | `MIT OR Apache-2.0` | [link](https://github.com/paholg/typenum) |
| `unic-char-property` | `0.9.0` | `MIT/Apache-2.0` | [link](https://github.com/open-i18n/rust-unic/) |
| `unic-char-range` | `0.9.0` | `MIT/Apache-2.0` | [link](https://github.com/open-i18n/rust-unic/) |
| `unic-common` | `0.9.0` | `MIT/Apache-2.0` | [link](https://github.com/open-i18n/rust-unic/) |
| `unic-emoji-char` | `0.9.0` | `MIT/Apache-2.0` | [link](https://github.com/open-i18n/rust-unic/) |
| `unicode_names2` | `1.3.0` | `(MIT OR Apache-2.0) AND Unicode-DFS-2016` | [link](https://github.com/progval/unicode_names2) |
| `unicode_names2_generator` | `1.3.0` | `MIT OR Apache-2.0` | [link](https://github.com/progval/unicode_names2) |
| `unicode-ident` | `1.0.27` | `(MIT OR Apache-2.0) AND Unicode-3.0` | [link](https://github.com/dtolnay/unicode-ident) |
| `unicode-width` | `0.2.3` | `MIT OR Apache-2.0` | [link](https://github.com/unicode-rs/unicode-width) |
| `unic-ucd-ident` | `0.9.0` | `MIT/Apache-2.0` | [link](https://github.com/open-i18n/rust-unic/) |
| `unic-ucd-version` | `0.9.0` | `MIT/Apache-2.0` | [link](https://github.com/open-i18n/rust-unic/) |
| `vcpkg` | `0.2.15` | `MIT/Apache-2.0` | [link](https://github.com/mcgoo/vcpkg-rs) |
| `version_check` | `0.9.5` | `MIT/Apache-2.0` | [link](https://github.com/SergioBenitez/version_check) |
| `wasi` | `0.11.1+wasi-snapshot-preview1` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` | [link](https://github.com/bytecodealliance/wasi) |
| `wasm-bindgen` | `0.2.131` | `MIT OR Apache-2.0` | [link](https://github.com/wasm-bindgen/wasm-bindgen) |
| `wasm-bindgen-macro` | `0.2.131` | `MIT OR Apache-2.0` | [link](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/macro) |
| `wasm-bindgen-macro-support` | `0.2.131` | `MIT OR Apache-2.0` | [link](https://github.com/wasm-bindgen/wasm-bindgen/tree/main/crates/macro-support) |
| `wasm-bindgen-shared` | `0.2.131` | `MIT OR Apache-2.0` | [link](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/shared) |
| `wasmtime-jit-icache-coherence` | `29.0.1` | `Apache-2.0 WITH LLVM-exception` | [link](https://github.com/bytecodealliance/wasmtime) |
| `windows_aarch64_gnullvm` | `0.52.6` | `MIT OR Apache-2.0` | [link](https://github.com/microsoft/windows-rs) |
| `windows_aarch64_msvc` | `0.52.6` | `MIT OR Apache-2.0` | [link](https://github.com/microsoft/windows-rs) |
| `windows_i686_gnu` | `0.52.6` | `MIT OR Apache-2.0` | [link](https://github.com/microsoft/windows-rs) |
| `windows_i686_gnullvm` | `0.52.6` | `MIT OR Apache-2.0` | [link](https://github.com/microsoft/windows-rs) |
| `windows_i686_msvc` | `0.52.6` | `MIT OR Apache-2.0` | [link](https://github.com/microsoft/windows-rs) |
| `windows_x86_64_gnu` | `0.52.6` | `MIT OR Apache-2.0` | [link](https://github.com/microsoft/windows-rs) |
| `windows_x86_64_gnullvm` | `0.52.6` | `MIT OR Apache-2.0` | [link](https://github.com/microsoft/windows-rs) |
| `windows_x86_64_msvc` | `0.52.6` | `MIT OR Apache-2.0` | [link](https://github.com/microsoft/windows-rs) |
| `windows-sys` | `0.52.0` | `MIT OR Apache-2.0` | [link](https://github.com/microsoft/windows-rs) |
| `windows-sys` | `0.59.0` | `MIT OR Apache-2.0` | [link](https://github.com/microsoft/windows-rs) |
| `windows-targets` | `0.52.6` | `MIT OR Apache-2.0` | [link](https://github.com/microsoft/windows-rs) |
| `zerocopy` | `0.8.66` | `BSD-2-Clause OR Apache-2.0 OR MIT` | [link](https://github.com/google/zerocopy) |
| `zerocopy-derive` | `0.8.66` | `BSD-2-Clause OR Apache-2.0 OR MIT` | [link](https://github.com/google/zerocopy) |
| `zlib-rs` | `0.6.10` | `Zlib` | [link](https://github.com/trifectatechfoundation/zlib-rs) |

## Standard License Texts

Full copies of standard open-source licenses referenced above are available at:

- **Apache-2.0:** https://www.apache.org/licenses/LICENSE-2.0
- **Apache-2.0 WITH LLVM-exception:** https://spdx.org/licenses/LLVM-exception.html
- **MIT:** https://opensource.org/license/mit
- **BSD-2-Clause:** https://opensource.org/license/bsd-2-clause
- **BSD-3-Clause:** https://opensource.org/license/bsd-3-clause
- **Zlib:** https://opensource.org/license/zlib
- **Unlicense:** https://unlicense.org/
- **CC0-1.0:** https://creativecommons.org/publicdomain/zero/1.0/
- **Unicode-3.0 / Unicode-DFS-2016:** https://www.unicode.org/license.txt
