use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::thread;

use mayon_borrowck::BorrowMode;
use mayon_typeck::ExternalFn;
use mayon_verify::ProofCache;

mod lsp;
mod repl;

fn print_usage() {
    eprintln!(
        "Mayon Compiler & Toolchain CLI (v{}) — by BALAVIGNESH M",
        env!("CARGO_PKG_VERSION")
    );
    eprintln!("Usage:");
    eprintln!("  mayon                                  Start the interactive Mayon shell (REPL)");
    eprintln!("  mayon repl                             Start the interactive Mayon shell (REPL)");
    eprintln!("  mayon <file.myn|file.mync>             Run a Mayon source file or portable .mync bundle");
    eprintln!("  mayon lex <file.myn>                   Tokenize a Mayon source file");
    eprintln!("  mayon parse <file.myn>                 Parse a Mayon source file and print AST");
    eprintln!("  mayon check <file1.myn> [file2.myn...] Type-check, borrow-check, and verify in parallel");
    eprintln!("  mayon run [--release] <file.myn|.mync> Compile with Cranelift JIT or run .mync bundle");
    eprintln!("  mayon build [--portable] <file.myn> [out_file]  Build native executable or portable .mync bundle");
    eprintln!("  mayon inspect <file.mync>              Inspect a portable .mync bundle");
    eprintln!("  mayon build-lib <file.myn> <out_dir>   Emit opaque .myni interface and .mylib archive");
    eprintln!("  mayon migrate <in.py> <out.myn>        Transpile Python to Mayon + migration-report.md");
    eprintln!("  mayon fmt <file.myn>                   Format a Mayon source file in place");
    eprintln!("  mayon lint <file.myn>                  Run checks and report borrow/style warnings");
    eprintln!("  mayon debug <file.myn>                 Run with interactive source-level debugger (mdb)");
    eprintln!("  mayon lsp                              Start the stdio Language Server (LSP)");
    eprintln!("  mayon new <project>                    Create a new Mayon project (mayon.toml + main.myn)");
    eprintln!("  mayon --version                        Show Mayon version");
    eprintln!("  mayon --help                           Show this help message");
}

fn read_file(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("error: failed to read '{}': {}", path, e);
        process::exit(1);
    })
}

fn is_stdlib_module(name: &str) -> bool {
    matches!(
        name,
        "os" | "io"
            | "net"
            | "time"
            | "tempfile"
            | "json"
            | "pdb"
            | "math"
            | "re"
            | "datetime"
            | "logging"
            | "pathlib"
            | "sys"
            | "hashlib"
            | "secrets"
            | "base64"
            | "urllib"
            | "csv"
            | "zlib"
            | "http"
            | "uuid"
            | "subprocess"
            | "unittest"
            | "sqlite3"
    )
}

