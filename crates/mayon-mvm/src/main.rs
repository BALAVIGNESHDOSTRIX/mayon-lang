//! Standalone Mayon Virtual Machine (`mvm`) runtime CLI.

use std::env;
use std::path::{Path, PathBuf};
use std::process;
use std::time::Instant;

fn print_usage() {
    eprintln!(
        "MVM — Mayon Virtual Machine Runtime (v{}) — by BALAVIGNESH M",
        env!("CARGO_PKG_VERSION")
    );
    eprintln!("Usage:");
    eprintln!("  mvm <file.mync>                                   Verify and run a portable .mync bundle");
    eprintln!("  mvm run [--release|--fast] [--env K=V] <file.mync>");
    eprintln!("                                                    Run with optional JIT opt & env override");
    eprintln!("  mvm host [--release|--fast] [--isolate] [--parallel] [--timeout-ms N] [--env K=V] <a.mync> [b.mync ...]");
    eprintln!("                                                    Run multiple .mync projects under one host");
    eprintln!("  mvm inspect <file.mync>                           Inspect bundle metadata and exports");
    eprintln!("  mvm bench [--iterations N] [--release|--fast] <file.mync>");
    eprintln!("                                                    Benchmark decode, cold JIT, and warm cached runs");
    eprintln!("  mvm cache <path|list|clear>                       Inspect or clear ~/.mayon/mvm-cache/");
    eprintln!("  mvm --version                                     Show MVM version");
    eprintln!("  mvm --help                                        Show this help message");
}

fn run_mync(path: &str, release_override: Option<bool>, verbose: bool) {
    let ret = mayon_mvm::run_file(Path::new(path), release_override).unwrap_or_else(|e| {
        eprintln!("mvm error in '{}': {}", path, e);
        process::exit(1);
    });
    if verbose {
        println!("main() returned: {}", ret);
    }
}

