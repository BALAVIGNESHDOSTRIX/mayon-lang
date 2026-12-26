use std::io::{self, BufRead, Write};

use mayon_borrowck::BorrowMode;
use mayon_typeck::{Ty, TypedProgram, TypedStmt};
use mayon_verify::ProofCache;

pub fn run_repl() {
    println!("Mayon {} (Cranelift JIT)", env!("CARGO_PKG_VERSION"));
    println!("Type \"help\", \"reset\", or \"exit\" (or Ctrl+Z / Ctrl+D) to quit.");

    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();

    let mut top_decls: Vec<String> = Vec::new();
    let mut body_stmts: Vec<String> = Vec::new();

    loop {
        let mut buf = String::new();
        let mut prompt = ">>> ";

        loop {
            print!("{}", prompt);
            let _ = stdout.flush();

            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) => {
                    // EOF
                    if buf.is_empty() {
                        println!();
                        return;
                    }
                    break;
                }
                Ok(_) => {}
                Err(e) => {
                    eprintln!("error reading stdin: {}", e);
                    return;
                }
            }

            let trimmed_end = line.trim_end_matches(&['\r', '\n'][..]);

            if buf.is_empty() {
                let trimmed = trimmed_end.trim();
                if trimmed.is_empty() {
                    break;
                }
                buf.push_str(trimmed_end);
                if needs_continuation(&buf) {
                    prompt = "... ";
                    continue;
                }
                break;
            } else {
                if trimmed_end.trim().is_empty() && !has_unclosed_delimiters(&buf) {
                    break;
                }
                buf.push('\n');
                buf.push_str(trimmed_end);
                if needs_continuation(&buf) || trimmed_end.trim().is_empty() {
                    if trimmed_end.trim().is_empty() && !has_unclosed_delimiters(&buf) {
                        break;
                    }
                    prompt = "... ";
                    continue;
                }
            }
        }

        let input = buf.trim();
        if input.is_empty() {
            continue;
        }

        match input {
            "exit" | "exit()" | "quit" | "quit()" => break,
            "help" | "help()" => {
                print_repl_help();
                continue;
            }
            "reset" | "clear" => {
                top_decls.clear();
                body_stmts.clear();
                println!("Session reset.");
                continue;
            }
            _ => {}
        }

        if let Err(err) = eval_snippet(&mut top_decls, &mut body_stmts, input) {
            eprintln!("{}", err);
        }
    }
}

fn print_repl_help() {
    println!("Mayon Interactive Shell:");
    println!("  <expr>              Evaluate an expression and print its value");
    println!("  let x = <expr>      Bind a variable for the current session");
    println!("  def / struct / ...  Define functions or structs (end block with blank line)");
    println!("  reset / clear       Clear all session variables and definitions");
    println!("  exit / quit         Exit the shell");
}

fn strip_line_comment(line: &str) -> &str {
    let mut in_str = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_str {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
        } else if ch == '"' {
            in_str = true;
        } else if ch == '#' {
            return &line[..idx];
        }
    }
    line
}

fn has_unclosed_delimiters(src: &str) -> bool {
    let mut depth: i32 = 0;
    let mut in_str = false;
    let mut escaped = false;
    for line in src.lines() {
        for ch in line.chars() {
            if escaped {
                escaped = false;
                continue;
            }
            if in_str {
                if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_str = false;
                }
                continue;
            }
            match ch {
                '"' => in_str = true,
                '#' => break,
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                _ => {}
            }
        }
    }
    depth > 0
}

fn needs_continuation(src: &str) -> bool {
    if has_unclosed_delimiters(src) {
        return true;
    }
    if let Some(last_line) = src.lines().last() {
        let code = strip_line_comment(last_line).trim_end();
        if code.ends_with(':') {
            return true;
        }
    }
    false
}

