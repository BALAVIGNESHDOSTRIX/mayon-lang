//! Content-addressed JIT cache and multi-bundle [`MvmEngine`] for Mayon Virtual Machine.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use mayon_codegen_cranelift::{jit_compile_with_opt, CompiledJitProgram};
use sha2::{Digest, Sha256};

use crate::{read_bundle_file, sha256_hex, MvmBundle, MvmError, FLAG_RELEASE_OPT};

/// Runtime ABI version mixed into cache keys so incompatible runtimes never share cache entries.
pub const MVM_RT_ABI_VERSION: u32 = 1;

/// Deterministic content-addressed key for a compiled `.mync` bundle.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheKey(pub String);

impl CacheKey {
    /// Computes a deterministic 32-hex-char cache key from bundle hash, host target,
    /// optimization level, and runtime ABI version.
    pub fn from_bundle(bundle: &MvmBundle, release: bool) -> Self {
        let mut hasher = Sha256::new();
        if let Some(sha) = &bundle.header.sha256 {
            hasher.update(sha);
        } else {
            hasher.update(bundle.header.checksum.to_le_bytes());
        }
        hasher.update(env::consts::ARCH.as_bytes());
        hasher.update(b"-");
        hasher.update(env::consts::OS.as_bytes());
        hasher.update(if release {
            b":release".as_slice()
        } else {
            b":fast".as_slice()
        });
        hasher.update(MVM_RT_ABI_VERSION.to_le_bytes());
        let digest: [u8; 32] = hasher.finalize().into();
        let hex = sha256_hex(&digest);
        Self(hex[..32].to_string())
    }
}

/// Cumulative statistics for an [`MvmEngine`] instance.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub mem_hits: u64,
    pub misses: u64,
    pub total_compile_ms: u64,
}

/// Metadata for a single on-disk cache entry (`<key>.meta`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntryInfo {
    pub key: String,
    pub app_name: String,
    pub opt: String,
    pub target: String,
    pub compile_ms: u64,
    pub bundle_version: u16,
    pub size_bytes: u64,
}

/// Returns the default MVM cache directory (`MAYON_MVM_CACHE_DIR` or `~/.mayon/mvm-cache`).
pub fn default_cache_dir() -> PathBuf {
    if let Ok(override_dir) = env::var("MAYON_MVM_CACHE_DIR") {
        if !override_dir.trim().is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    let home = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir);
    home.join(".mayon").join("mvm-cache")
}

/// Writes `<key>.meta` metadata to `dir` for observability and cache inspection.
pub fn write_cache_meta(
    dir: &Path,
    key: &str,
    bundle: &MvmBundle,
    release: bool,
    compile_ms: u64,
) -> Result<(), MvmError> {
    fs::create_dir_all(dir).map_err(|e| {
        MvmError(format!(
            "failed to create MVM cache directory '{}': {}",
            dir.display(),
            e
        ))
    })?;
    let meta_path = dir.join(format!("{}.meta", key));
    let content = format!(
        "app_name={}\nopt={}\ntarget={}-{}\ncompile_ms={}\nbundle_version={}\nabi_version={}\n",
        bundle.header.app_name,
        if release { "release" } else { "fast" },
        env::consts::ARCH,
        env::consts::OS,
        compile_ms,
        bundle.header.version,
        MVM_RT_ABI_VERSION,
    );
    fs::write(&meta_path, content).map_err(|e| {
        MvmError(format!(
            "failed to write cache metadata '{}': {}",
            meta_path.display(),
            e
        ))
    })
}

/// Lists all `.meta` entries currently stored in `dir`.
pub fn list_cache_entries(dir: &Path) -> Result<Vec<CacheEntryInfo>, MvmError> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    let rd = fs::read_dir(dir).map_err(|e| {
        MvmError(format!(
            "failed to read MVM cache directory '{}': {}",
            dir.display(),
            e
        ))
    })?;
    for entry in rd {
        let entry = entry.map_err(|e| MvmError(format!("cache read error: {}", e)))?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("meta") {
            continue;
        }
        let key = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        let text = fs::read_to_string(&path).unwrap_or_default();
        let mut info = CacheEntryInfo {
            key,
            app_name: String::new(),
            opt: String::new(),
            target: String::new(),
            compile_ms: 0,
            bundle_version: 0,
            size_bytes,
        };
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                match k {
                    "app_name" => info.app_name = v.to_string(),
                    "opt" => info.opt = v.to_string(),
                    "target" => info.target = v.to_string(),
                    "compile_ms" => info.compile_ms = v.parse().unwrap_or(0),
                    "bundle_version" => info.bundle_version = v.parse().unwrap_or(0),
                    _ => {}
                }
            }
        }
        entries.push(info);
    }
    entries.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(entries)
}

