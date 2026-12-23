use std::env;
use std::fs;
use std::path::Path;
use std::process;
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

fn compile_frontend(
    path: &str,
    mode: BorrowMode,
) -> (
    mayon_typeck::TypedProgram,
    Vec<mayon_borrowck::BorrowWarning>,
    mayon_verify::VerifyReport,
) {
    let src = read_file(path);
    let tokens = mayon_lexer::tokenize(&src).unwrap_or_else(|e| {
        eprintln!("error in '{}': {}", path, e);
        process::exit(1);
    });
    let ast = mayon_parser::parse(&tokens).unwrap_or_else(|e| {
        eprintln!("error in '{}': {}", path, e);
        process::exit(1);
    });
    let hir = mayon_hir::lower(&ast);
    let externals = load_imports(path, &hir.imports);
    let mut typed = mayon_typeck::check_with_imports(&hir, &externals).unwrap_or_else(|e| {
        eprintln!("error in '{}': {}", path, e);
        process::exit(1);
    });
    let warnings = mayon_borrowck::check_borrows(&typed, mode).unwrap_or_else(|e| {
        eprintln!("error in '{}': {}", path, e);
        process::exit(1);
    });
    let mut cache = ProofCache::new();
    let vreport = mayon_verify::verify_and_optimize(&mut typed, &mut cache).unwrap_or_else(|e| {
        eprintln!("error in '{}': {}", path, e);
        process::exit(1);
    });
    (typed, warnings, vreport)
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
                            let (typed, warnings, vreport) =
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
            let (typed, warnings, _) = compile_frontend(path, BorrowMode::Ergonomic);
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
        "build-lib" => {
            let path = args.get(2).unwrap_or_else(|| {
                eprintln!("error: missing <file.myn> argument");
                process::exit(1);
            });
            let out_dir = args.get(3).unwrap_or_else(|| {
                eprintln!("error: missing <out_dir> argument");
                process::exit(1);
            });
            let (typed, warnings, _) = compile_frontend(path, BorrowMode::Strict);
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
            let formatted: Vec<&str> = src.lines().map(|l| l.trim_end()).collect();
            let mut out = formatted.join("\n");
            if !out.ends_with('\n') {
                out.push('\n');
            }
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
