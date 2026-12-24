use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::thread;

use mayon_borrowck::BorrowMode;
use mayon_typeck::ExternalFn;
use mayon_verify::ProofCache;

fn print_usage() {
    eprintln!("Mayon Compiler & Toolchain CLI (v0.1.0)");
    eprintln!("Usage:");
    eprintln!("  mayon lex <file.myn>                   Tokenize a Mayon source file");
    eprintln!("  mayon parse <file.myn>                 Parse a Mayon source file and print AST");
    eprintln!("  mayon check <file1.myn> [file2.myn...] Type-check, borrow-check, and verify in parallel");
    eprintln!("  mayon run [--release] <file.myn>       Compile with Cranelift JIT and run main()");
    eprintln!("  mayon build <file.myn> [out_file]      Compile and link standalone native executable");
    eprintln!("  mayon build-lib <file.myn> <out_dir>   Emit opaque .myni interface and .mylib archive");
    eprintln!("  mayon migrate <in.py> <out.myn>        Transpile Python to Mayon + migration-report.md");
    eprintln!("  mayon fmt <file.myn>                   Format a Mayon source file in place");
    eprintln!("  mayon lint <file.myn>                  Run checks and report borrow/style warnings");
    eprintln!("  mayon --help                           Show this help message");
}

fn read_file(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("error: failed to read '{}': {}", path, e);
        process::exit(1);
    })
}

fn load_imports(source_path: &str, imports: &[String]) -> Vec<ExternalFn> {
    let mut externals = Vec::new();
    let base_dir = Path::new(source_path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    for mod_name in imports {
        let candidates = [
            base_dir.join(format!("{}.myni", mod_name)),
            Path::new("target/pkg").join(format!("{}.myni", mod_name)),
            Path::new(".").join(format!("{}.myni", mod_name)),
        ];
        let myni_path = candidates.iter().find(|p| p.exists()).unwrap_or_else(|| {
            eprintln!(
                "error in '{}': could not find '{}.myni' interface",
                source_path, mod_name
            );
            process::exit(1);
        });
        let myni_src = fs::read_to_string(myni_path).unwrap_or_else(|e| {
            eprintln!("error reading '{}': {}", myni_path.display(), e);
            process::exit(1);
        });
        let loaded = mayon_typeck::load_myni(&myni_src).unwrap_or_else(|e| {
            eprintln!("error in '{}': {}", myni_path.display(), e);
            process::exit(1);
        });
        externals.extend(loaded);
    }
    externals
}

fn find_mylibs(source_path: &str, imports: &[String]) -> Vec<PathBuf> {
    let mut libs = Vec::new();
    let base_dir = Path::new(source_path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    for mod_name in imports {
        let candidates = [
            base_dir.join(format!("{}.mylib", mod_name)),
            Path::new("target/pkg").join(format!("{}.mylib", mod_name)),
            Path::new(".").join(format!("{}.mylib", mod_name)),
        ];
        let lib_path = candidates.iter().find(|p| p.exists()).unwrap_or_else(|| {
            eprintln!(
                "error in '{}': could not find '{}.mylib' archive",
                source_path, mod_name
            );
            process::exit(1);
        });
        libs.push(lib_path.clone());
    }
    libs
}

fn find_mayon_rt_rlib() -> Result<(PathBuf, PathBuf), String> {
    if let Ok(explicit) = env::var("MAYON_RT_LIB") {
        let p = PathBuf::from(&explicit);
        if p.is_file() {
            let dir = p
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            return Ok((dir, p));
        }
    }

    let mut search_dirs = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            for candidate in [
                exe_dir.join("libmayon_rt.rlib"),
                exe_dir.join("lib").join("libmayon_rt.rlib"),
            ] {
                if candidate.is_file() {
                    let dir = candidate
                        .parent()
                        .unwrap_or(exe_dir)
                        .to_path_buf();
                    return Ok((dir, candidate));
                }
            }
            search_dirs.push(exe_dir.to_path_buf());
            search_dirs.push(exe_dir.join("lib"));
            search_dirs.push(exe_dir.join("deps"));
            search_dirs.push(exe_dir.join("build").join("mayon-rt"));
            if let Some(parent) = exe_dir.parent() {
                search_dirs.push(parent.join("deps"));
                search_dirs.push(parent.join("build").join("mayon-rt"));
            }
        }
    }
    search_dirs.push(PathBuf::from("target/debug/deps"));
    search_dirs.push(PathBuf::from("target/debug/build/mayon-rt"));
    search_dirs.push(PathBuf::from("target/release/deps"));
    search_dirs.push(PathBuf::from("target/release/build/mayon-rt"));

    let mut candidate_dirs = Vec::new();
    for dir in search_dirs {
        if !dir.is_dir() {
            continue;
        }
        if dir.ends_with("mayon-rt") {
            if let Ok(entries) = fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let out_dir = entry.path().join("out");
                    if out_dir.is_dir() {
                        candidate_dirs.push(out_dir);
                    }
                }
            }
        } else {
            candidate_dirs.push(dir);
        }
    }

    let mut matches: Vec<(std::time::SystemTime, PathBuf, PathBuf)> = Vec::new();
    for dir in candidate_dirs {
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(fname) = path.file_name().and_then(|s| s.to_str()) {
                    if fname.starts_with("libmayon_rt") && fname.ends_with(".rlib") {
                        let mtime = entry
                            .metadata()
                            .and_then(|m| m.modified())
                            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                        matches.push((mtime, dir.clone(), path));
                    }
                }
            }
        }
    }
    if !matches.is_empty() {
        matches.sort_by_key(|(t, _, _)| *t);
        let (_, dir, best) = matches.pop().unwrap();
        return Ok((dir, best));
    }
    Err("could not locate libmayon_rt.rlib next to executable, in MAYON_RT_LIB, or in target/".to_string())
}

