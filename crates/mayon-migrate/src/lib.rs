//! Python-to-Mayon transpiler (`mayon migrate`, Phase 5).

use std::collections::HashSet;

#[derive(Debug, Clone)]
pub struct MigrationResult {
    pub mayon_code: String,
    pub report_md: String,
    pub static_fns: usize,
    pub dyn_fns: usize,
}

/// Transpiles Python source code into Mayon (`.myn`) and generates a migration report.
pub fn migrate_python(py_src: &str) -> MigrationResult {
    let mut out_lines: Vec<String> = Vec::new();
    let mut static_fns = 0usize;
    let mut dyn_fns = 0usize;
    let mut in_main_block = false;
    let mut local_vars: HashSet<String> = HashSet::new();
    let mut hints: Vec<String> = Vec::new();

    for raw_line in py_src.lines() {
        let trimmed_end = raw_line.trim_end();
        let trimmed = trimmed_end.trim_start();
        let indent_len = trimmed_end.len() - trimmed.len();
        let indent = &trimmed_end[..indent_len];

        if trimmed.is_empty() || trimmed.starts_with('#') {
            out_lines.push(trimmed_end.to_string());
            continue;
        }

        if in_main_block && indent_len == 0 {
            out_lines.push("    return 0".to_string());
            in_main_block = false;
            local_vars.clear();
        }

        if trimmed == "if __name__ == \"__main__\":" || trimmed == "if __name__ == '__main__':" {
            out_lines.push("def main() -> int:".to_string());
            in_main_block = true;
            local_vars.clear();
            static_fns += 1;
            continue;
        }

        if trimmed.starts_with("def ") && trimmed.ends_with(':') {
            local_vars.clear();
            let has_types = trimmed.contains("->") || trimmed.contains(':');
            if trimmed.contains("->") {
                static_fns += 1;
            } else if has_types {
                dyn_fns += 1;
                hints.push(format!(
                    "- `{}`: missing return/param type annotations; add types for full static optimization.",
                    trimmed
                ));
                out_lines.push(format!(
                    "{}# @dyn: add explicit type annotations for static speedup",
                    indent
                ));
            }
            // Collect parameter names so assignments to them aren't turned into `let`
            if let (Some(l), Some(r)) = (trimmed.find('('), trimmed.find(')')) {
                for p in trimmed[l + 1..r].split(',') {
                    let pname = p.split(':').next().unwrap_or("").trim();
                    if !pname.is_empty() {
                        local_vars.insert(pname.to_string());
                    }
                }
            }
            out_lines.push(trimmed_end.to_string());
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("class ") {
            if let Some(name) = rest.strip_suffix(':') {
                out_lines.push(format!("{}struct {}:", indent, name.trim()));
                continue;
            }
        }

        if trimmed.starts_with("for ") && trimmed.contains(" in range(") && trimmed.ends_with(':') {
            if let Some(converted) = convert_for_range(indent, trimmed) {
                out_lines.push(converted);
                continue;
            }
        }

        let mut line = trimmed.to_string();
        if let Some(inner) = line
            .strip_prefix("print(")
            .and_then(|s| s.strip_suffix(')'))
        {
            line = format!("print_int({})", inner);
        } else if let Some((lhs, rhs)) = split_simple_assign(&line) {
            if !local_vars.contains(lhs) {
                local_vars.insert(lhs.to_string());
                line = format!("let {} = {}", lhs, rhs);
            }
        }

        out_lines.push(format!("{}{}", indent, line));
    }

    if in_main_block {
        out_lines.push("    return 0".to_string());
    }

    let mayon_code = out_lines.join("\n") + "\n";
    let total = static_fns + dyn_fns;
    let pct = if total == 0 {
        100
    } else {
        (static_fns * 100) / total
    };

    let mut report_md = String::new();
    report_md.push_str("# Mayon Migration Report\n\n");
    report_md.push_str(&format!("- **Static functions:** {}\n", static_fns));
    report_md.push_str(&format!("- **Dynamic/untyped functions (`@dyn`):** {}\n", dyn_fns));
    report_md.push_str(&format!("- **Static conversion rate:** {}%\n", pct));
    if !hints.is_empty() {
        report_md.push_str("\n## Optimization Hints\n");
        for h in &hints {
            report_md.push_str(h);
            report_md.push('\n');
        }
    }

    MigrationResult {
        mayon_code,
        report_md,
        static_fns,
        dyn_fns,
    }
}

fn convert_for_range(indent: &str, trimmed: &str) -> Option<String> {
    let after_for = trimmed.strip_prefix("for ")?;
    let (var, rest) = after_for.split_once(" in range(")?;
    let args = rest.strip_suffix("):")?;
    let parts: Vec<&str> = args.split(',').map(|s| s.trim()).collect();
    match parts.len() {
        1 => Some(format!("{}for {} in 0..{}:", indent, var.trim(), parts[0])),
        2 => Some(format!(
            "{}for {} in {}..{}:",
            indent,
            var.trim(),
            parts[0],
            parts[1]
        )),
        _ => None,
    }
}

fn split_simple_assign(line: &str) -> Option<(&str, &str)> {
    if line.contains("==")
        || line.contains("!=")
        || line.contains("<=")
        || line.contains(">=")
        || line.contains("+=")
        || line.contains("-=")
    {
        return None;
    }
    let (lhs, rhs) = line.split_once('=')?;
    let lhs = lhs.trim();
    if !lhs.is_empty() && lhs.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        Some((lhs, rhs.trim()))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_migrate_fib_py() {
        let py = "\
def fib(n: int) -> int:
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)

if __name__ == \"__main__\":
    res = fib(30)
    print(res)
";
        let res = migrate_python(py);
        assert_eq!(res.static_fns, 2);
        assert_eq!(res.dyn_fns, 0);
        assert!(res.mayon_code.contains("def main() -> int:"));
        assert!(res.mayon_code.contains("let res = fib(30)"));
        assert!(res.mayon_code.contains("print_int(res)"));
        assert!(res.mayon_code.contains("return 0"));
    }
}
