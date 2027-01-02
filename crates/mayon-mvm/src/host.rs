//! Multi-project MVM host and isolation supervisor.

use std::env;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::{read_bundle_file, MvmBundle, MvmEngine, MvmError};

/// Execution outcome for a single `.mync` app managed by [`MvmHost`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppStatus {
    Ok,
    Failed(String),
    TimedOut,
}

/// Per-app execution report returned by [`MvmHost`].
#[derive(Debug, Clone)]
pub struct AppRunResult {
    pub app_name: String,
    pub path: PathBuf,
    pub status: AppStatus,
    pub exit_code: Option<i64>,
    pub compile_ms: u64,
    pub exec_ms: u64,
    pub cache_hit: bool,
}

/// Options controlling multi-app execution in [`MvmHost`].
#[derive(Debug, Clone, Default)]
pub struct HostOptions {
    pub release_override: Option<bool>,
    pub isolate: bool,
    pub parallel: bool,
    pub timeout_ms: Option<u64>,
    pub env_vars: Vec<(String, String)>,
}

/// Supervisor that loads and runs multiple `.mync` projects in-process or in isolated processes.
pub struct MvmHost {
    engine: MvmEngine,
    apps: Vec<(String, PathBuf, MvmBundle)>,
}

impl MvmHost {
    /// Creates an [`MvmHost`] backed by an [`MvmEngine`] at `cache_dir`.
    pub fn new(cache_dir: PathBuf) -> Self {
        Self {
            engine: MvmEngine::new(cache_dir),
            apps: Vec::new(),
        }
    }

    /// Creates an [`MvmHost`] using the default MVM cache directory.
    pub fn with_default_cache() -> Self {
        Self {
            engine: MvmEngine::with_default_cache(),
            apps: Vec::new(),
        }
    }

    /// Returns a reference to the underlying [`MvmEngine`].
    pub fn engine(&self) -> &MvmEngine {
        &self.engine
    }

    /// Reads, verifies, and registers a `.mync` bundle file with the host.
    pub fn load_file(&mut self, path: &Path) -> Result<String, MvmError> {
        let bundle = read_bundle_file(path)?;
        let app_name = bundle.header.app_name.clone();
        self.apps
            .push((app_name.clone(), path.to_path_buf(), bundle));
        Ok(app_name)
    }

    /// Runs all loaded apps sequentially in-process, sharing the [`MvmEngine`] JIT cache
    /// with panic isolation per app.
    pub fn run_all_in_process(&mut self, opts: &HostOptions) -> Vec<AppRunResult> {
        for (k, v) in &opts.env_vars {
            env::set_var(k, v);
        }

        let mut results = Vec::with_capacity(self.apps.len());
        for (app_name, path, bundle) in &self.apps {
            let compile_res = self.engine.load_or_compile(bundle, opts.release_override);
            match compile_res {
                Err(e) => {
                    results.push(AppRunResult {
                        app_name: app_name.clone(),
                        path: path.clone(),
                        status: AppStatus::Failed(e.0),
                        exit_code: None,
                        compile_ms: 0,
                        exec_ms: 0,
                        cache_hit: false,
                    });
                }
                Ok((_, cache_hit, compile_ms)) => {
                    let t_exec = Instant::now();
                    let outcome = catch_unwind(AssertUnwindSafe(|| {
                        self.engine.run_bundle(bundle, opts.release_override)
                    }));
                    let exec_ms = t_exec.elapsed().as_millis() as u64;

                    match outcome {
                        Ok(Ok(code)) => results.push(AppRunResult {
                            app_name: app_name.clone(),
                            path: path.clone(),
                            status: AppStatus::Ok,
                            exit_code: Some(code),
                            compile_ms,
                            exec_ms,
                            cache_hit,
                        }),
                        Ok(Err(e)) => results.push(AppRunResult {
                            app_name: app_name.clone(),
                            path: path.clone(),
                            status: AppStatus::Failed(e.0),
                            exit_code: None,
                            compile_ms,
                            exec_ms,
                            cache_hit,
                        }),
                        Err(_) => results.push(AppRunResult {
                            app_name: app_name.clone(),
                            path: path.clone(),
                            status: AppStatus::Failed("app panicked during execution".to_string()),
                            exit_code: None,
                            compile_ms,
                            exec_ms,
                            cache_hit,
                        }),
                    }
                }
            }
        }
        results
    }