fn report_error(path: &str, src: &str, msg: &str, span: mayon_lexer::Span) -> ! {
    eprintln!("error in '{}': {}", path, msg);
    if span.line > 0 {
        if let Some(line_str) = src.lines().nth(span.line - 1) {
            let line_num = span.line.to_string();
            let pad = " ".repeat(line_num.len());
            let caret_pad = " ".repeat(span.col.saturating_sub(1));
            eprintln!(" {} |", pad);
            eprintln!(" {} | {}", line_num, line_str);
            eprintln!(" {} | {}^", pad, caret_pad);
        }
    }
    process::exit(1);
}

fn compile_frontend(
    path: &str,
    mode: BorrowMode,
) -> (
    mayon_typeck::TypedProgram,
    Vec<mayon_borrowck::BorrowWarning>,
    mayon_verify::VerifyReport,
    Vec<String>,
) {
    let src = read_file(path);
    let tokens = mayon_lexer::tokenize(&src)
        .unwrap_or_else(|e| report_error(path, &src, &e.to_string(), e.span));
    let ast = mayon_parser::parse(&tokens)
        .unwrap_or_else(|e| report_error(path, &src, &e.to_string(), e.span));
    let hir = mayon_hir::lower(&ast);
    let externals = load_imports(path, &hir.imports);
    let mut typed = mayon_typeck::check_with_imports(&hir, &externals)
        .unwrap_or_else(|e| report_error(path, &src, &e.to_string(), e.span));
    let warnings = mayon_borrowck::check_borrows(&typed, mode)
        .unwrap_or_else(|e| report_error(path, &src, &e.to_string(), e.span));
    let mut cache = ProofCache::new();
    let vreport = mayon_verify::verify_and_optimize(&mut typed, &mut cache)
        .unwrap_or_else(|e| report_error(path, &src, &e.to_string(), e.span));
    (typed, warnings, vreport, hir.imports)
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        print_usage();
        process::exit(1);
    }

    match args[1].as_str() {
        "--help" | "-h" | "help" => {
            print_usage();
        }
        "lex" => {
            let path = args.get(2).unwrap_or_else(|| {
                eprintln!("error: missing <file.myn> argument");
                process::exit(1);
            });
            let src = read_file(path);
            let tokens = mayon_lexer::tokenize(&src).unwrap_or_else(|e| {
                eprintln!("error in '{}': {}", path, e);
                process::exit(1);
            });
            for tok in &tokens {
                println!("{}:{}: {:?}", tok.span.line, tok.span.col, tok.kind);
            }
        }
        "parse" => {
            let path = args.get(2).unwrap_or_else(|| {
                eprintln!("error: missing <file.myn> argument");
                process::exit(1);
            });
            let src = read_file(path);
            let tokens = mayon_lexer::tokenize(&src).unwrap_or_else(|e| {
                eprintln!("error in '{}': {}", path, e);
                process::exit(1);
            });
            let ast = mayon_parser::parse(&tokens).unwrap_or_else(|e| {
                eprintln!("error in '{}': {}", path, e);
                process::exit(1);
            });
            println!("{:#?}", ast);
        }
        "check" | "lint" => {
            let files: Vec<&str> = args[2..].iter().map(|s| s.as_str()).collect();
            if files.is_empty() {
                eprintln!("error: missing <file.myn> argument");
                process::exit(1);
            }
            thread::scope(|s| {
                let handles: Vec<_> = files
                    .iter()
                    .map(|&path| {
                        s.spawn(move || {
                            let (typed, warnings, vreport, _) =
                                compile_frontend(path, BorrowMode::Ergonomic);
                            for w in &warnings {
                                eprintln!("{}: {}", path, w);
                            }
                            println!(
                                "check ok ({}): {} fn(s), {} contract(s) proved, {} bounds check(s) eliminated ({} warning(s))",
                                path,
                                typed.functions.len(),
                                vreport.proved,
                                vreport.bounds_eliminated,
                                warnings.len()
                            );
                        })
                    })
                    .collect();
                for h in handles {
                    h.join().unwrap();
                }
            });
        }
        "run" => {
            let mut release = false;
            let mut path_arg = None;
            for a in &args[2..] {
                if a == "--release" {
                    release = true;
                } else {
                    path_arg = Some(a.as_str());
                }
            }
            let path = path_arg.unwrap_or_else(|| {
                eprintln!("error: missing <file.myn> argument");
                process::exit(1);
            });
            let (typed, warnings, _, _) = compile_frontend(path, BorrowMode::Ergonomic);
            for w in &warnings {
                eprintln!("{}", w);
            }
            let ret = mayon_codegen_cranelift::jit_run_with_opt(&typed, release).unwrap_or_else(
                |e| {
                    eprintln!("codegen/runtime error in '{}': {}", path, e);
                    process::exit(1);
                },
            );
            println!("main() returned: {}", ret);
        }
        "build" => {
            let path = args.get(2).unwrap_or_else(|| {
                eprintln!("error: missing <file.myn> argument");
                process::exit(1);
            });
            let (typed, warnings, _, imports) = compile_frontend(path, BorrowMode::Ergonomic);
            for w in &warnings {
                eprintln!("{}", w);
            }
            let stem = Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("out");
            let out_file = args.get(3).cloned().unwrap_or_else(|| {
                if cfg!(windows) {
                    format!("target/{}.exe", stem)
                } else {
                    format!("target/{}", stem)
                }
            });
            let obj_ext = if cfg!(windows) { "obj" } else { "o" };
            let obj_path = PathBuf::from(format!("{}.{}", out_file, obj_ext));
            let entry_path = PathBuf::from(format!("{}.entry.rs", out_file));

            mayon_codegen_cranelift::emit_executable_object(&typed, &obj_path).unwrap_or_else(
                |e| {
                    eprintln!("error building '{}': {}", out_file, e);
                    process::exit(1);
                },
            );

            let entry_src = r#"extern crate mayon_rt;
extern "C" {
    fn __mayon_main() -> i64;
}
fn main() {
    let _keep = [
        mayon_rt::print_int as *const () as usize,
        mayon_rt::print_float as *const () as usize,
        mayon_rt::print_bool as *const () as usize,
        mayon_rt::print_str as *const () as usize,
        mayon_rt::__mayon_list_new as *const () as usize,
        mayon_rt::__mayon_list_push as *const () as usize,
        mayon_rt::__mayon_list_len as *const () as usize,
        mayon_rt::__mayon_list_get as *const () as usize,
        mayon_rt::__mayon_list_get_unchecked as *const () as usize,
        mayon_rt::__mayon_list_set as *const () as usize,
        mayon_rt::__mayon_list_retain as *const () as usize,
        mayon_rt::__mayon_list_free as *const () as usize,
        mayon_rt::__mayon_struct_new as *const () as usize,
        mayon_rt::__mayon_struct_set as *const () as usize,
        mayon_rt::__mayon_struct_get as *const () as usize,
        mayon_rt::__mayon_struct_retain as *const () as usize,
        mayon_rt::__mayon_struct_free as *const () as usize,
        mayon_rt::dict_new as *const () as usize,
        mayon_rt::__mayon_dict_set as *const () as usize,
        mayon_rt::__mayon_dict_get as *const () as usize,
        mayon_rt::__mayon_dict_has as *const () as usize,
        mayon_rt::__mayon_dict_len as *const () as usize,
        mayon_rt::__mayon_dict_retain as *const () as usize,
        mayon_rt::__mayon_dict_free as *const () as usize,
        mayon_rt::__mayon_panic_div_zero as *const () as usize,
        mayon_rt::__mayon_panic_contract as *const () as usize,
        mayon_rt::__mayon_str_len as *const () as usize,
        mayon_rt::__mayon_str_eq as *const () as usize,
        mayon_rt::__mayon_str_concat as *const () as usize,
        mayon_rt::__mayon_str_free as *const () as usize,
        mayon_rt::__mayon_rt_cleanup as *const () as usize,
        mayon_rt::__mayon_list_set_elem_drop as *const () as usize,
        mayon_rt::__mayon_struct_set_field_drop as *const () as usize,
        mayon_rt::__mayon_dict_set_val_drop as *const () as usize,
        mayon_rt::last_error as *const () as usize,
        mayon_rt::clear_error as *const () as usize,
        mayon_rt::fs_write as *const () as usize,
        mayon_rt::fs_read as *const () as usize,
        mayon_rt::fs_exists as *const () as usize,
        mayon_rt::fs_remove as *const () as usize,
        mayon_rt::env_get as *const () as usize,
        mayon_rt::time_now_ms as *const () as usize,
    ];
    std::hint::black_box(_keep);
    let ret = unsafe { __mayon_main() };
    mayon_rt::__mayon_rt_cleanup();
    println!("main() returned: {}", ret);
}
"#;
            fs::write(&entry_path, entry_src).unwrap_or_else(|e| {
                eprintln!("error writing '{}': {}", entry_path.display(), e);
                process::exit(1);
            });

            let (deps_dir, rlib_path) = find_mayon_rt_rlib().unwrap_or_else(|e| {
                eprintln!("error locating runtime: {}", e);
                process::exit(1);
            });
            let mylibs = find_mylibs(path, &imports);

            let mut cmd = Command::new("rustc");
            cmd.arg(&entry_path)
                .arg("--crate-name")
                .arg("mayon_app")
                .arg("-o")
                .arg(&out_file)
                .arg("-L")
                .arg(format!("dependency={}", deps_dir.display()))
                .arg("--extern")
                .arg(format!("mayon_rt={}", rlib_path.display()))
                .arg("-C")
                .arg(format!("link-arg={}", obj_path.display()));
            for lib in &mylibs {
                cmd.arg("-C").arg(format!("link-arg={}", lib.display()));
            }

            let status = cmd.status().unwrap_or_else(|e| {
                eprintln!("error invoking rustc linker: {}", e);
                process::exit(1);
            });
            let _ = fs::remove_file(&obj_path);
            let _ = fs::remove_file(&entry_path);

            if !status.success() {
                eprintln!("error: linking failed with status {}", status);
                process::exit(1);
            }
            println!("built native executable: {}", out_file);
        }
        "build-lib" => {
            let path = args.get(2).unwrap_or_else(|| {
                eprintln!("error: missing <file.myn> argument");
                process::exit(1);
            });
            let out_dir = args.get(3).unwrap_or_else(|| {
                eprintln!("error: missing <out_dir> argument");
                process::exit(1);
            });
            let (typed, warnings, _, _) = compile_frontend(path, BorrowMode::Strict);
            for w in &warnings {
                eprintln!("{}", w);
            }
            let stem = Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("lib");
            let out_path = Path::new(out_dir);
            fs::create_dir_all(out_path).unwrap_or_else(|e| {
                eprintln!("error creating '{}': {}", out_dir, e);
                process::exit(1);
            });
            let myni_path = out_path.join(format!("{}.myni", stem));
            let mylib_path = out_path.join(format!("{}.mylib", stem));

            let myni = mayon_codegen_cranelift::emit_myni(&typed);
            fs::write(&myni_path, myni).unwrap_or_else(|e| {
                eprintln!("error writing '{}': {}", myni_path.display(), e);
                process::exit(1);
            });
            mayon_codegen_cranelift::emit_mylib(&typed, &mylib_path).unwrap_or_else(|e| {
                eprintln!("error emitting '{}': {}", mylib_path.display(), e);
                process::exit(1);
            });
            println!(
                "built opaque package: {} and {}",
                myni_path.display(),
                mylib_path.display()
            );
        }
        "migrate" => {
            let in_py = args.get(2).unwrap_or_else(|| {
                eprintln!("error: missing <in.py> argument");
                process::exit(1);
            });
            let out_myn = args.get(3).unwrap_or_else(|| {
                eprintln!("error: missing <out.myn> argument");
                process::exit(1);
            });
            let py_src = read_file(in_py);
            let res = mayon_migrate::migrate_python(&py_src);
            if let Some(parent) = Path::new(out_myn).parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            fs::write(out_myn, &res.mayon_code).unwrap_or_else(|e| {
                eprintln!("error writing '{}': {}", out_myn, e);
                process::exit(1);
            });
            let report_path = Path::new(out_myn)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .join("migration-report.md");
            fs::write(&report_path, &res.report_md).unwrap_or_else(|e| {
                eprintln!("error writing '{}': {}", report_path.display(), e);
                process::exit(1);
            });
            println!(
                "migrated '{}' -> '{}' (static: {}, dyn: {}, report: {})",
                in_py,
                out_myn,
                res.static_fns,
                res.dyn_fns,
                report_path.display()
            );
        }
        "fmt" => {
            let path = args.get(2).unwrap_or_else(|| {
                eprintln!("error: missing <file.myn> argument");
                process::exit(1);
            });
            let src = read_file(path);
            let tokens = mayon_lexer::tokenize(&src)
                .unwrap_or_else(|e| report_error(path, &src, &e.to_string(), e.span));
            let ast = mayon_parser::parse(&tokens)
                .unwrap_or_else(|e| report_error(path, &src, &e.to_string(), e.span));
            let out = mayon_parser::format_program(&ast);
            fs::write(path, out).unwrap_or_else(|e| {
                eprintln!("error writing '{}': {}", path, e);
                process::exit(1);
            });
            println!("formatted '{}'", path);
        }
        other => {
            eprintln!("error: unknown command '{}'", other);
            print_usage();
            process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_mayon_rt_rlib_env_override() {
        let temp_dir = env::temp_dir().join("mayon_driver_test_rt");
        let _ = fs::create_dir_all(&temp_dir);
        let fake_rlib = temp_dir.join("libmayon_rt.rlib");
        fs::write(&fake_rlib, b"fake").unwrap();

        env::set_var("MAYON_RT_LIB", &fake_rlib);
        let (dir, path) = find_mayon_rt_rlib().unwrap();
        env::remove_var("MAYON_RT_LIB");

        assert_eq!(dir, temp_dir);
        assert_eq!(path, fake_rlib);
        let _ = fs::remove_file(&fake_rlib);
        let _ = fs::remove_dir(&temp_dir);
    }

    #[test]
    fn test_compile_frontend_example() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let example_path = manifest_dir
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples")
            .join("01_types.myn");
        let (typed, warnings, _vreport, imports) =
            compile_frontend(example_path.to_str().unwrap(), BorrowMode::Ergonomic);
        assert!(imports.is_empty());
        assert!(warnings.is_empty());
        assert!(!typed.functions.is_empty());
    }
}
