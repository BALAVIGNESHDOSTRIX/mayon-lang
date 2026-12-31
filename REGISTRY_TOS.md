# Mayon Package Registry — Terms of Service

**Document Version:** `1.0.0`  
**Effective Date:** `2026-12-31`  
**Operator:** Balavignesh M (Salem, Tamil Nadu, India)  
**Contact:** `balavignesh@infidos.com` | `crystelpheonix@gmail.com`

---

## 1. Scope

These Terms of Service ("Terms") govern your use of the **official hosted Mayon Package Registry** ("Registry") for publishing, storing, indexing, and downloading Mayon packages.

- The **core Mayon compiler, runtime (`mayon_rt`), stdlib, LSP, and REPL** are free and open source under the **Apache License 2.0** (see [LICENSE](LICENSE)). The `mayon-migrate` and `mayon-mvm` add-ons are separately licensed (free for non-commercial and non-production use; see [crates/mayon-migrate/LICENSE](crates/mayon-migrate/LICENSE) and [crates/mayon-mvm/LICENSE](crates/mayon-mvm/LICENSE)).
- The Registry is a **separate hosted service**. You **do not** need a Registry account or paid subscription to use Mayon offline, with local or vendored packages, or with your own internal private storage.

---

## 2. Tiers & Hosting Rates

Mayon follows an **open-core** model: public open source stays free so the community can grow freely, and paid plans fund infrastructure and deliver time-saving services for teams and enterprises.

### Free Tier (Community & Open Source)

| Plan | Rate | Who It Is For | Included Features & Limits |
| --- | --- | --- | --- |
| **Consumer / Reader** | Free | Everyone browsing, searching, and installing public packages | Fair-use index/API rate limits; public packages resolve directly from their Git host (e.g., GitHub/GitLab) |
| **Community Publisher (Public OSS)** | Free | Indie developers & open-source authors indexing **public** Git-hosted packages | Unlimited **metadata-only** public package entries (name, version, Git URL, commit SHA, SHA-256 checksum); no hosted artifact storage |

### Paid Tier (Teams & Enterprise)

| Plan | Monthly Rate | Annual Rate | Who It Is For | Included Features & Limits |
| --- | --- | --- | --- | --- |
| **Pro / Team Publisher** | ₹499 / mo (~$6.00) | ₹4,999 / yr (~$60) | Companies & teams needing hosted private or binary packages | Hosted **private** packages, cached release tarballs, and prebuilt `.mylib` binaries; up to 25 GB total storage; 100 MB max per release archive; scoped API tokens; up to 10 team seats; automated security/vulnerability scanning; signed release artifacts |
| **Enterprise / Custom** | Custom | Custom | Larger orgs needing SLAs & dedicated infrastructure | Custom storage/bandwidth, dedicated mirrors, uptime SLA, SSO, audit logs, priority support, `mayon-verify` compliance/proof reports, and large-codebase Python → Mayon migration consulting |

> **Billing & Tax Notes:**
> - Paid plans are billed in advance in INR or USD equivalent. Applicable taxes (such as GST in India) may apply and will be shown on your invoice.
> - Hosting rates may be updated as infrastructure costs change (see Section 8). Existing annual subscribers keep their paid rate for the remainder of their current billing period.

---

## 3. Package Versions & Immutability

To protect downstream developers and reproducible builds:
1. **Immutable releases:** Once a package version (e.g., `my_pkg@1.2.3`) is published, its artifact bytes and checksum cannot be overwritten or silently replaced. To ship fixes, publish a new version (e.g., `my_pkg@1.2.4`).
2. **Yanking:** Publishers may mark a version as *yanked* to warn new installs away from broken or vulnerable releases. Yanked versions remain retrievable by locked builds unless removed for legal or security reasons.
3. **Hard removal:** The Operator may permanently remove any version that contains malware, leaked credentials, unlawful content, or valid copyright/trademark infringement.

---

## 4. Lapsed Paid Subscriptions & Data Retention

