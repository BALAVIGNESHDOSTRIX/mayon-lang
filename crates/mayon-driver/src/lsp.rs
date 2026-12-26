//! Built-in Language Server Protocol (LSP) server for Mayon (`mayon lsp`).
//!
//! Communicates over stdio using JSON-RPC 2.0 (`Content-Length` framing) with zero external
//! dependencies, providing real-time diagnostics, hover info, and document symbols.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};

use mayon_borrowck::BorrowMode;
use mayon_parser::Item;
use mayon_verify::ProofCache;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspDiagnostic {
    pub line: usize, // 0-based
    pub col: usize,  // 0-based
    pub severity: u8, // 1 = Error, 2 = Warning
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspSymbol {
    pub name: String,
    pub kind: u8, // 12 = Function, 23 = Struct, 10 = Enum, 14 = Constant
    pub line: usize,
    pub col: usize,
}

/// Runs the full Mayon frontend on `src` and returns 0-based diagnostics.
pub fn analyze_document(src: &str) -> Vec<LspDiagnostic> {
    let tokens = match mayon_lexer::tokenize(src) {
        Ok(t) => t,
        Err(e) => {
            return vec![LspDiagnostic {
                line: e.span.line.saturating_sub(1),
                col: e.span.col.saturating_sub(1),
                severity: 1,
                message: e.message,
            }];
        }
    };
    let ast = match mayon_parser::parse(&tokens) {
        Ok(a) => a,
        Err(e) => {
            return vec![LspDiagnostic {
                line: e.span.line.saturating_sub(1),
                col: e.span.col.saturating_sub(1),
                severity: 1,
                message: e.message,
            }];
        }
    };
    let hir = mayon_hir::lower(&ast);
    let mut typed = match mayon_typeck::check(&hir) {
        Ok(t) => t,
        Err(e) => {
            return vec![LspDiagnostic {
                line: e.span.line.saturating_sub(1),
                col: e.span.col.saturating_sub(1),
                severity: 1,
                message: e.message,
            }];
        }
    };
    let mut diags = Vec::new();
    match mayon_borrowck::check_borrows(&typed, BorrowMode::Ergonomic) {
        Ok(warnings) => {
            for w in warnings {
                diags.push(LspDiagnostic {
                    line: w.span.line.saturating_sub(1),
                    col: w.span.col.saturating_sub(1),
                    severity: 2,
                    message: w.message,
                });
            }
        }
        Err(e) => {
            diags.push(LspDiagnostic {
                line: e.span.line.saturating_sub(1),
                col: e.span.col.saturating_sub(1),
                severity: 1,
                message: e.message,
            });
            return diags;
        }
    }
    let mut cache = ProofCache::new();
    if let Err(e) = mayon_verify::verify_and_optimize(&mut typed, &mut cache) {
        diags.push(LspDiagnostic {
            line: e.span.line.saturating_sub(1),
            col: e.span.col.saturating_sub(1),
            severity: 1,
            message: e.message,
        });
    }
    diags
}

/// Extracts top-level document symbols (functions, structs, enums, constants).
pub fn document_symbols(src: &str) -> Vec<LspSymbol> {
    let Ok(tokens) = mayon_lexer::tokenize(src) else {
        return Vec::new();
    };
    let Ok(ast) = mayon_parser::parse(&tokens) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in &ast.items {
        match item {
            Item::Function(f) => out.push(LspSymbol {
                name: f.name.clone(),
                kind: 12,
                line: f.span.line.saturating_sub(1),
                col: f.span.col.saturating_sub(1),
            }),
            Item::Struct(s) => out.push(LspSymbol {
                name: s.name.clone(),
                kind: 23,
                line: s.span.line.saturating_sub(1),
                col: s.span.col.saturating_sub(1),
            }),
            Item::Enum(e) => out.push(LspSymbol {
                name: e.name.clone(),
                kind: 10,
                line: e.span.line.saturating_sub(1),
                col: e.span.col.saturating_sub(1),
            }),
            Item::Const(c) => out.push(LspSymbol {
                name: c.name.clone(),
                kind: 14,
                line: c.span.line.saturating_sub(1),
                col: c.span.col.saturating_sub(1),
            }),
            _ => {}
        }
    }
    out
}

/// Returns hover markdown for the identifier at `(line, character)` (0-based), if any.
pub fn hover_at(src: &str, line: usize, character: usize) -> Option<String> {
    let line_str = src.lines().nth(line)?;
    let bytes = line_str.as_bytes();
    if character >= bytes.len() {
        return None;
    }
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    if !is_ident(bytes[character]) {
        return None;
    }
    let mut start = character;
    while start > 0 && is_ident(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = character;
    while end < bytes.len() && is_ident(bytes[end]) {
        end += 1;
    }
    let word = &line_str[start..end];

    let tokens = mayon_lexer::tokenize(src).ok()?;
    let ast = mayon_parser::parse(&tokens).ok()?;
    for item in &ast.items {
        match item {
            Item::Function(f) if f.name == word => {
                let params: Vec<String> = f
                    .params
                    .iter()
                    .map(|p| format!("{}: {}", p.name, p.ty.name))
                    .collect();
                let ret = f
                    .ret_type
                    .as_ref()
                    .map(|t| format!(" -> {}", t.name))
                    .unwrap_or_default();
                return Some(format!("```mayon\ndef {}({}){}\n```", f.name, params.join(", "), ret));
            }
            Item::Struct(s) if s.name == word => {
                let fields: Vec<String> = s
                    .fields
                    .iter()
                    .map(|(n, t)| format!("    {}: {}", n, t.name))
                    .collect();
                return Some(format!("```mayon\nstruct {}:\n{}\n```", s.name, fields.join("\n")));
            }
            Item::Enum(e) if e.name == word => {
                let vars: Vec<String> = e.variants.iter().map(|v| format!("    {}", v.name)).collect();
                return Some(format!("```mayon\nenum {}:\n{}\n```", e.name, vars.join("\n")));
            }
            Item::Const(c) if c.name == word => {
                let ty = c
                    .ty
                    .as_ref()
                    .map(|t| format!(": {}", t.name))
                    .unwrap_or_default();
                return Some(format!("```mayon\nconst {}{}\n```", c.name, ty));
            }
            _ => {}
        }
    }
    None
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn extract_json_str(body: &str, key: &str) -> Option<String> {
    let pat = format!("\"{}\":", key);
    let idx = body.find(&pat)?;
    let rest = body[idx + pat.len()..].trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = rest[1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

fn extract_json_int(body: &str, key: &str) -> Option<usize> {
    let pat = format!("\"{}\":", key);
    let idx = body.find(&pat)?;
    let rest = body[idx + pat.len()..].trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn extract_json_id(body: &str) -> Option<String> {
    let idx = body.find("\"id\":")?;
    let rest = body[idx + 5..].trim_start();
    if rest.starts_with('"') {
        extract_json_str(body, "id").map(|s| json_escape(&s))
    } else {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            None
        } else {
            Some(digits)
        }
    }
}

fn send_lsp_message(out: &mut impl Write, json: &str) -> io::Result<()> {
    write!(out, "Content-Length: {}\r\n\r\n{}", json.len(), json)?;
    out.flush()
}

fn publish_diagnostics(out: &mut impl Write, uri: &str, src: &str) -> io::Result<()> {
    let diags = analyze_document(src);
    let items: Vec<String> = diags
        .into_iter()
        .map(|d| {
            format!(
                "{{\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}},\"severity\":{},\"source\":\"mayonc\",\"message\":{}}}",
                d.line,
                d.col,
                d.line,
                d.col + 1,
                d.severity,
                json_escape(&d.message)
            )
        })
        .collect();
    let msg = format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":{},\"diagnostics\":[{}]}}}}",
        json_escape(uri),
        items.join(",")
    );
    send_lsp_message(out, &msg)
}

/// Runs the stdio JSON-RPC 2.0 Mayon Language Server until `exit` or EOF.
pub fn run_lsp() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    let mut docs: HashMap<String, String> = HashMap::new();

    loop {
        let mut content_len: Option<usize> = None;
        let mut header = String::new();
        loop {
            header.clear();
            match reader.read_line(&mut header) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let trimmed = header.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some(val) = trimmed.strip_prefix("Content-Length:") {
                content_len = val.trim().parse::<usize>().ok();
            }
        }

        let Some(len) = content_len else {
            continue;
        };
        let mut buf = vec![0u8; len];
        if reader.read_exact(&mut buf).is_err() {
            return;
        }
        let body = String::from_utf8_lossy(&buf);
        let method = extract_json_str(&body, "method").unwrap_or_default();
        let req_id = extract_json_id(&body);

        match method.as_str() {
            "initialize" => {
                if let Some(id) = req_id {
                    let resp = format!(
                        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{\"capabilities\":{{\"textDocumentSync\":1,\"hoverProvider\":true,\"documentSymbolProvider\":true}},\"serverInfo\":{{\"name\":\"mayon-lsp\",\"version\":{}}}}}}}",
                        id,
                        json_escape(env!("CARGO_PKG_VERSION"))
                    );
                    let _ = send_lsp_message(&mut writer, &resp);
                }
            }
            "shutdown" => {
                if let Some(id) = req_id {
                    let resp = format!("{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":null}}", id);
                    let _ = send_lsp_message(&mut writer, &resp);
                }
            }
            "exit" => return,
            "textDocument/didOpen" | "textDocument/didChange" => {
                if let (Some(uri), Some(text)) =
                    (extract_json_str(&body, "uri"), extract_json_str(&body, "text"))
                {
                    docs.insert(uri.clone(), text.clone());
                    let _ = publish_diagnostics(&mut writer, &uri, &text);
                }
            }
            "textDocument/didSave" => {
                if let Some(uri) = extract_json_str(&body, "uri") {
                    if let Some(text) = docs.get(&uri) {
                        let _ = publish_diagnostics(&mut writer, &uri, text);
                    }
                }
            }
            "textDocument/documentSymbol" => {
                if let Some(id) = req_id {
                    let uri = extract_json_str(&body, "uri").unwrap_or_default();
                    let syms = docs
                        .get(&uri)
                        .map(|s| document_symbols(s))
                        .unwrap_or_default();
                    let items: Vec<String> = syms
                        .into_iter()
                        .map(|s| {
                            format!(
                                "{{\"name\":{},\"kind\":{},\"location\":{{\"uri\":{},\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}}}}}",
                                json_escape(&s.name),
                                s.kind,
                                json_escape(&uri),
                                s.line,
                                s.col,
                                s.line,
                                s.col + 1
                            )
                        })
                        .collect();
                    let resp = format!(
                        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":[{}]}}",
                        id,
                        items.join(",")
                    );
                    let _ = send_lsp_message(&mut writer, &resp);
                }
            }
            "textDocument/hover" => {
                if let Some(id) = req_id {
                    let uri = extract_json_str(&body, "uri").unwrap_or_default();
                    let line = extract_json_int(&body, "line").unwrap_or(0);
                    let ch = extract_json_int(&body, "character").unwrap_or(0);
                    let hover = docs
                        .get(&uri)
                        .and_then(|s| hover_at(s, line, ch))
                        .map(|md| {
                            format!(
                                "{{\"contents\":{{\"kind\":\"markdown\",\"value\":{}}}}}",
                                json_escape(&md)
                            )
                        })
                        .unwrap_or_else(|| "null".to_string());
                    let resp = format!("{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}", id, hover);
                    let _ = send_lsp_message(&mut writer, &resp);
                }
            }
            _ => {
                if let Some(id) = req_id {
                    let resp = format!("{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":null}}", id);
                    let _ = send_lsp_message(&mut writer, &resp);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lsp_diagnostics_and_symbols() {
        let valid = "\
const MAX: int = 10

enum Color:
    Red
    Blue

struct Point:
    x: int
    y: int

def add(a: int, b: int) -> int:
    return a + b

def main() -> int:
    return add(1, 2)
";
        assert!(analyze_document(valid).is_empty());
        let syms = document_symbols(valid);
        let names: Vec<&str> = syms.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["MAX", "Color", "Point", "add", "main"]);

        let hover = hover_at(valid, 14, 12).unwrap();
        assert!(hover.contains("def add(a: int, b: int) -> int"));

        let broken = "def main() -> int:\n    return \"oops\"\n";
        let diags = analyze_document(broken);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, 1);
        assert!(diags[0].message.contains("mismatch"));
    }
}
