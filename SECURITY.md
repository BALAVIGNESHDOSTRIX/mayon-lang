# Security Policy

## Supported Versions

| Version | Supported |
| :--- | :--- |
| `0.2.x` | Yes |
| `< 0.2.0` | No |

---

## Reporting a Vulnerability

If you discover a security vulnerability in the **Mayon** compiler, **MVM** (`.mync` loader/verifier), or **`mayon-rt`** runtime, **please do not open a public GitHub issue**.

Instead, report it privately via email:

- **Email:** `balavignesh@infidos.com` (CC: `crystelpheonix@gmail.com`)
- **Subject:** `[SECURITY] Mayon <brief summary>`

Please include:
1. A clear description of the issue and its potential impact.
2. A minimal `.myn` snippet, `.mync` bundle, or steps to reproduce.
3. Your OS, CPU architecture, and `mayon --version` / `mvm --version`.

---

## Scope

Security reports are especially welcome for:
- Memory-safety bugs (use-after-free, double-free, out-of-bounds read/write) in `mayon-rt` or Cranelift codegen
- Crafted `.mync` bundles bypassing header, checksum, or bounds checks in `mayon-mvm`
- Unchecked integer overflows or soundness holes in `mayon-borrowck` / `mayon-verify`
- Vulnerabilities in `mayon-rt` networking (`net`, `http_get`/`http_post`), filesystem (`io`, `os`, `tempfile`), or `json` parsing

## Response Timeline

- **Acknowledgment:** Within **48 hours**
- **Triage & Fix Plan:** Within **7 days** for confirmed issues
- **Disclosure:** Coordinated after a patch release is available