fn load_imports(source_path: &str, imports: &[String]) -> Vec<ExternalFn> {
    let mut externals = Vec::new();
    let base_dir = Path::new(source_path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    for mod_name in imports {
        if is_stdlib_module(mod_name) {
            continue;
        }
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
        if is_stdlib_module(mod_name) {
            continue;
        }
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

fn find_mayon_rt_staticlib() -> Option<PathBuf> {
    let lib_name = if cfg!(windows) {
        "mayon_rt.lib"
    } else {
        "libmayon_rt.a"
    };
    let mut candidates = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            candidates.push(exe_dir.join(lib_name));
            candidates.push(exe_dir.join("lib").join(lib_name));
        }
    }
    candidates.push(PathBuf::from("target/release").join(lib_name));
    candidates.push(PathBuf::from("target/debug").join(lib_name));
    candidates.into_iter().find(|p| p.is_file())
}

fn try_direct_system_link(
    obj_path: &Path,
    staticlib: &Path,
    mylibs: &[PathBuf],
    out_file: &str,
) -> Option<bool> {
    let linkers: &[&str] = if cfg!(windows) {
        &["clang", "gcc"]
    } else {
        &["cc", "clang", "gcc"]
    };
    for linker in linkers {
        let mut cmd = Command::new(linker);
        cmd.arg(obj_path);
        for lib in mylibs {
            cmd.arg(lib);
        }
        cmd.arg(staticlib);
        if cfg!(windows) {
            cmd.args([
                "-lws2_32",
                "-luserenv",
                "-lbcrypt",
                "-lntdll",
                "-ladvapi32",
                "-lsynchronization",
            ]);
            if cfg!(target_env = "msvc") && *linker == "clang" {
                cmd.args([
                    "-lmsvcrt",
                    "-lucrt",
                    "-lvcruntime",
                    "-Xlinker",
                    "/NODEFAULTLIB:libcmt",
                    "-Xlinker",
                    "/NODEFAULTLIB:libucrt",
                    "-Xlinker",
                    "/NODEFAULTLIB:libvcruntime",
                ]);
            }
        } else {
            cmd.args(["-lpthread", "-ldl", "-lm"]);
        }
        cmd.arg("-o").arg(out_file);
        match cmd.status() {
            Ok(status) => return Some(status.success()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Some(false),
        }
    }
    None
}

fn collect_cargo_dep_dirs(deps_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![deps_dir.to_path_buf()];
    let build_root = if deps_dir.join("build").is_dir() {
        Some(deps_dir.join("build"))
    } else {
        deps_dir
            .parent()
            .map(|p| p.join("build"))
            .filter(|p| p.is_dir())
    };
    if let Some(root) = build_root {
        if let Ok(crates) = fs::read_dir(root) {
            for crate_entry in crates.flatten() {
                if let Ok(hashes) = fs::read_dir(crate_entry.path()) {
                    for hash_entry in hashes.flatten() {
                        let out_dir = hash_entry.path().join("out");
                        if !out_dir.is_dir() {
                            continue;
                        }
                        let has_lib = fs::read_dir(&out_dir)
                            .ok()
                            .into_iter()
                            .flatten()
                            .flatten()
                            .any(|f| {
                                let p = f.path();
                                matches!(
                                    p.extension().and_then(|e| e.to_str()),
                                    Some("rlib" | "rmeta" | "lib" | "a" | "dll" | "so" | "dylib")
                                )
                            });
                        if has_lib {
                            dirs.push(out_dir);
                        }
                    }
                }
            }
        }
    }
    dirs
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

fn compile_frontend_result(
    path: &str,
    mode: BorrowMode,
) -> Result<
    (
        mayon_typeck::TypedProgram,
        Vec<mayon_borrowck::BorrowWarning>,
        mayon_verify::VerifyReport,
        Vec<String>,
    ),
    String,
> {
    let src = fs::read_to_string(path)
        .map_err(|e| format!("error: failed to read '{}': {}", path, e))?;
    let tokens = mayon_lexer::tokenize(&src)
        .map_err(|e| format!("error in '{}': {}", path, e))?;
    let ast = mayon_parser::parse(&tokens)
        .map_err(|e| format!("error in '{}': {}", path, e))?;
    let hir = mayon_hir::lower(&ast);
    let externals = load_imports(path, &hir.imports);
    let mut typed = mayon_typeck::check_with_imports(&hir, &externals)
        .map_err(|e| format!("error in '{}': {}", path, e))?;
    let warnings = mayon_borrowck::check_borrows(&typed, mode)
        .map_err(|e| format!("error in '{}': {}", path, e))?;
    let mut cache = ProofCache::new();
    let vreport = mayon_verify::verify_and_optimize(&mut typed, &mut cache)
        .map_err(|e| format!("error in '{}': {}", path, e))?;
    Ok((typed, warnings, vreport, hir.imports))
}

fn resolve_local_module(base_dir: &Path, mod_name: &str) -> Option<PathBuf> {
    let direct = base_dir.join(format!("{}.myn", mod_name));
    if direct.is_file() {
        return Some(direct);
    }
    let in_src = base_dir.join("src").join(format!("{}.myn", mod_name));
    if in_src.is_file() {
        return Some(in_src);
    }
    None
}

fn merge_local_modules(entry_path: &str, root: &mut mayon_hir::HirProgram) {
    use std::collections::{HashSet, VecDeque};

    let mut visited: HashSet<PathBuf> = HashSet::new();
    let entry_buf = PathBuf::from(entry_path);
    visited.insert(fs::canonicalize(&entry_buf).unwrap_or_else(|_| entry_buf.clone()));

    let entry_dir = entry_buf
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let mut queue: VecDeque<(PathBuf, String)> = root
        .imports
        .drain(..)
        .map(|m| (entry_dir.clone(), m))
        .collect();
    let mut final_imports: Vec<String> = Vec::new();
    let mut seen_final: HashSet<String> = HashSet::new();

    while let Some((base_dir, mod_name)) = queue.pop_front() {
        if is_stdlib_module(&mod_name) {
            if seen_final.insert(mod_name.clone()) {
                final_imports.push(mod_name);
            }
            continue;
        }
        if let Some(mod_path) = resolve_local_module(&base_dir, &mod_name) {
            let canon = fs::canonicalize(&mod_path).unwrap_or_else(|_| mod_path.clone());
            if !visited.insert(canon) {
                continue;
            }
            let mod_src = read_file(mod_path.to_str().unwrap_or(""));
            let mod_str_path = mod_path.to_string_lossy().to_string();
            let tokens = mayon_lexer::tokenize(&mod_src)
                .unwrap_or_else(|e| report_error(&mod_str_path, &mod_src, &e.to_string(), e.span));
            let ast = mayon_parser::parse(&tokens)
                .unwrap_or_else(|e| report_error(&mod_str_path, &mod_src, &e.to_string(), e.span));
            let mod_hir = mayon_hir::lower(&ast);

            root.consts.extend(mod_hir.consts);
            root.structs.extend(mod_hir.structs);
            root.enums.extend(mod_hir.enums);
            root.extern_fns.extend(mod_hir.extern_fns);
            for f in mod_hir.functions {
                if f.name != "main" {
                    root.functions.push(f);
                }
            }

            let mod_dir = mod_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            for sub_imp in mod_hir.imports {
                queue.push_back((mod_dir.clone(), sub_imp));
            }
        } else if seen_final.insert(mod_name.clone()) {
            final_imports.push(mod_name);
        }
    }

    root.imports = final_imports;
}

fn resolve_project_entry(input: &str) -> (String, Option<String>) {
    let p = Path::new(input);
    let (project_dir, toml_path) = if p.is_dir() && p.join("mayon.toml").is_file() {
        (p.to_path_buf(), p.join("mayon.toml"))
    } else if p.file_name().and_then(|s| s.to_str()) == Some("mayon.toml") && p.is_file() {
        let dir = p
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        (dir, p.to_path_buf())
    } else {
        return (input.to_string(), None);
    };

    let toml_text = fs::read_to_string(&toml_path).unwrap_or_default();
    let mut pkg_name: Option<String> = None;
    let mut explicit_entry: Option<String> = None;
    for line in toml_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim().trim_matches('"').trim_matches('\'');
            if key == "name" && !val.is_empty() {
                pkg_name = Some(val.to_string());
            } else if key == "entry" && !val.is_empty() {
                explicit_entry = Some(val.to_string());
            }
        }
    }

    let entry_path = if let Some(rel) = explicit_entry {
        project_dir.join(rel)
    } else if project_dir.join("main.myn").is_file() {
        project_dir.join("main.myn")
    } else {
        project_dir.join("src").join("main.myn")
    };

    if !entry_path.is_file() {
        eprintln!(
            "error: could not find entry file '{}' for project '{}'",
            entry_path.display(),
            toml_path.display()
        );
        process::exit(1);
    }

    (entry_path.to_string_lossy().to_string(), pkg_name)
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
    let mut hir = mayon_hir::lower(&ast);
    merge_local_modules(path, &mut hir);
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

#[cfg(feature = "mvm")]
fn run_mync_file(path: &str, release_override: Option<bool>, verbose: bool) {
    let ret = mayon_mvm::run_file(Path::new(path), release_override).unwrap_or_else(|e| {
        eprintln!("mvm error in '{}': {}", path, e);
        process::exit(1);
    });
    if verbose {
        println!("main() returned: {}", ret);
    }
}

#[cfg(not(feature = "mvm"))]
fn run_mync_file(_path: &str, _release_override: Option<bool>, _verbose: bool) {
    eprintln!(
        "error: running .mync bundles requires the 'mvm' feature (rebuild with --features mvm). See crates/mayon-mvm/LICENSE."
    );
    process::exit(1);
}

#[cfg(feature = "mvm")]
fn inspect_mync_file(path: &str) {
    let bundle = mayon_mvm::read_bundle_file(Path::new(path)).unwrap_or_else(|e| {
        eprintln!("mvm error in '{}': {}", path, e);
        process::exit(1);
    });
    let release_flag = (bundle.header.flags & mayon_mvm::FLAG_RELEASE_OPT) != 0;
    let compressed_flag = (bundle.header.flags & mayon_mvm::FLAG_COMPRESSED) != 0;
    let strip_spans_flag = (bundle.header.flags & mayon_mvm::FLAG_STRIP_SPANS) != 0;
    let string_table_flag = (bundle.header.flags & mayon_mvm::FLAG_STRING_TABLE) != 0;
    let exports: Vec<&str> = bundle
        .program
        .functions
        .iter()
        .filter(|f| f.exported)
        .map(|f| f.name.as_str())
        .collect();

    println!("App Name:         {}", bundle.header.app_name);
    println!("Format Version:   {}", bundle.header.version);
    println!("Compiler Version: {}", bundle.header.compiler_version);
    if let Some(sha) = &bundle.header.sha256 {
        println!("SHA-256:          {}", mayon_mvm::sha256_hex(sha));
    } else {
        println!("Checksum:         0x{:016x}", bundle.header.checksum);
    }
    println!("Default JIT Opt:  {}", if release_flag { "release" } else { "fast" });
    println!("Compression:      {}", if compressed_flag { "zlib" } else { "none" });
    println!("String Table:     {}", if string_table_flag { "interned" } else { "inline" });
    println!("Spans:            {}", if strip_spans_flag { "stripped" } else { "full" });
    println!("Structs:          {}", bundle.program.structs.len());
    println!("Enums:            {}", bundle.program.enums.len());
    println!("Functions:        {}", bundle.program.functions.len());
    if exports.is_empty() {
        println!("Exports:          (none)");
    } else {
        println!("Exports:          {}", exports.join(", "));
    }
}

#[cfg(not(feature = "mvm"))]
fn inspect_mync_file(_path: &str) {
    eprintln!(
        "error: inspecting .mync bundles requires the 'mvm' feature (rebuild with --features mvm). See crates/mayon-mvm/LICENSE."
    );
    process::exit(1);
}

fn run_file(path: &str, release: bool, verbose: bool) {
    if path.ends_with(".mync") {
        run_mync_file(path, if release { Some(true) } else { None }, verbose);
        return;
    }
    let (resolved_path, _) = resolve_project_entry(path);
    let (typed, warnings, _, _) = compile_frontend(&resolved_path, BorrowMode::Ergonomic);
    for w in &warnings {
        eprintln!("{}", w);
    }
    let ret = mayon_codegen_cranelift::jit_run_with_opt(&typed, release).unwrap_or_else(|e| {
        eprintln!("codegen/runtime error in '{}': {}", resolved_path, e);
        process::exit(1);
    });
    if verbose {
        println!("main() returned: {}", ret);
    }
}

fn main() {
    let raw_args: Vec<String> = env::args().collect();
    let verbose = raw_args.iter().any(|a| a == "--verbose" || a == "-v");
    let args: Vec<String> = raw_args
        .into_iter()
        .filter(|a| a != "--verbose" && a != "-v")
        .collect();
    if args.len() < 2 {
        repl::run_repl();
        return;
    }

    match args[1].as_str() {
        "--help" | "-h" | "help" => {
            print_usage();
        }
        "--version" | "-V" | "version" => {
            println!("Mayon {}", env!("CARGO_PKG_VERSION"));
        }
        "new" => {
            let name = args.get(2).unwrap_or_else(|| {
                eprintln!("error: missing <project> name (e.g. `mayon new my_app`)");
                process::exit(1);
            });
            let dir = Path::new(name);
            if dir.exists() {
                eprintln!("error: directory '{}' already exists", name);
                process::exit(1);
            }
            fs::create_dir_all(dir).unwrap_or_else(|e| {
                eprintln!("error creating '{}': {}", name, e);
                process::exit(1);
            });
            let manifest = format!(
                "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nmayon = \"{}\"\n",
                name,
                env!("CARGO_PKG_VERSION")
            );
            fs::write(dir.join("mayon.toml"), manifest).unwrap_or_else(|e| {
                eprintln!("error writing mayon.toml: {}", e);
                process::exit(1);
            });
            let main_myn = format!(
                "def main() -> int:\n    print_str(\"Hello from {}!\")\n    return 0\n",
                name
            );
            fs::write(dir.join("main.myn"), main_myn).unwrap_or_else(|e| {
                eprintln!("error writing main.myn: {}", e);
                process::exit(1);
            });
            println!("Created Mayon project '{}':", name);
            println!("  cd {}", name);
            println!("  mayon main.myn");
            println!("  mayon build main.myn");
        }
        "repl" | "shell" => {
            repl::run_repl();
        }
        "lsp" => {
            lsp::run_lsp();
        }
        "debug" => {
            let path = args.get(2).unwrap_or_else(|| {
                eprintln!("error: missing <file.myn> argument");
                process::exit(1);
            });
            let src = read_file(path);
            let (typed, warnings, _, _) = compile_frontend(path, BorrowMode::Ergonomic);
            for w in &warnings {
                eprintln!("{}", w);
            }
            let ret = mayon_codegen_cranelift::jit_run_debug(&typed, path, &src)
                .unwrap_or_else(|e| {
                    eprintln!("debugger error in '{}': {}", path, e);
                    process::exit(1);
                });
            if verbose {
                println!("main() returned: {}", ret);
            }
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
            let mut failed = false;
            let results: Vec<Result<(String, Vec<String>), String>> = thread::scope(|s| {
                let handles: Vec<_> = files
                    .iter()
                    .map(|&path| {
                        s.spawn(move || {
                            let (typed, warnings, vreport, _) =
                                compile_frontend_result(path, BorrowMode::Ergonomic)?;
                            let warn_msgs: Vec<String> = warnings
                                .iter()
                                .map(|w| format!("{}: {}", path, w))
                                .collect();
                            let ok_msg = format!(
                                "check ok ({}): {} fn(s), {} contract(s) proved, {} bounds check(s) eliminated ({} warning(s))",
                                path,
                                typed.functions.len(),
                                vreport.proved,
                                vreport.bounds_eliminated,
                                warnings.len()
                            );
                            Ok((ok_msg, warn_msgs))
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            for res in results {
                match res {
                    Ok((ok_msg, warn_msgs)) => {
                        for wm in warn_msgs {
                            eprintln!("{}", wm);
                        }
                        println!("{}", ok_msg);
                    }
                    Err(err_msg) => {
                        eprintln!("{}", err_msg);
                        failed = true;
                    }
                }
            }
            if failed {
                process::exit(1);
            }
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
                eprintln!("error: missing <file.myn|file.mync> argument");
                process::exit(1);
            });
            run_file(path, release, verbose);
        }
        "inspect" => {
            let path = args.get(2).unwrap_or_else(|| {
                eprintln!("error: missing <file.mync> argument");
                process::exit(1);
            });
            inspect_mync_file(path);
        }
        "build" => {
            let mut portable = false;
            let mut strip_spans = false;
            let mut no_compress = false;
            let mut positional: Vec<&str> = Vec::new();
            for a in &args[2..] {
                match a.as_str() {
                    "--portable" | "--mvm" => portable = true,
                    "--strip-spans" => strip_spans = true,
                    "--no-compress" => no_compress = true,
                    s if s.starts_with('-') => {
                        eprintln!("error: unknown build option '{}'", s);
                        process::exit(1);
                    }
                    s => positional.push(s),
                }
            }
            let raw_path = *positional.first().unwrap_or_else(|| {
                eprintln!("error: missing <file.myn> argument");
                process::exit(1);
            });
            let (resolved_path, pkg_name) = resolve_project_entry(raw_path);
            let path = resolved_path.as_str();
            let (typed, warnings, _, imports) = compile_frontend(path, BorrowMode::Ergonomic);
            for w in &warnings {
                eprintln!("{}", w);
            }
            let stem = pkg_name.unwrap_or_else(|| {
                Path::new(path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("out")
                    .to_string()
            });
            let stem = stem.as_str();

            #[cfg(not(feature = "mvm"))]
            let _ = (strip_spans, no_compress);

            if portable {
                #[cfg(feature = "mvm")]
                {
                    let out_file = positional
                        .get(1)
                        .map(|s| (*s).to_string())
                        .unwrap_or_else(|| format!("target/{}.mync", stem));
                    let opts = mayon_mvm::EncodeOptions {
                        release_opt: true,
                        compress: !no_compress,
                        strip_spans,
                        intern_strings: true,
                    };
                    let size = mayon_mvm::write_bundle_file_with_options(
                        Path::new(&out_file),
                        &typed,
                        stem,
                        env!("CARGO_PKG_VERSION"),
                        opts,
                    )
                    .unwrap_or_else(|e| {
                        eprintln!("error building '{}': {}", out_file, e);
                        process::exit(1);
                    });
                    println!("built portable MVM bundle: {} ({} bytes)", out_file, size);
                    return;
                }
                #[cfg(not(feature = "mvm"))]
                {
                    eprintln!(
                        "error: 'mayon build --portable' requires the 'mvm' feature (rebuild with --features mvm). See crates/mayon-mvm/LICENSE."
                    );
                    process::exit(1);
                }
            }

            let out_file = positional
                .get(1)
                .map(|s| (*s).to_string())
                .unwrap_or_else(|| {
                    if cfg!(windows) {
                        format!("target/{}.exe", stem)
                    } else {
                        format!("target/{}", stem)
                    }
                });
            let obj_ext = if cfg!(windows) { "obj" } else { "o" };
            let obj_path = PathBuf::from(format!("{}.{}", out_file, obj_ext));
            let entry_path = PathBuf::from(format!("{}.entry.rs", out_file));
            let mylibs = find_mylibs(path, &imports);

            if let Some(staticlib) = find_mayon_rt_staticlib() {
                mayon_codegen_cranelift::emit_executable_object_with_entry(
                    &typed,
                    &obj_path,
                    true,
                )
                .unwrap_or_else(|e| {
                    eprintln!("error building '{}': {}", out_file, e);
                    process::exit(1);
                });
                if let Some(ok) = try_direct_system_link(&obj_path, &staticlib, &mylibs, &out_file) {
                    let _ = fs::remove_file(&obj_path);
                    if !ok {
                        eprintln!("error: system linking failed");
                        process::exit(1);
                    }
                    println!("built native executable (direct link): {}", out_file);
                    return;
                }
            }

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
        mayon_rt::__mayon_panic_div_zero_at as *const () as usize,
        mayon_rt::__mayon_panic_contract as *const () as usize,
        mayon_rt::__mayon_panic_contract_at as *const () as usize,
        mayon_rt::__mayon_str_len as *const () as usize,
        mayon_rt::__mayon_str_eq as *const () as usize,
        mayon_rt::__mayon_str_concat as *const () as usize,
        mayon_rt::__mayon_str_retain as *const () as usize,
        mayon_rt::__mayon_str_free as *const () as usize,
        mayon_rt::__mayon_rt_cleanup as *const () as usize,
        mayon_rt::__mayon_print_exit as *const () as usize,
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
        mayon_rt::time_sleep_ms as *const () as usize,
        mayon_rt::fs_append as *const () as usize,
        mayon_rt::fs_mkdir as *const () as usize,
        mayon_rt::fs_rmdir as *const () as usize,
        mayon_rt::fs_is_file as *const () as usize,
        mayon_rt::fs_is_dir as *const () as usize,
        mayon_rt::fs_copy as *const () as usize,
        mayon_rt::fs_rename as *const () as usize,
        mayon_rt::fs_size as *const () as usize,
        mayon_rt::fs_list_dir as *const () as usize,
        mayon_rt::env_set as *const () as usize,
        mayon_rt::env_remove as *const () as usize,
        mayon_rt::env_has as *const () as usize,
        mayon_rt::os_cwd as *const () as usize,
        mayon_rt::os_chdir as *const () as usize,
        mayon_rt::os_name as *const () as usize,
        mayon_rt::os_arch as *const () as usize,
        mayon_rt::os_pid as *const () as usize,
        mayon_rt::os_exit as *const () as usize,
        mayon_rt::proc_run as *const () as usize,
        mayon_rt::proc_output as *const () as usize,
        mayon_rt::path_join as *const () as usize,
        mayon_rt::path_basename as *const () as usize,
        mayon_rt::path_dirname as *const () as usize,
        mayon_rt::path_ext as *const () as usize,
        mayon_rt::cpu_count as *const () as usize,
        mayon_rt::thread_id as *const () as usize,
        mayon_rt::thread_sleep_ms as *const () as usize,
        mayon_rt::thread_spawn as *const () as usize,
        mayon_rt::thread_join as *const () as usize,
        mayon_rt::thread_is_finished as *const () as usize,
        mayon_rt::mutex_new as *const () as usize,
        mayon_rt::mutex_lock as *const () as usize,
        mayon_rt::mutex_unlock as *const () as usize,
        mayon_rt::mutex_free as *const () as usize,
        mayon_rt::atomic_new as *const () as usize,
        mayon_rt::atomic_load as *const () as usize,
        mayon_rt::atomic_store as *const () as usize,
        mayon_rt::atomic_add as *const () as usize,
        mayon_rt::atomic_cas as *const () as usize,
        mayon_rt::atomic_free as *const () as usize,
        mayon_rt::chan_new as *const () as usize,
        mayon_rt::chan_send as *const () as usize,
        mayon_rt::chan_recv as *const () as usize,
        mayon_rt::chan_try_recv as *const () as usize,
        mayon_rt::chan_len as *const () as usize,
        mayon_rt::chan_close as *const () as usize,
        mayon_rt::chan_free as *const () as usize,
        mayon_rt::proc_spawn as *const () as usize,
        mayon_rt::proc_pid as *const () as usize,
        mayon_rt::proc_wait as *const () as usize,
        mayon_rt::proc_try_wait as *const () as usize,
        mayon_rt::proc_kill as *const () as usize,
        mayon_rt::json_parse as *const () as usize,
        mayon_rt::json_is_valid as *const () as usize,
        mayon_rt::json_get_str as *const () as usize,
        mayon_rt::json_get_int as *const () as usize,
        mayon_rt::json_get_float as *const () as usize,
        mayon_rt::json_get_bool as *const () as usize,
        mayon_rt::json_has as *const () as usize,
        mayon_rt::json_stringify as *const () as usize,
        mayon_rt::json_obj_new as *const () as usize,
        mayon_rt::json_obj_set_str as *const () as usize,
        mayon_rt::json_obj_set_int as *const () as usize,
        mayon_rt::json_obj_set_bool as *const () as usize,
        mayon_rt::json_free as *const () as usize,
        mayon_rt::net_tcp_listen as *const () as usize,
        mayon_rt::net_tcp_local_port as *const () as usize,
        mayon_rt::net_tcp_accept as *const () as usize,
        mayon_rt::net_tcp_connect as *const () as usize,
        mayon_rt::net_tcp_write as *const () as usize,
        mayon_rt::net_tcp_read as *const () as usize,
        mayon_rt::net_tcp_close as *const () as usize,
        mayon_rt::net_tcp_listener_close as *const () as usize,
        mayon_rt::http_get as *const () as usize,
        mayon_rt::http_respond as *const () as usize,
        mayon_rt::io_open as *const () as usize,
        mayon_rt::io_read as *const () as usize,
        mayon_rt::io_read_n as *const () as usize,
        mayon_rt::io_readline as *const () as usize,
        mayon_rt::io_readlines as *const () as usize,
        mayon_rt::io_write as *const () as usize,
        mayon_rt::io_flush as *const () as usize,
        mayon_rt::io_seek as *const () as usize,
        mayon_rt::io_tell as *const () as usize,
        mayon_rt::io_close as *const () as usize,
        mayon_rt::fs_mkdir_all as *const () as usize,
        mayon_rt::fs_remove_all as *const () as usize,
        mayon_rt::fs_read_lines as *const () as usize,
        mayon_rt::os_argc as *const () as usize,
        mayon_rt::os_argv as *const () as usize,
        mayon_rt::os_args as *const () as usize,
        mayon_rt::os_home_dir as *const () as usize,
        mayon_rt::path_abs as *const () as usize,
        mayon_rt::path_is_abs as *const () as usize,
        mayon_rt::time_now_sec as *const () as usize,
        mayon_rt::time_sleep_sec as *const () as usize,
        mayon_rt::time_monotonic_ms as *const () as usize,
        mayon_rt::time_monotonic_ns as *const () as usize,
        mayon_rt::time_perf_counter as *const () as usize,
        mayon_rt::time_utc_iso as *const () as usize,
        mayon_rt::time_format_utc as *const () as usize,
        mayon_rt::tempfile_gettempdir as *const () as usize,
        mayon_rt::tempfile_mkstemp as *const () as usize,
        mayon_rt::tempfile_mkdtemp as *const () as usize,
        mayon_rt::tempfile_write_temp as *const () as usize,
        mayon_rt::tempfile_cleanup as *const () as usize,
        mayon_rt::net_tcp_set_timeout_ms as *const () as usize,
        mayon_rt::net_udp_bind as *const () as usize,
        mayon_rt::net_udp_local_port as *const () as usize,
        mayon_rt::net_udp_send_to as *const () as usize,
        mayon_rt::net_udp_recv_from as *const () as usize,
        mayon_rt::net_udp_close as *const () as usize,
        mayon_rt::net_dns_lookup as *const () as usize,
        mayon_rt::http_post as *const () as usize,
        mayon_rt::__mayon_dbg_enter as *const () as usize,
        mayon_rt::__mayon_dbg_exit as *const () as usize,
        mayon_rt::__mayon_dbg_step as *const () as usize,
        mayon_rt::__mayon_dbg_set_local as *const () as usize,
        mayon_rt::breakpoint as *const () as usize,
        mayon_rt::math_sin as *const () as usize,
        mayon_rt::math_cos as *const () as usize,
        mayon_rt::math_tan as *const () as usize,
        mayon_rt::math_sqrt as *const () as usize,
        mayon_rt::math_pow as *const () as usize,
        mayon_rt::math_log as *const () as usize,
        mayon_rt::math_log10 as *const () as usize,
        mayon_rt::math_exp as *const () as usize,
        mayon_rt::math_floor as *const () as usize,
        mayon_rt::math_ceil as *const () as usize,
        mayon_rt::math_round as *const () as usize,
        mayon_rt::math_fabs as *const () as usize,
        mayon_rt::math_pi as *const () as usize,
        mayon_rt::math_e as *const () as usize,
        mayon_rt::re_is_match as *const () as usize,
        mayon_rt::re_find as *const () as usize,
        mayon_rt::re_replace as *const () as usize,
        mayon_rt::re_split as *const () as usize,
        mayon_rt::dt_now_utc as *const () as usize,
        mayon_rt::dt_today as *const () as usize,
        mayon_rt::dt_timestamp as *const () as usize,
        mayon_rt::dt_from_timestamp as *const () as usize,
        mayon_rt::log_set_level as *const () as usize,
        mayon_rt::log_debug as *const () as usize,
        mayon_rt::log_info as *const () as usize,
        mayon_rt::log_warn as *const () as usize,
        mayon_rt::log_error as *const () as usize,
        mayon_rt::hash_sha256 as *const () as usize,
        mayon_rt::hash_sha512 as *const () as usize,
        mayon_rt::hash_hmac_sha256 as *const () as usize,
        mayon_rt::secrets_token_hex as *const () as usize,
        mayon_rt::secrets_randbelow as *const () as usize,
        mayon_rt::b64_encode as *const () as usize,
        mayon_rt::b64_decode as *const () as usize,
        mayon_rt::b64_urlsafe_encode as *const () as usize,
        mayon_rt::b64_urlsafe_decode as *const () as usize,
        mayon_rt::url_quote as *const () as usize,
        mayon_rt::url_unquote as *const () as usize,
        mayon_rt::csv_parse_row as *const () as usize,
        mayon_rt::csv_format_row as *const () as usize,
        mayon_rt::zlib_compress_b64 as *const () as usize,
        mayon_rt::zlib_decompress_b64 as *const () as usize,
        mayon_rt::uuid_v4 as *const () as usize,
        mayon_rt::uuid_v7 as *const () as usize,
        mayon_rt::subproc_run_stdout as *const () as usize,
        mayon_rt::subproc_run_status as *const () as usize,
        mayon_rt::test_assert_true as *const () as usize,
        mayon_rt::test_assert_eq_int as *const () as usize,
        mayon_rt::test_assert_eq_str as *const () as usize,
        mayon_rt::test_summary as *const () as usize,
        mayon_rt::sqlite_open as *const () as usize,
        mayon_rt::sqlite_execute as *const () as usize,
        mayon_rt::sqlite_query_int as *const () as usize,
        mayon_rt::sqlite_query_str as *const () as usize,
        mayon_rt::sqlite_close as *const () as usize,
    ];
    std::hint::black_box(_keep);
    let ret = unsafe { __mayon_main() };
    mayon_rt::__mayon_rt_cleanup();
    if std::env::var("MAYON_VERBOSE").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true")) {
        println!("main() returned: {}", ret);
    }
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

            let mut cmd = Command::new("rustc");
            cmd.arg(&entry_path)
                .arg("--crate-name")
                .arg("mayon_app")
                .arg("-o")
                .arg(&out_file);
            for dir in collect_cargo_dep_dirs(&deps_dir) {
                cmd.arg("-L").arg(format!("dependency={}", dir.display()));
            }
            cmd.arg("--extern")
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
            #[cfg(feature = "migrate")]
            {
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
            #[cfg(not(feature = "migrate"))]
            {
                eprintln!(
                    "error: 'mayon migrate' requires the 'migrate' feature (rebuild with --features migrate). See crates/mayon-migrate/LICENSE."
                );
                process::exit(1);
            }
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
            if other.ends_with(".myn") || other.ends_with(".mync") {
                run_file(other, false, verbose);
            } else {
                eprintln!("error: unknown command '{}'", other);
                print_usage();
                process::exit(1);
            }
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

    #[cfg(feature = "mvm")]
    #[test]
    fn test_portable_mync_build_and_run_example() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let example_path = manifest_dir
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples")
            .join("01_types.myn");
        let (typed, _warnings, _vreport, _imports) =
            compile_frontend(example_path.to_str().unwrap(), BorrowMode::Ergonomic);
        let temp_mync = env::temp_dir().join("mayon_driver_test_01_types.mync");
        let size = mayon_mvm::write_bundle_file(
            &temp_mync,
            &typed,
            "01_types",
            env!("CARGO_PKG_VERSION"),
            true,
        )
        .unwrap();
        assert!(size > 16);
        let ret = mayon_mvm::run_file(&temp_mync, None).unwrap();
        let _ = fs::remove_file(&temp_mync);
        assert_eq!(ret, 50);
    }

    #[cfg(feature = "mvm")]
    #[test]
    fn test_multifile_project_portable_mync_bundle() {
        let proj = env::temp_dir().join(format!("mayon_multifile_proj_{}", std::process::id()));
        let _ = fs::remove_dir_all(&proj);
        fs::create_dir_all(&proj).unwrap();

        fs::write(
            proj.join("mayon.toml"),
            "[package]\nname = \"multi_proj\"\nversion = \"0.3.0\"\n",
        )
        .unwrap();
        fs::write(
            proj.join("math_helpers.myn"),
            "def square(x: int) -> int:\n    return x * x\n",
        )
        .unwrap();
        fs::write(
            proj.join("stats.myn"),
            "import math_helpers\n\ndef sum_squares(n: int) -> int:\n    let mut acc: int = 0\n    for i in 1..(n + 1):\n        acc += square(i)\n    return acc\n",
        )
        .unwrap();
        fs::write(
            proj.join("main.myn"),
            "import stats\n\ndef main() -> int:\n    return sum_squares(5)\n",
        )
        .unwrap();

        let (entry, pkg_name) = resolve_project_entry(proj.to_str().unwrap());
        assert_eq!(pkg_name.as_deref(), Some("multi_proj"));

        let (typed, _warnings, _vreport, _imports) =
            compile_frontend(&entry, BorrowMode::Ergonomic);
        let out_mync = proj.join("multi_proj.mync");
        mayon_mvm::write_bundle_file(&out_mync, &typed, "multi_proj", "0.3.0", true).unwrap();

        let ret = mayon_mvm::run_file(&out_mync, None).unwrap();
        let _ = fs::remove_dir_all(&proj);
        // 1 + 4 + 9 + 16 + 25 = 55
        assert_eq!(ret, 55);
    }
}