If a paid plan (`Pro / Team` or `Enterprise`) expires or fails to renew:
1. **Grace period (30 days):** You have 30 days to renew before restrictions apply.
2. **Read-only downgrade:** After the grace period, uploading new **private** package versions is paused until renewal. Your **public** open-source packages remain unaffected under the Free Tier limits.
3. **Public package continuity:** Previously indexed **public** package versions remain listed and resolvable from their Git hosts (subject to Section 5) so downstream builds do not break abruptly.
4. **Private packages:** Private packages remain accessible for read-only export for **90 days** after the grace period, after which they may be permanently deleted following written notice to the account email.

---

## 5. Acceptable Use & Security

You agree **NOT** to upload, distribute, or link through the Registry any package or content that:
- Contains malware, spyware, ransomware, trojans, cryptominers, or unauthorized remote-access code;
- Infringes third-party copyrights, patents, trademarks, trade secrets, or license obligations;
- Intentionally engages in typosquatting, dependency confusion, impersonation, spam, or automated abuse;
- Violates applicable laws of India or your local jurisdiction; or
- Circumvents storage quotas, authentication, or fair-use download limits.

The Operator reserves the right to run automated security/integrity scans and immediately suspend, quarantine, or remove offending accounts or packages without refund.

---

## 6. Ownership & Hosting License

- **You keep ownership:** Publishers retain 100% ownership of their packages and code.
- **License to host:** By publishing a package, you grant the Operator a worldwide, non-exclusive, royalty-free license strictly to store, mirror, index, scan, cache, transmit, and serve the package (and its metadata) to Registry users in accordance with its visibility setting (public or private).
- **Package licenses:** Each publisher is responsible for declaring a valid license for their own package (e.g., Apache-2.0, MIT, proprietary, or commercial).

---

## 7. Availability, Warranty & Liability

- **Best-effort service:** Except under a signed Enterprise SLA, the Registry is provided on a best-effort basis without guaranteed uptime or latency. Always keep local backups or lockfile mirrors of critical dependencies.
- **No warranty:** THE REGISTRY AND ALL THIRD-PARTY PACKAGES ARE PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND. The Operator does not endorse or guarantee the safety, accuracy, or fitness of third-party packages.
- **Liability cap:** To the maximum extent permitted by law, the Operator's total aggregate liability arising from these Terms shall not exceed the greater of (a) the Registry subscription fees actually paid by you in the twelve (12) months preceding the claim, or (b) INR 1,000 (USD $15).

---

## 8. Version Management & Changes to Terms or Rates

- Changes to these Terms or hosting rates will be tracked via Semantic Versioning (`MAJOR.MINOR.PATCH`) in the Version History table below.
- Material changes (including rate increases) will be announced at least **30 days** before taking effect via the Registry notice page or account email.
- Continued use of the Registry after the effective date constitutes acceptance of the updated Terms. If you disagree with a rate change, you may cancel before your next renewal date and export your packages under Section 4.

### Version History

| Version | Date | Summary of Changes |
| --- | --- | --- |
| `1.0.0` | `2026-12-31` | Initial open-core Registry Terms of Service: Free Tier (Git-indexed public OSS metadata & downloads) and Paid Tier (hosted private packages, cached tarballs, prebuilt `.mylib` binaries & Enterprise services). |

---

## 9. Termination

- You may cancel your paid subscription at any time; cancellation takes effect at the end of the current billing period (no partial-period refunds except where required by law).
- The Operator may suspend or terminate accounts for serious violations of Section 5, non-payment after the grace period, or legal compulsion.

---

## 10. Governing Law & Jurisdiction

These Terms are governed by and construed in accordance with the laws of India, without regard to conflict-of-law principles. Any dispute shall be subject to the exclusive jurisdiction of the competent courts in **Salem, Tamil Nadu, India**.

---

## 11. Contact

For billing, Pro/Team or Enterprise plans, abuse reports, or takedown/DMCA requests:  
**Balavignesh M** (Salem, Tamil Nadu, India)  
**Email:** `balavignesh@infidos.com` | `crystelpheonix@gmail.com`