/// Removes all cached files from `dir` and returns the number of files deleted.
pub fn clear_cache(dir: &Path) -> Result<usize, MvmError> {
    if !dir.exists() {
        return Ok(0);
    }
    let mut removed = 0usize;
    let rd = fs::read_dir(dir).map_err(|e| {
        MvmError(format!(
            "failed to read MVM cache directory '{}': {}",
            dir.display(),
            e
        ))
    })?;
    for entry in rd {
        let entry = entry.map_err(|e| MvmError(format!("cache read error: {}", e)))?;
        let path = entry.path();
        if path.is_file() {
            fs::remove_file(&path).map_err(|e| {
                MvmError(format!(
                    "failed to remove cache file '{}': {}",
                    path.display(),
                    e
                ))
            })?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// Multi-bundle MVM execution engine with in-memory JIT caching and on-disk metadata tracking.
pub struct MvmEngine {
    cache_dir: PathBuf,
    compiled: HashMap<String, CompiledJitProgram>,
    stats: CacheStats,
}

impl MvmEngine {
    /// Creates an [`MvmEngine`] using the specified cache directory.
    pub fn new(cache_dir: PathBuf) -> Self {
        Self {
            cache_dir,
            compiled: HashMap::new(),
            stats: CacheStats::default(),
        }
    }

    /// Creates an [`MvmEngine`] using [`default_cache_dir()`].
    pub fn with_default_cache() -> Self {
        Self::new(default_cache_dir())
    }

    /// Returns cumulative cache hit/miss and compile time statistics.
    pub fn stats(&self) -> &CacheStats {
        &self.stats
    }

    /// Returns the number of distinct compiled bundles currently resident in memory.
    pub fn loaded_count(&self) -> usize {
        self.compiled.len()
    }

    /// Returns the cache directory path.
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Loads a compiled bundle from the in-memory cache or JIT-compiles it on miss.
    ///
    /// Returns `(cache_key, was_cache_hit, compile_ms)`.
    pub fn load_or_compile(
        &mut self,
        bundle: &MvmBundle,
        release_override: Option<bool>,
    ) -> Result<(String, bool, u64), MvmError> {
        let release = release_override.unwrap_or((bundle.header.flags & FLAG_RELEASE_OPT) != 0);
        let key = CacheKey::from_bundle(bundle, release).0;
        if self.compiled.contains_key(&key) {
            self.stats.mem_hits += 1;
            return Ok((key, true, 0));
        }

        let start = Instant::now();
        let prog = jit_compile_with_opt(&bundle.program, release).map_err(MvmError)?;
        let compile_ms = start.elapsed().as_millis() as u64;

        self.stats.misses += 1;
        self.stats.total_compile_ms += compile_ms;
        self.compiled.insert(key.clone(), prog);

        // Best-effort metadata persistence for `mvm cache list`.
        let _ = write_cache_meta(&self.cache_dir, &key, bundle, release, compile_ms);

        Ok((key, false, compile_ms))
    }

    /// Compiles (or reuses cached code for) `bundle` and executes `main() -> int`.
    pub fn run_bundle(
        &mut self,
        bundle: &MvmBundle,
        release_override: Option<bool>,
    ) -> Result<i64, MvmError> {
        let (key, _, _) = self.load_or_compile(bundle, release_override)?;
        let prog = self
            .compiled
            .get(&key)
            .ok_or_else(|| MvmError("internal cache error: missing compiled entry".to_string()))?;
        Ok(prog.run())
    }

    /// Reads, verifies, caches, and executes a `.mync` bundle file.
    pub fn run_file(
        &mut self,
        path: &Path,
        release_override: Option<bool>,
    ) -> Result<i64, MvmError> {
        let bundle = read_bundle_file(path)?;
        self.run_bundle(&bundle, release_override)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode_bundle, encode_bundle};
    use mayon_borrowck::{check_borrows, BorrowMode};
    use mayon_hir::lower;
    use mayon_lexer::tokenize;
    use mayon_parser::parse;
    use mayon_typeck::{check, TypedProgram};
    use mayon_verify::{verify_and_optimize, ProofCache};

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

    fn temp_cache_dir(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "mayon_mvm_cache_test_{}_{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn test_mvm_engine_cache_hit_and_multi_bundle() {
        let dir = temp_cache_dir("multi");
        let mut engine = MvmEngine::new(dir.clone());

        let b1 = decode_bundle(
            &encode_bundle(
                &compile_src("def main() -> int:\n    return 11\n"),
                "app1",
                "0.3.0",
                true,
            )
            .unwrap(),
        )
        .unwrap();
        let b2 = decode_bundle(
            &encode_bundle(
                &compile_src("def main() -> int:\n    return 29\n"),
                "app2",
                "0.3.0",
                true,
            )
            .unwrap(),
        )
        .unwrap();

        assert_eq!(engine.run_bundle(&b1, None).unwrap(), 11);
        assert_eq!(engine.run_bundle(&b2, None).unwrap(), 29);
        assert_eq!(engine.run_bundle(&b1, None).unwrap(), 11);
        assert_eq!(engine.run_bundle(&b2, None).unwrap(), 29);

        assert_eq!(engine.loaded_count(), 2);
        assert_eq!(engine.stats().misses, 2);
        assert_eq!(engine.stats().mem_hits, 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_mvm_cache_key_differs_by_opt_level() {
        let bundle = decode_bundle(
            &encode_bundle(
                &compile_src("def main() -> int:\n    return 1\n"),
                "opt_test",
                "0.3.0",
                true,
            )
            .unwrap(),
        )
        .unwrap();
        let k_rel = CacheKey::from_bundle(&bundle, true);
        let k_fast = CacheKey::from_bundle(&bundle, false);
        assert_ne!(k_rel, k_fast);
    }

    #[test]
    fn test_mvm_disk_cache_list_and_clear() {
        let dir = temp_cache_dir("disk");
        let mut engine = MvmEngine::new(dir.clone());
        let bundle = decode_bundle(
            &encode_bundle(
                &compile_src("def main() -> int:\n    return 5\n"),
                "disk_app",
                "0.3.0",
                true,
            )
            .unwrap(),
        )
        .unwrap();

        assert_eq!(engine.run_bundle(&bundle, None).unwrap(), 5);
        let entries = list_cache_entries(&dir).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].app_name, "disk_app");
        assert_eq!(entries[0].opt, "release");

        let removed = clear_cache(&dir).unwrap();
        assert_eq!(removed, 1);
        assert!(list_cache_entries(&dir).unwrap().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