fn is_top_level_decl(input: &str) -> bool {
    let trimmed = input.trim_start();
    trimmed.starts_with("def ")
        || trimmed.starts_with("export def ")
        || trimmed.starts_with("struct ")
        || trimmed.starts_with("enum ")
        || trimmed.starts_with("const ")
        || trimmed.starts_with("import ")
}

fn is_stmt_keyword(input: &str) -> bool {
    let trimmed = input.trim_start();
    trimmed.starts_with("let ")
        || trimmed.starts_with("if ")
        || trimmed.starts_with("for ")
        || trimmed.starts_with("while ")
        || trimmed.starts_with("match ")
        || trimmed.starts_with("return ")
        || trimmed == "return"
}

fn indent_block(block: &str) -> String {
    let mut out = String::new();
    for line in block.lines() {
        if line.trim().is_empty() {
            out.push('\n');
        } else {
            out.push_str("    ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn assemble_program(top_decls: &[String], body_stmts: &[String], extra_body: &str) -> String {
    let mut prog = String::new();
    for decl in top_decls {
        prog.push_str(decl);
        prog.push_str("\n\n");
    }
    prog.push_str("def main() -> int:\n");
    for stmt in body_stmts {
        prog.push_str(&indent_block(stmt));
    }
    if !extra_body.trim().is_empty() {
        prog.push_str(&indent_block(extra_body));
    }
    prog.push_str("    return 0\n");
    prog
}

fn compile_source(src: &str) -> Result<TypedProgram, String> {
    let tokens = mayon_lexer::tokenize(src).map_err(|e| e.to_string())?;
    let ast = mayon_parser::parse(&tokens).map_err(|e| e.to_string())?;
    let hir = mayon_hir::lower(&ast);
    let mut typed =
        mayon_typeck::check_with_imports(&hir, &[]).map_err(|e| e.to_string())?;
    mayon_borrowck::check_borrows(&typed, BorrowMode::Ergonomic)
        .map_err(|e| e.to_string())?;
    let mut cache = ProofCache::new();
    mayon_verify::verify_and_optimize(&mut typed, &mut cache).map_err(|e| e.to_string())?;
    Ok(typed)
}

fn find_repl_val_type(typed: &TypedProgram) -> Option<Ty> {
    let main_fn = typed.functions.iter().find(|f| f.name == "main")?;
    for stmt in main_fn.body.iter().rev() {
        if let TypedStmt::Let { name, ty, .. } = stmt {
            if name == "__repl_val" {
                return Some(ty.clone());
            }
        }
    }
    None
}

fn run_repl_snippet(src: &str, typed: &TypedProgram) -> Result<(), String> {
    #[cfg(not(test))]
    {
        if let Ok(exe) = std::env::current_exe() {
            let tmp_path = std::env::temp_dir().join(format!(
                "mayon_repl_{}.myn",
                std::process::id()
            ));
            if std::fs::write(&tmp_path, src).is_ok() {
                let output = std::process::Command::new(&exe)
                    .arg("run")
                    .arg(&tmp_path)
                    .output();
                let _ = std::fs::remove_file(&tmp_path);
                if let Ok(out) = output {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    if !stdout.is_empty() {
                        print!("{}", stdout);
                    }
                    if out.status.success() {
                        return Ok(());
                    }
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    return Err(if stderr.is_empty() {
                        format!("runtime trap (exit {})", out.status)
                    } else {
                        stderr
                    });
                }
            }
        }
    }
    let _ = src;
    mayon_codegen_cranelift::jit_run_with_opt(typed, false)?;
    Ok(())
}

pub fn eval_snippet(
    top_decls: &mut Vec<String>,
    body_stmts: &mut Vec<String>,
    input: &str,
) -> Result<(), String> {
    if is_top_level_decl(input) {
        let mut candidate_decls = top_decls.clone();
        candidate_decls.push(input.to_string());
        let src = assemble_program(&candidate_decls, body_stmts, "");
        compile_source(&src)?;
        top_decls.push(input.to_string());
        return Ok(());
    }

    // Try single-line expression evaluation first
    if !input.contains('\n') && !is_stmt_keyword(input) {
        let probe_body = format!("let __repl_val = {}", input);
        let probe_src = assemble_program(top_decls, body_stmts, &probe_body);
        if let Ok(probe_typed) = compile_source(&probe_src) {
            let ty = find_repl_val_type(&probe_typed).unwrap_or(Ty::Void);
            match ty {
                Ty::I64 => {
                    let run_body = format!("let __repl_val = {}\nprint_int(__repl_val)", input);
                    let run_src = assemble_program(top_decls, body_stmts, &run_body);
                    let typed = compile_source(&run_src)?;
                    run_repl_snippet(&run_src, &typed)?;
                }
                Ty::F64 => {
                    let run_body = format!("let __repl_val = {}\nprint_float(__repl_val)", input);
                    let run_src = assemble_program(top_decls, body_stmts, &run_body);
                    let typed = compile_source(&run_src)?;
                    run_repl_snippet(&run_src, &typed)?;
                }
                Ty::Bool => {
                    let run_body = format!("let __repl_val = {}\nprint_bool(__repl_val)", input);
                    let run_src = assemble_program(top_decls, body_stmts, &run_body);
                    let typed = compile_source(&run_src)?;
                    run_repl_snippet(&run_src, &typed)?;
                }
                Ty::Str => {
                    let run_body = format!("let __repl_val = {}\nprint_str(__repl_val)", input);
                    let run_src = assemble_program(top_decls, body_stmts, &run_body);
                    let typed = compile_source(&run_src)?;
                    run_repl_snippet(&run_src, &typed)?;
                }
                Ty::Void => {
                    let run_src = assemble_program(top_decls, body_stmts, input);
                    let typed = compile_source(&run_src)?;
                    run_repl_snippet(&run_src, &typed)?;
                }
                other => {
                    run_repl_snippet(&probe_src, &probe_typed)?;
                    println!("<{}>", other);
                }
            }
            return Ok(());
        }
    }

    // Statement fallback (let, assignment, control flow, print calls, etc.)
    let src = assemble_program(top_decls, body_stmts, input);
    let typed = compile_source(&src)?;
    run_repl_snippet(&src, &typed)?;
    body_stmts.push(input.to_string());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_repl_arithmetic_expr() {
        let mut decls = Vec::new();
        let mut stmts = Vec::new();
        eval_snippet(&mut decls, &mut stmts, "4 + 4").unwrap();
        assert!(stmts.is_empty(), "pure expressions should not be persisted");
    }

    #[test]
    fn test_repl_variable_persistence() {
        let mut decls = Vec::new();
        let mut stmts = Vec::new();
        eval_snippet(&mut decls, &mut stmts, "let x = 10").unwrap();
        assert_eq!(stmts.len(), 1);
        eval_snippet(&mut decls, &mut stmts, "x + 5").unwrap();
        assert_eq!(stmts.len(), 1);
    }

    #[test]
    fn test_repl_function_def_and_call() {
        let mut decls = Vec::new();
        let mut stmts = Vec::new();
        eval_snippet(
            &mut decls,
            &mut stmts,
            "def double(n: int) -> int:\n    return n * 2",
        )
        .unwrap();
        assert_eq!(decls.len(), 1);
        eval_snippet(&mut decls, &mut stmts, "double(21)").unwrap();
    }

    #[test]
    fn test_repl_error_recovery() {
        let mut decls = Vec::new();
        let mut stmts = Vec::new();
        eval_snippet(&mut decls, &mut stmts, "let a = 7").unwrap();
        let err = eval_snippet(&mut decls, &mut stmts, "unknown_var + 1");
        assert!(err.is_err());
        // Session remains usable after an error
        eval_snippet(&mut decls, &mut stmts, "a + 3").unwrap();
    }
}
