//! Standalone Mayon Virtual Machine (`mvm`) runtime CLI.

use std::env;
use std::path::Path;
use std::process;

fn print_usage() {
    eprintln!(
        "MVM — Mayon Virtual Machine Runtime (v{}) — by BALAVIGNESH M",
        env!("CARGO_PKG_VERSION")
    );
    eprintln!("Usage:");
    eprintln!("  mvm <file.mync>                        Verify and run a portable .mync bundle");
    eprintln!("  mvm run [--release|--fast] <file.mync> Run with optional JIT optimization override");
    eprintln!("  mvm inspect <file.mync>                Inspect bundle metadata and exports");
    eprintln!("  mvm --version                          Show MVM version");
    eprintln!("  mvm --help                             Show this help message");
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
    println!("Checksum:         0x{:016x}", bundle.header.checksum);
    println!("Default JIT Opt:  {}", if release_flag { "release" } else { "fast" });
    println!("Structs:          {}", bundle.program.structs.len());
    println!("Enums:            {}", bundle.program.enums.len());
    println!("Functions:        {}", bundle.program.functions.len());
    if exports.is_empty() {
        println!("Exports:          (none)");
    } else {
        println!("Exports:          {}", exports.join(", "));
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
            for arg in args.iter().skip(2) {
                match arg.as_str() {
                    "--release" => release_override = Some(true),
                    "--fast" => release_override = Some(false),
                    s if s.starts_with('-') => {
                        eprintln!("error: unknown option '{}'", s);
                        process::exit(1);
                    }
                    s => target = Some(s),
                }
            }
            let path = target.unwrap_or_else(|| {
                eprintln!("error: missing <file.mync> argument");
                process::exit(1);
            });
            run_mync(path, release_override, verbose);
        }
        "inspect" => {
            let path = args.get(2).unwrap_or_else(|| {
                eprintln!("error: missing <file.mync> argument");
                process::exit(1);
            });
            inspect_mync(path);
        }
        other => {
            run_mync(other, None, verbose);
        }
    }
}