fn inspect_mync(path: &str) {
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

fn bench_mync(path: &str, iterations: usize, release_override: Option<bool>) {
    let t_dec = Instant::now();
    let bundle = mayon_mvm::read_bundle_file(Path::new(path)).unwrap_or_else(|e| {
        eprintln!("mvm error in '{}': {}", path, e);
        process::exit(1);
    });
    let decode_ms = t_dec.elapsed().as_secs_f64() * 1000.0;

    let mut engine = mayon_mvm::MvmEngine::with_default_cache();
    let (key, _, _) = engine
        .load_or_compile(&bundle, release_override)
        .unwrap_or_else(|e| {
            eprintln!("mvm compile error in '{}': {}", path, e);
            process::exit(1);
        });
    let cold_compile_ms = engine.stats().total_compile_ms;

    let mut times_ms = Vec::with_capacity(iterations);
    let mut last_ret = 0i64;
    for _ in 0..iterations {
        let t0 = Instant::now();
        last_ret = engine.run_bundle(&bundle, release_override).unwrap_or_else(|e| {
            eprintln!("mvm run error in '{}': {}", path, e);
            process::exit(1);
        });
        times_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }

    let min_ms = times_ms.iter().copied().fold(f64::INFINITY, f64::min);
    let max_ms = times_ms.iter().copied().fold(0.0_f64, f64::max);
    let avg_ms = times_ms.iter().sum::<f64>() / (times_ms.len().max(1) as f64);
    let stats = engine.stats();
    let total_lookups = stats.mem_hits + stats.misses;
    let hit_rate = if total_lookups > 0 {
        (stats.mem_hits as f64 / total_lookups as f64) * 100.0
    } else {
        0.0
    };

    println!("=== MVM Benchmark: {} ===", bundle.header.app_name);
    println!("Cache Key:        {}", key);
    println!("Decode + Verify:  {:.2} ms", decode_ms);
    println!("Cold JIT Compile: {} ms", cold_compile_ms);
    println!(
        "Warm Runs ({}):    min {:.2} ms | avg {:.2} ms | max {:.2} ms",
        iterations, min_ms, avg_ms, max_ms
    );
    println!(
        "Cache Stats:      hits={} misses={} ({:.1}% hit rate)",
        stats.mem_hits, stats.misses, hit_rate
    );
    println!("Return Value:     {}", last_ret);
}

fn cache_cmd(sub: &str) {
    let dir = mayon_mvm::default_cache_dir();
    match sub {
        "path" => {
            println!("{}", dir.display());
        }
        "list" => {
            let entries = mayon_mvm::list_cache_entries(&dir).unwrap_or_else(|e| {
                eprintln!("mvm cache error: {}", e);
                process::exit(1);
            });
            println!("Cache Dir: {}", dir.display());
            if entries.is_empty() {
                println!("(empty)");
                return;
            }
            for e in entries {
                println!(
                    "{}  app={}  opt={}  target={}  compile={}ms  v{}",
                    e.key, e.app_name, e.opt, e.target, e.compile_ms, e.bundle_version
                );
            }
        }
        "clear" => {
            let removed = mayon_mvm::clear_cache(&dir).unwrap_or_else(|e| {
                eprintln!("mvm cache error: {}", e);
                process::exit(1);
            });
            println!("cleared {} cached file(s) from {}", removed, dir.display());
        }
        other => {
            eprintln!("error: unknown cache subcommand '{}' (expected path|list|clear)", other);
            process::exit(1);
        }
    }
}

fn parse_env_pair(s: &str) -> (String, String) {
    match s.split_once('=') {
        Some((k, v)) if !k.is_empty() => (k.to_string(), v.to_string()),
        _ => {
            eprintln!("error: --env expects KEY=VALUE, got '{}'", s);
            process::exit(1);
        }
    }
}

fn host_cmd(paths: Vec<PathBuf>, opts: mayon_mvm::HostOptions) {
    let t_total = Instant::now();
    let results = if opts.isolate {
        let exe = env::current_exe().unwrap_or_else(|e| {
            eprintln!("mvm host error locating current executable: {}", e);
            process::exit(1);
        });
        mayon_mvm::MvmHost::run_all_isolated(&exe, &paths, &opts)
    } else {
        let mut host = mayon_mvm::MvmHost::with_default_cache();
        for p in &paths {
            host.load_file(p).unwrap_or_else(|e| {
                eprintln!("mvm host error loading '{}': {}", p.display(), e);
                process::exit(1);
            });
        }
        host.run_all_in_process(&opts)
    };
    let total_ms = t_total.elapsed().as_millis() as u64;

    let mode = match (opts.isolate, opts.parallel) {
        (true, true) => "isolated-parallel",
        (true, false) => "isolated-sequential",
        (false, _) => "in-process",
    };
    println!("=== MVM Host Summary ({}, {} app(s)) ===", mode, results.len());
    let mut any_failed = false;
    for r in &results {
        let status_str = match &r.status {
            mayon_mvm::AppStatus::Ok => "ok".to_string(),
            mayon_mvm::AppStatus::TimedOut => {
                any_failed = true;
                "timeout".to_string()
            }
            mayon_mvm::AppStatus::Failed(msg) => {
                any_failed = true;
                format!("failed ({})", msg)
            }
        };
        let exit_str = r
            .exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "-".to_string());
        println!(
            "  {:<18} status={:<10} exit={:<4} compile={}ms  exec={}ms  cache={}",
            r.app_name,
            status_str,
            exit_str,
            r.compile_ms,
            r.exec_ms,
            if r.cache_hit { "hit" } else { "miss" }
        );
    }
    println!("Total Wall Time:  {} ms", total_ms);
    if any_failed {
        process::exit(1);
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
        print_usage();
        process::exit(1);
    }

    match args[1].as_str() {
        "--help" | "-h" | "help" => print_usage(),
        "--version" | "-V" | "version" => {
            println!("MVM (Mayon Virtual Machine) {}", env!("CARGO_PKG_VERSION"));
        }
        "run" => {
            let mut release_override = None;
            let mut target: Option<&str> = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--release" => release_override = Some(true),
                    "--fast" => release_override = Some(false),
                    "--env" => {
                        i += 1;
                        let val = args.get(i).unwrap_or_else(|| {
                            eprintln!("error: --env requires KEY=VALUE");
                            process::exit(1);
                        });
                        let (k, v) = parse_env_pair(val);
                        env::set_var(k, v);
                    }
                    s if s.starts_with('-') => {
                        eprintln!("error: unknown option '{}'", s);
                        process::exit(1);
                    }
                    s => target = Some(s),
                }
                i += 1;
            }
            let path = target.unwrap_or_else(|| {
                eprintln!("error: missing <file.mync> argument");
                process::exit(1);
            });
            run_mync(path, release_override, verbose);
        }
        "host" => {
            let mut opts = mayon_mvm::HostOptions::default();
            let mut paths: Vec<PathBuf> = Vec::new();
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--release" => opts.release_override = Some(true),
                    "--fast" => opts.release_override = Some(false),
                    "--isolate" => opts.isolate = true,
                    "--parallel" => opts.parallel = true,
                    "--timeout-ms" => {
                        i += 1;
                        let val = args.get(i).unwrap_or_else(|| {
                            eprintln!("error: --timeout-ms requires a number");
                            process::exit(1);
                        });
                        let ms = val.parse::<u64>().unwrap_or_else(|_| {
                            eprintln!("error: invalid --timeout-ms '{}'", val);
                            process::exit(1);
                        });
                        opts.timeout_ms = Some(ms);
                    }
                    "--env" => {
                        i += 1;
                        let val = args.get(i).unwrap_or_else(|| {
                            eprintln!("error: --env requires KEY=VALUE");
                            process::exit(1);
                        });
                        opts.env_vars.push(parse_env_pair(val));
                    }
                    s if s.starts_with('-') => {
                        eprintln!("error: unknown host option '{}'", s);
                        process::exit(1);
                    }
                    s => paths.push(PathBuf::from(s)),
                }
                i += 1;
            }
            if paths.is_empty() {
                eprintln!("error: `mvm host` requires at least one <file.mync> argument");
                process::exit(1);
            }
            host_cmd(paths, opts);
        }
        "inspect" => {
            let path = args.get(2).unwrap_or_else(|| {
                eprintln!("error: missing <file.mync> argument");
                process::exit(1);
            });
            inspect_mync(path);
        }
        "bench" => {
            let mut iterations = 5usize;
            let mut release_override = None;
            let mut target: Option<&str> = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--release" => release_override = Some(true),
                    "--fast" => release_override = Some(false),
                    "--iterations" | "-n" => {
                        i += 1;
                        let val = args.get(i).unwrap_or_else(|| {
                            eprintln!("error: --iterations requires a number");
                            process::exit(1);
                        });
                        iterations = val.parse::<usize>().unwrap_or_else(|_| {
                            eprintln!("error: invalid iterations '{}'", val);
                            process::exit(1);
                        }).max(1);
                    }
                    s if s.starts_with('-') => {
                        eprintln!("error: unknown option '{}'", s);
                        process::exit(1);
                    }
                    s => target = Some(s),
                }
                i += 1;
            }
            let path = target.unwrap_or_else(|| {
                eprintln!("error: missing <file.mync> argument");
                process::exit(1);
            });
            bench_mync(path, iterations, release_override);
        }
        "cache" => {
            let sub = args.get(2).map(|s| s.as_str()).unwrap_or("list");
            cache_cmd(sub);
        }
        other => {
            run_mync(other, None, verbose);
        }
    }
}