    /// Runs `.mync` bundles in isolated child processes (`mvm run`), optionally in parallel
    /// and with a per-app timeout.
    pub fn run_all_isolated(
        mvm_exe: &Path,
        paths: &[PathBuf],
        opts: &HostOptions,
    ) -> Vec<AppRunResult> {
        if opts.parallel && paths.len() > 1 {
            return thread::scope(|scope| {
                let handles: Vec<_> = paths
                    .iter()
                    .map(|p| scope.spawn(|| run_single_isolated(mvm_exe, p, opts)))
                    .collect();
                handles
                    .into_iter()
                    .map(|h| {
                        h.join().unwrap_or_else(|_| AppRunResult {
                            app_name: "unknown".to_string(),
                            path: PathBuf::new(),
                            status: AppStatus::Failed("worker thread panicked".to_string()),
                            exit_code: None,
                            compile_ms: 0,
                            exec_ms: 0,
                            cache_hit: false,
                        })
                    })
                    .collect()
            });
        }

        paths
            .iter()
            .map(|p| run_single_isolated(mvm_exe, p, opts))
            .collect()
    }
}

fn run_single_isolated(mvm_exe: &Path, path: &Path, opts: &HostOptions) -> AppRunResult {
    let app_name = read_bundle_file(path)
        .map(|b| b.header.app_name)
        .unwrap_or_else(|_| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("app")
                .to_string()
        });

    let mut cmd = Command::new(mvm_exe);
    cmd.arg("run");
    match opts.release_override {
        Some(true) => {
            cmd.arg("--release");
        }
        Some(false) => {
            cmd.arg("--fast");
        }
        None => {}
    }
    cmd.arg(path);
    for (k, v) in &opts.env_vars {
        cmd.env(k, v);
    }
    cmd.stdout(Stdio::inherit()).stderr(Stdio::inherit());

    let start = Instant::now();
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return AppRunResult {
                app_name,
                path: path.to_path_buf(),
                status: AppStatus::Failed(format!("failed to spawn {}: {}", mvm_exe.display(), e)),
                exit_code: None,
                compile_ms: 0,
                exec_ms: 0,
                cache_hit: false,
            };
        }
    };

    if let Some(timeout_ms) = opts.timeout_ms {
        let deadline = Duration::from_millis(timeout_ms);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let exec_ms = start.elapsed().as_millis() as u64;
                    let code = status.code().map(|c| c as i64);
                    let app_status = if status.success() {
                        AppStatus::Ok
                    } else {
                        AppStatus::Failed(format!("exited with status {}", status))
                    };
                    return AppRunResult {
                        app_name,
                        path: path.to_path_buf(),
                        status: app_status,
                        exit_code: code,
                        compile_ms: 0,
                        exec_ms,
                        cache_hit: false,
                    };
                }
                Ok(None) => {
                    if start.elapsed() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        let exec_ms = start.elapsed().as_millis() as u64;
                        return AppRunResult {
                            app_name,
                            path: path.to_path_buf(),
                            status: AppStatus::TimedOut,
                            exit_code: None,
                            compile_ms: 0,
                            exec_ms,
                            cache_hit: false,
                        };
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => {
                    let exec_ms = start.elapsed().as_millis() as u64;
                    return AppRunResult {
                        app_name,
                        path: path.to_path_buf(),
                        status: AppStatus::Failed(format!("wait error: {}", e)),
                        exit_code: None,
                        compile_ms: 0,
                        exec_ms,
                        cache_hit: false,
                    };
                }
            }
        }
    } else {
        match child.wait() {
            Ok(status) => {
                let exec_ms = start.elapsed().as_millis() as u64;
                let code = status.code().map(|c| c as i64);
                let app_status = if status.success() {
                    AppStatus::Ok
                } else {
                    AppStatus::Failed(format!("exited with status {}", status))
                };
                AppRunResult {
                    app_name,
                    path: path.to_path_buf(),
                    status: app_status,
                    exit_code: code,
                    compile_ms: 0,
                    exec_ms,
                    cache_hit: false,
                }
            }
            Err(e) => {
                let exec_ms = start.elapsed().as_millis() as u64;
                AppRunResult {
                    app_name,
                    path: path.to_path_buf(),
                    status: AppStatus::Failed(format!("wait error: {}", e)),
                    exit_code: None,
                    compile_ms: 0,
                    exec_ms,
                    cache_hit: false,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write_bundle_file;
    use mayon_borrowck::{check_borrows, BorrowMode};
    use mayon_hir::lower;
    use mayon_lexer::tokenize;
    use mayon_parser::parse;
    use mayon_typeck::{check, TypedProgram};
    use mayon_verify::{verify_and_optimize, ProofCache};
    use std::fs;

    fn compile_src(src: &str) -> TypedProgram {
        let tokens = tokenize(src).unwrap();
        let ast = parse(&tokens).unwrap();
        let hir = lower(&ast);
        let mut typed = check(&hir).unwrap();
        check_borrows(&typed, BorrowMode::Ergonomic).unwrap();
        let mut cache = ProofCache::new();
        verify_and_optimize(&mut typed, &mut cache).unwrap();
        typed
    }

    #[test]
    fn test_mvm_host_runs_multiple_bundles_in_process() {
        let base = env::temp_dir().join(format!("mayon_mvm_host_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let p1 = base.join("svc_a.mync");
        let p2 = base.join("svc_b.mync");
        let p3 = base.join("svc_c.mync");

        write_bundle_file(
            &p1,
            &compile_src("def main() -> int:\n    return 10\n"),
            "svc_a",
            "0.3.0",
            true,
        )
        .unwrap();
        write_bundle_file(
            &p2,
            &compile_src("def main() -> int:\n    return 20\n"),
            "svc_b",
            "0.3.0",
            true,
        )
        .unwrap();
        write_bundle_file(
            &p3,
            &compile_src("def main() -> int:\n    return 30\n"),
            "svc_c",
            "0.3.0",
            true,
        )
        .unwrap();

        let mut host = MvmHost::new(base.join("cache"));
        assert_eq!(host.load_file(&p1).unwrap(), "svc_a");
        assert_eq!(host.load_file(&p2).unwrap(), "svc_b");
        assert_eq!(host.load_file(&p3).unwrap(), "svc_c");

        let opts = HostOptions::default();
        let first = host.run_all_in_process(&opts);
        assert_eq!(first.len(), 3);
        assert_eq!(first[0].status, AppStatus::Ok);
        assert_eq!(first[0].exit_code, Some(10));
        assert!(!first[0].cache_hit);
        assert_eq!(first[1].status, AppStatus::Ok);
        assert_eq!(first[1].exit_code, Some(20));
        assert!(!first[1].cache_hit);
        assert_eq!(first[2].status, AppStatus::Ok);
        assert_eq!(first[2].exit_code, Some(30));
        assert!(!first[2].cache_hit);

        let second = host.run_all_in_process(&opts);
        assert!(second.iter().all(|r| r.status == AppStatus::Ok && r.cache_hit));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_mvm_host_missing_file_returns_error() {
        let mut host = MvmHost::new(env::temp_dir().join("mayon_mvm_host_missing"));
        let err = host
            .load_file(Path::new("nonexistent_bundle_xyz.mync"))
            .unwrap_err();
        assert!(err.0.contains("failed to read"));
    }
}
