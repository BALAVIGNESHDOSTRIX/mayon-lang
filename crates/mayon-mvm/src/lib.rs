//! Mayon Virtual Machine (MVM) portable `.mync` bundle codec and JIT execution engine.

pub mod cache;
pub mod host;
pub use cache::{
    clear_cache, default_cache_dir, list_cache_entries, CacheEntryInfo, CacheKey, CacheStats,
    MvmEngine, MVM_RT_ABI_VERSION,
};
pub use host::{AppRunResult, AppStatus, HostOptions, MvmHost};

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use mayon_lexer::Span;
use mayon_parser::{BinOp, Ownership, UnaryOp};
use mayon_typeck::{
    ExternalFn, Ty, TypedContract, TypedEnum, TypedExpr, TypedExprKind, TypedFn, TypedMatchArm,
    TypedPattern, TypedProgram, TypedStmt, TypedStruct,
};
use sha2::{Digest, Sha256};

/// Magic header bytes identifying a portable Mayon bytecode/IR bundle (`.mync`).
pub const MVM_MAGIC: [u8; 4] = *b"MYNC";

/// Current `.mync` binary format version (v2).
pub const MVM_FORMAT_VERSION: u16 = 2;

/// Legacy `.mync` binary format version (v1).
pub const MVM_FORMAT_VERSION_V1: u16 = 1;

/// Flag bit indicating the bundle should run with release-level JIT optimizations by default.
pub const FLAG_RELEASE_OPT: u16 = 1 << 0;

/// Flag bit indicating the payload is zlib-compressed.
pub const FLAG_COMPRESSED: u16 = 1 << 1;

/// Flag bit indicating source spans were stripped from the bundle.
pub const FLAG_STRIP_SPANS: u16 = 1 << 2;

/// Flag bit indicating strings are stored in a deduplicated string table.
pub const FLAG_STRING_TABLE: u16 = 1 << 3;

const HEADER_SIZE_V1: usize = 4 + 2 + 2 + 8;
const HEADER_SIZE_V2: usize = 4 + 2 + 2 + 32;

/// Error returned when encoding, decoding, verifying, or executing an `.mync` bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MvmError(pub String);

impl fmt::Display for MvmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for MvmError {}

/// Metadata header stored at the beginning of a `.mync` bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MvmHeader {
    pub version: u16,
    pub flags: u16,
    pub checksum: u64,
    pub sha256: Option<[u8; 32]>,
    pub app_name: String,
    pub compiler_version: String,
}

/// Options controlling `.mync` bundle encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodeOptions {
    pub release_opt: bool,
    pub compress: bool,
    pub strip_spans: bool,
    pub intern_strings: bool,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self {
            release_opt: false,
            compress: true,
            strip_spans: false,
            intern_strings: true,
        }
    }
}

/// Formats a 32-byte SHA-256 digest as lowercase hexadecimal.
pub fn sha256_hex(digest: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{:02x}", b);
    }
    out
}

/// Decoded portable `.mync` bundle ready for MVM execution or inspection.
#[derive(Debug, Clone)]
pub struct MvmBundle {
    pub header: MvmHeader,
    pub program: TypedProgram,
}

/// Computes the 64-bit FNV-1a checksum over the bundle payload.
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Encodes a verified [`TypedProgram`] into a portable `.mync` v2 binary bundle
/// using default v2 options (zlib compression + string interning).
pub fn encode_bundle(
    program: &TypedProgram,
    app_name: &str,
    compiler_version: &str,
    release_opt: bool,
) -> Result<Vec<u8>, MvmError> {
    encode_bundle_with_options(
        program,
        app_name,
        compiler_version,
        EncodeOptions {
            release_opt,
            ..EncodeOptions::default()
        },
    )
}

/// Encodes a verified [`TypedProgram`] into a portable `.mync` v2 binary bundle
/// with explicit [`EncodeOptions`].
pub fn encode_bundle_with_options(
    program: &TypedProgram,
    app_name: &str,
    compiler_version: &str,
    opts: EncodeOptions,
) -> Result<Vec<u8>, MvmError> {
    if !program.externals.is_empty() {
        return Err(MvmError(
            "cannot build portable .mync bundle for programs with native .mylib imports; \
             .mylib archives are OS-specific and cannot yet be embedded in portable bundles"
                .to_string(),
        ));
    }

    let mut writer = Writer::new(opts.strip_spans, opts.intern_strings);
    writer.write_str(app_name)?;
    writer.write_str(compiler_version)?;
    writer.write_program(program)?;

    let raw_payload = if opts.intern_strings {
        let mut combined = Vec::new();
        let count = u32::try_from(writer.strings.len())
            .map_err(|_| MvmError("string table exceeds u32 max entries".to_string()))?;
        combined.extend_from_slice(&count.to_le_bytes());
        for s in &writer.strings {
            let len = u32::try_from(s.len())
                .map_err(|_| MvmError(format!("string exceeds u32 max length ({} bytes)", s.len())))?;
            combined.extend_from_slice(&len.to_le_bytes());
            combined.extend_from_slice(s.as_bytes());
        }
        combined.extend_from_slice(&writer.buf);
        combined
    } else {
        writer.buf
    };

    let final_payload = if opts.compress {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(&raw_payload)
            .map_err(|e| MvmError(format!("failed to compress .mync bundle: {}", e)))?;
        encoder
            .finish()
            .map_err(|e| MvmError(format!("failed to finalize compressed .mync bundle: {}", e)))?
    } else {
        raw_payload
    };

    let digest: [u8; 32] = Sha256::digest(&final_payload).into();
    let mut flags = 0u16;
    if opts.release_opt {
        flags |= FLAG_RELEASE_OPT;
    }
    if opts.compress {
        flags |= FLAG_COMPRESSED;
    }
    if opts.strip_spans {
        flags |= FLAG_STRIP_SPANS;
    }
    if opts.intern_strings {
        flags |= FLAG_STRING_TABLE;
    }

    let mut out = Vec::with_capacity(HEADER_SIZE_V2 + final_payload.len());
    out.extend_from_slice(&MVM_MAGIC);
    out.extend_from_slice(&MVM_FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&digest);
    out.extend_from_slice(&final_payload);
    Ok(out)
}

/// Decodes and verifies a `.mync` binary bundle (v1 or v2) from raw bytes.
pub fn decode_bundle(bytes: &[u8]) -> Result<MvmBundle, MvmError> {
    if bytes.len() < 8 {
        return Err(MvmError(format!(
            "invalid .mync bundle: expected at least {} header bytes, got {}",
            HEADER_SIZE_V2,
            bytes.len()
        )));
    }
    if bytes[0..4] != MVM_MAGIC {
        return Err(MvmError(
            "invalid .mync bundle: bad magic header (expected 'MYNC')".to_string(),
        ));
    }

    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    let flags = u16::from_le_bytes([bytes[6], bytes[7]]);

    match version {
        MVM_FORMAT_VERSION_V1 => {
            if bytes.len() < HEADER_SIZE_V1 {
                return Err(MvmError(format!(
                    "invalid .mync bundle: expected at least {} header bytes, got {}",
                    HEADER_SIZE_V1,
                    bytes.len()
                )));
            }
            let expected_checksum = u64::from_le_bytes([
                bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14],
                bytes[15],
            ]);
            let payload = &bytes[HEADER_SIZE_V1..];
            let actual_checksum = fnv1a_64(payload);
            if actual_checksum != expected_checksum {
                return Err(MvmError(format!(
                    "corrupted .mync bundle: checksum mismatch (expected 0x{:016x}, got 0x{:016x})",
                    expected_checksum, actual_checksum
                )));
            }

            let mut reader = Reader::new(payload, false, None);
            let app_name = reader.read_str()?;
            let compiler_version = reader.read_str()?;
            let program = reader.read_program()?;
            if !reader.is_empty() {
                return Err(MvmError(format!(
                    "corrupted .mync bundle: {} unexpected trailing byte(s)",
                    reader.remaining()
                )));
            }

            Ok(MvmBundle {
                header: MvmHeader {
                    version,
                    flags,
                    checksum: expected_checksum,
                    sha256: None,
                    app_name,
                    compiler_version,
                },
                program,
            })
        }
        MVM_FORMAT_VERSION => {
            if bytes.len() < HEADER_SIZE_V2 {
                return Err(MvmError(format!(
                    "invalid .mync bundle: expected at least {} header bytes, got {}",
                    HEADER_SIZE_V2,
                    bytes.len()
                )));
            }
            let mut expected_sha256 = [0u8; 32];
            expected_sha256.copy_from_slice(&bytes[8..40]);
            let payload = &bytes[HEADER_SIZE_V2..];
            let actual_sha256: [u8; 32] = Sha256::digest(payload).into();
            if actual_sha256 != expected_sha256 {
                return Err(MvmError(format!(
                    "corrupted .mync bundle: checksum mismatch (expected {}, got {})",
                    sha256_hex(&expected_sha256),
                    sha256_hex(&actual_sha256)
                )));
            }

            let decompressed: Vec<u8>;
            let raw_payload: &[u8] = if (flags & FLAG_COMPRESSED) != 0 {
                let mut decoder = ZlibDecoder::new(payload);
                let mut out = Vec::new();
                decoder.read_to_end(&mut out).map_err(|e| {
                    MvmError(format!("corrupted .mync bundle: decompression failed: {}", e))
                })?;
                decompressed = out;
                &decompressed
            } else {
                payload
            };

            let strip_spans = (flags & FLAG_STRIP_SPANS) != 0;
            let mut reader = Reader::new(raw_payload, strip_spans, None);
            if (flags & FLAG_STRING_TABLE) != 0 {
                let count = reader.read_u32()? as usize;
                if count > reader.remaining() {
                    return Err(MvmError(
                        "corrupted .mync bundle: string table count exceeds remaining payload"
                            .to_string(),
                    ));
                }
                let mut table = Vec::with_capacity(count);
                for _ in 0..count {
                    table.push(reader.read_raw_str()?);
                }
                reader.string_table = Some(table);
            }

            let app_name = reader.read_str()?;
            let compiler_version = reader.read_str()?;
            let program = reader.read_program()?;
            if !reader.is_empty() {
                return Err(MvmError(format!(
                    "corrupted .mync bundle: {} unexpected trailing byte(s)",
                    reader.remaining()
                )));
            }

            let checksum = u64::from_le_bytes([
                expected_sha256[0],
                expected_sha256[1],
                expected_sha256[2],
                expected_sha256[3],
                expected_sha256[4],
                expected_sha256[5],
                expected_sha256[6],
                expected_sha256[7],
            ]);

            Ok(MvmBundle {
                header: MvmHeader {
                    version,
                    flags,
                    checksum,
                    sha256: Some(expected_sha256),
                    app_name,
                    compiler_version,
                },
                program,
            })
        }
        other => Err(MvmError(format!(
            "unsupported .mync format version {} (supported: 1..={})",
            other, MVM_FORMAT_VERSION
        ))),
    }
}

/// Encodes `program` and writes it to `path`, creating parent directories if needed.
pub fn write_bundle_file(
    path: &Path,
    program: &TypedProgram,
    app_name: &str,
    compiler_version: &str,
    release_opt: bool,
) -> Result<usize, MvmError> {
    write_bundle_file_with_options(
        path,
        program,
        app_name,
        compiler_version,
        EncodeOptions {
            release_opt,
            ..EncodeOptions::default()
        },
    )
}

/// Encodes `program` with explicit [`EncodeOptions`] and writes it to `path`.
pub fn write_bundle_file_with_options(
    path: &Path,
    program: &TypedProgram,
    app_name: &str,
    compiler_version: &str,
    opts: EncodeOptions,
) -> Result<usize, MvmError> {
    let bytes = encode_bundle_with_options(program, app_name, compiler_version, opts)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                MvmError(format!(
                    "failed to create output directory '{}': {}",
                    parent.display(),
                    e
                ))
            })?;
        }
    }
    fs::write(path, &bytes)
        .map_err(|e| MvmError(format!("failed to write '{}': {}", path.display(), e)))?;
    Ok(bytes.len())
}

/// Reads and verifies a `.mync` bundle from disk.
pub fn read_bundle_file(path: &Path) -> Result<MvmBundle, MvmError> {
    let bytes = fs::read(path)
        .map_err(|e| MvmError(format!("failed to read '{}': {}", path.display(), e)))?;
    decode_bundle(&bytes)
}

/// Executes a decoded [`MvmBundle`] via Cranelift JIT.
pub fn run_bundle(bundle: &MvmBundle, release_override: Option<bool>) -> Result<i64, MvmError> {
    let opt = release_override.unwrap_or((bundle.header.flags & FLAG_RELEASE_OPT) != 0);
    mayon_codegen_cranelift::jit_run_with_opt(&bundle.program, opt).map_err(MvmError)
}

/// Reads, verifies, and JIT-executes a `.mync` bundle file.
pub fn run_file(path: &Path, release_override: Option<bool>) -> Result<i64, MvmError> {
    let bundle = read_bundle_file(path)?;
    run_bundle(&bundle, release_override)
}

// ---------------------------------------------------------------------------
// Deterministic little-endian binary writer
// ---------------------------------------------------------------------------

struct Writer {
    buf: Vec<u8>,
    strip_spans: bool,
    intern_strings: bool,
    strings: Vec<String>,
    string_map: HashMap<String, u32>,
}

impl Writer {
    fn new(strip_spans: bool, intern_strings: bool) -> Self {
        Self {
            buf: Vec::new(),
            strip_spans,
            intern_strings,
            strings: Vec::new(),
            string_map: HashMap::new(),
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn write_bool(&mut self, v: bool) {
        self.buf.push(if v { 1 } else { 0 });
    }

    fn write_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }

    fn write_str(&mut self, s: &str) -> Result<(), MvmError> {
        if self.intern_strings {
            if let Some(&idx) = self.string_map.get(s) {
                self.write_u32(idx);
                return Ok(());
            }
            let idx = u32::try_from(self.strings.len())
                .map_err(|_| MvmError("string table exceeds u32 max entries".to_string()))?;
            let owned = s.to_string();
            self.string_map.insert(owned.clone(), idx);
            self.strings.push(owned);
            self.write_u32(idx);
            return Ok(());
        }
        let len = u32::try_from(s.len())
            .map_err(|_| MvmError(format!("string exceeds u32 max length ({} bytes)", s.len())))?;
        self.write_u32(len);
        self.buf.extend_from_slice(s.as_bytes());
        Ok(())
    }

    fn write_vec<T, F>(&mut self, items: &[T], mut f: F) -> Result<(), MvmError>
    where
        F: FnMut(&mut Self, &T) -> Result<(), MvmError>,
    {
        self.write_usize(items.len());
        for item in items {
            f(self, item)?;
        }
        Ok(())
    }

    fn write_opt<T, F>(&mut self, opt: Option<&T>, mut f: F) -> Result<(), MvmError>
    where
        F: FnMut(&mut Self, &T) -> Result<(), MvmError>,
    {
        match opt {
            None => self.write_u8(0),
            Some(v) => {
                self.write_u8(1);
                f(self, v)?;
            }
        }
        Ok(())
    }

    fn write_span(&mut self, span: Span) {
        if self.strip_spans {
            return;
        }
        self.write_usize(span.start);
        self.write_usize(span.end);
        self.write_usize(span.line);
        self.write_usize(span.col);
    }

    fn write_ownership(&mut self, own: Ownership) {
        let tag = match own {
            Ownership::Default => 0,
            Ownership::Own => 1,
            Ownership::Ref => 2,
            Ownership::MutRef => 3,
        };
        self.write_u8(tag);
    }

    fn write_unary_op(&mut self, op: UnaryOp) {
        let tag = match op {
            UnaryOp::Neg => 0,
            UnaryOp::Not => 1,
            UnaryOp::BitNot => 2,
        };
        self.write_u8(tag);
    }

    fn write_bin_op(&mut self, op: BinOp) {
        let tag = match op {
            BinOp::Add => 0,
            BinOp::Sub => 1,
            BinOp::Mul => 2,
            BinOp::Div => 3,
            BinOp::Mod => 4,
            BinOp::Eq => 5,
            BinOp::Ne => 6,
            BinOp::Lt => 7,
            BinOp::Le => 8,
            BinOp::Gt => 9,
            BinOp::Ge => 10,
            BinOp::And => 11,
            BinOp::Or => 12,
            BinOp::BitAnd => 13,
            BinOp::BitOr => 14,
            BinOp::BitXor => 15,
            BinOp::Shl => 16,
            BinOp::Shr => 17,
        };
        self.write_u8(tag);
    }

    fn write_ty(&mut self, ty: &Ty) {
        match ty {
            Ty::I64 => self.write_u8(0),
            Ty::F64 => self.write_u8(1),
            Ty::Bool => self.write_u8(2),
            Ty::Str => self.write_u8(3),
            Ty::List(inner) => {
                self.write_u8(4);
                self.write_ty(inner);
            }
            Ty::Dict(k, v) => {
                self.write_u8(5);
                self.write_ty(k);
                self.write_ty(v);
            }
            Ty::Struct(id) => {
                self.write_u8(6);
                self.write_usize(*id);
            }
            Ty::Enum(id) => {
                self.write_u8(7);
                self.write_usize(*id);
            }
            Ty::Option(inner) => {
                self.write_u8(8);
                self.write_ty(inner);
            }
            Ty::Result(ok, err) => {
                self.write_u8(9);
                self.write_ty(ok);
                self.write_ty(err);
            }
            Ty::Task(inner) => {
                self.write_u8(11);
                self.write_ty(inner);
            }
            Ty::Void => self.write_u8(10),
        }
    }

    fn write_param(&mut self, (name, own, ty): &(String, Ownership, Ty)) -> Result<(), MvmError> {
        self.write_str(name)?;
        self.write_ownership(*own);
        self.write_ty(ty);
        Ok(())
    }

    fn write_contract(&mut self, c: &TypedContract) -> Result<(), MvmError> {
        match c {
            TypedContract::Requires(expr, span) => {
                self.write_u8(0);
                self.write_expr(expr)?;
                self.write_span(*span);
            }
            TypedContract::Ensures(expr, span) => {
                self.write_u8(1);
                self.write_expr(expr)?;
                self.write_span(*span);
            }
        }
        Ok(())
    }

    fn write_pattern(&mut self, pat: &TypedPattern) -> Result<(), MvmError> {
        match pat {
            TypedPattern::Wildcard => self.write_u8(0),
            TypedPattern::Int(v) => {
                self.write_u8(1);
                self.write_i64(*v);
            }
            TypedPattern::Bool(v) => {
                self.write_u8(2);
                self.write_bool(*v);
            }
            TypedPattern::Str(s) => {
                self.write_u8(3);
                self.write_str(s)?;
            }
            TypedPattern::Variant { tag, bindings } => {
                self.write_u8(4);
                self.write_usize(*tag);
                self.write_vec(bindings, |w, (name, ty)| {
                    w.write_str(name)?;
                    w.write_ty(ty);
                    Ok(())
                })?;
            }
        }
        Ok(())
    }

    fn write_stmt(&mut self, stmt: &TypedStmt) -> Result<(), MvmError> {
        match stmt {
            TypedStmt::Let {
                name,
                ty,
                value,
                span,
            } => {
                self.write_u8(0);
                self.write_str(name)?;
                self.write_ty(ty);
                self.write_expr(value)?;
                self.write_span(*span);
            }
            TypedStmt::Assign {
                target,
                value,
                span,
            } => {
                self.write_u8(1);
                self.write_str(target)?;
                self.write_expr(value)?;
                self.write_span(*span);
            }
            TypedStmt::FieldAssign {
                target,
                struct_id,
                field_idx,
                value,
                span,
            } => {
                self.write_u8(2);
                self.write_expr(target)?;
                self.write_usize(*struct_id);
                self.write_usize(*field_idx);
                self.write_expr(value)?;
                self.write_span(*span);
            }
            TypedStmt::IndexAssign {
                target,
                index,
                value,
                bounds_checked,
                span,
            } => {
                self.write_u8(3);
                self.write_expr(target)?;
                self.write_expr(index)?;
                self.write_expr(value)?;
                self.write_bool(*bounds_checked);
                self.write_span(*span);
            }
            TypedStmt::Break(label, span) => {
                self.write_u8(4);
                self.write_opt(label.as_ref(), |w, s| w.write_str(s))?;
                self.write_span(*span);
            }
            TypedStmt::Continue(label, span) => {
                self.write_u8(5);
                self.write_opt(label.as_ref(), |w, s| w.write_str(s))?;
                self.write_span(*span);
            }
            TypedStmt::Return { value, span } => {
                self.write_u8(6);
                self.write_opt(value.as_ref(), Self::write_expr)?;
                self.write_span(*span);
            }
            TypedStmt::If {
                cond,
                then_body,
                else_body,
                span,
            } => {
                self.write_u8(7);
                self.write_expr(cond)?;
                self.write_vec(then_body, Self::write_stmt)?;
                self.write_vec(else_body, Self::write_stmt)?;
                self.write_span(*span);
            }
            TypedStmt::While {
                label,
                cond,
                body,
                span,
            } => {
                self.write_u8(8);
                self.write_opt(label.as_ref(), |w, s| w.write_str(s))?;
                self.write_expr(cond)?;
                self.write_vec(body, Self::write_stmt)?;
                self.write_span(*span);
            }
            TypedStmt::Match {
                scrutinee,
                arms,
                span,
            } => {
                self.write_u8(9);
                self.write_expr(scrutinee)?;
                self.write_vec(arms, |w, arm| {
                    w.write_pattern(&arm.pattern)?;
                    w.write_vec(&arm.body, Self::write_stmt)?;
                    w.write_span(arm.span);
                    Ok(())
                })?;
                self.write_span(*span);
            }
            TypedStmt::ExprStmt { expr, span } => {
                self.write_u8(10);
                self.write_expr(expr)?;
                self.write_span(*span);
            }
        }
        Ok(())
    }

    fn write_expr(&mut self, expr: &TypedExpr) -> Result<(), MvmError> {
        match &expr.kind {
            TypedExprKind::Int(v) => {
                self.write_u8(0);
                self.write_i64(*v);
            }
            TypedExprKind::Float(v) => {
                self.write_u8(1);
                self.write_f64(*v);
            }
            TypedExprKind::Bool(v) => {
                self.write_u8(2);
                self.write_bool(*v);
            }
            TypedExprKind::Str(s) => {
                self.write_u8(3);
                self.write_str(s)?;
            }
            TypedExprKind::Var(v) => {
                self.write_u8(4);
                self.write_str(v)?;
            }
            TypedExprKind::ListLit(elems) => {
                self.write_u8(5);
                self.write_vec(elems, Self::write_expr)?;
            }
            TypedExprKind::Index {
                target,
                index,
                bounds_checked,
            } => {
                self.write_u8(6);
                self.write_expr(target)?;
                self.write_expr(index)?;
                self.write_bool(*bounds_checked);
            }
            TypedExprKind::MethodCall {
                target,
                method,
                args,
            } => {
                self.write_u8(7);
                self.write_expr(target)?;
                self.write_str(method)?;
                self.write_vec(args, Self::write_expr)?;
            }
            TypedExprKind::StructInit { struct_id, args } => {
                self.write_u8(8);
                self.write_usize(*struct_id);
                self.write_vec(args, Self::write_expr)?;
            }
            TypedExprKind::EnumInit { tag, args } => {
                self.write_u8(9);
                self.write_usize(*tag);
                self.write_vec(args, Self::write_expr)?;
            }
            TypedExprKind::FieldAccess {
                target,
                struct_id,
                field_idx,
            } => {
                self.write_u8(10);
                self.write_expr(target)?;
                self.write_usize(*struct_id);
                self.write_usize(*field_idx);
            }
            TypedExprKind::Unary { op, expr: inner } => {
                self.write_u8(11);
                self.write_unary_op(*op);
                self.write_expr(inner)?;
            }
            TypedExprKind::Binary { op, lhs, rhs } => {
                self.write_u8(12);
                self.write_bin_op(*op);
                self.write_expr(lhs)?;
                self.write_expr(rhs)?;
            }
            TypedExprKind::Call { callee, args } => {
                self.write_u8(13);
                self.write_str(callee)?;
                self.write_vec(args, Self::write_expr)?;
            }
            TypedExprKind::Try { expr: inner } => {
                self.write_u8(14);
                self.write_expr(inner)?;
            }
            TypedExprKind::FuncAddr(name) => {
                self.write_u8(15);
                self.write_str(name)?;
            }
            TypedExprKind::AsyncCall { callee, args } => {
                self.write_u8(16);
                self.write_str(callee)?;
                self.write_vec(args, Self::write_expr)?;
            }
            TypedExprKind::Await(inner) => {
                self.write_u8(17);
                self.write_expr(inner)?;
            }
            TypedExprKind::DictLit(entries) => {
                self.write_u8(18);
                self.write_vec(entries, |w, (k, v)| {
                    w.write_expr(k)?;
                    w.write_expr(v)?;
                    Ok(())
                })?;
            }
        }
        self.write_ty(&expr.ty);
        self.write_span(expr.span);
        Ok(())
    }

    fn write_program(&mut self, program: &TypedProgram) -> Result<(), MvmError> {
        self.write_vec(&program.structs, |w, s| {
            w.write_str(&s.name)?;
            w.write_vec(&s.fields, |fw, (fname, fty)| {
                fw.write_str(fname)?;
                fw.write_ty(fty);
                Ok(())
            })
        })?;
        self.write_vec(&program.enums, |w, e| {
            w.write_str(&e.name)?;
            w.write_vec(&e.variants, |vw, (vname, vtys)| {
                vw.write_str(vname)?;
                vw.write_vec(vtys, |tw, ty| {
                    tw.write_ty(ty);
                    Ok(())
                })
            })
        })?;
        self.write_vec(&program.functions, |w, f| {
            w.write_bool(f.exported);
            w.write_bool(f.is_async);
            w.write_str(&f.name)?;
            w.write_vec(&f.params, Self::write_param)?;
            w.write_ty(&f.ret_type);
            w.write_vec(&f.contracts, Self::write_contract)?;
            w.write_vec(&f.body, Self::write_stmt)?;
            w.write_span(f.span);
            Ok(())
        })?;
        self.write_vec(&program.externals, |w, ext| {
            w.write_str(&ext.name)?;
            w.write_vec(&ext.params, Self::write_param)?;
            w.write_ty(&ext.ret_type);
            w.write_vec(&ext.contracts, Self::write_contract)
        })?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Deterministic little-endian binary reader
// ---------------------------------------------------------------------------

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
    strip_spans: bool,
    string_table: Option<Vec<String>>,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8], strip_spans: bool, string_table: Option<Vec<String>>) -> Self {
        Self {
            bytes,
            pos: 0,
            strip_spans,
            string_table,
        }
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], MvmError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| MvmError("corrupted .mync bundle: offset overflow".to_string()))?;
        if end > self.bytes.len() {
            return Err(MvmError(
                "corrupted .mync bundle: unexpected end of payload".to_string(),
            ));
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, MvmError> {
        Ok(self.take(1)?[0])
    }

    fn read_bool(&mut self) -> Result<bool, MvmError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(MvmError(format!(
                "corrupted .mync bundle: invalid bool tag {}",
                other
            ))),
        }
    }

    fn read_u32(&mut self) -> Result<u32, MvmError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, MvmError> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_i64(&mut self) -> Result<i64, MvmError> {
        let b = self.take(8)?;
        Ok(i64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_f64(&mut self) -> Result<f64, MvmError> {
        let b = self.take(8)?;
        Ok(f64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_usize(&mut self) -> Result<usize, MvmError> {
        let v = self.read_u64()?;
        usize::try_from(v).map_err(|_| {
            MvmError(format!(
                "bundle value {} exceeds host pointer width",
                v
            ))
        })
    }

    fn read_raw_str(&mut self) -> Result<String, MvmError> {
        let len = self.read_u32()? as usize;
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(|s| s.to_string())
            .map_err(|e| MvmError(format!("corrupted .mync bundle: invalid UTF-8 string: {}", e)))
    }

    fn read_str(&mut self) -> Result<String, MvmError> {
        if self.string_table.is_some() {
            let idx = self.read_u32()? as usize;
            let table = self.string_table.as_ref().unwrap();
            return table.get(idx).cloned().ok_or_else(|| {
                MvmError(format!(
                    "corrupted .mync bundle: string table index {} out of bounds ({})",
                    idx,
                    table.len()
                ))
            });
        }
        self.read_raw_str()
    }

    fn read_vec<T, F>(&mut self, mut f: F) -> Result<Vec<T>, MvmError>
    where
        F: FnMut(&mut Self) -> Result<T, MvmError>,
    {
        let len = self.read_usize()?;
        if len > self.remaining() {
            return Err(MvmError(
                "corrupted .mync bundle: vector length exceeds remaining payload".to_string(),
            ));
        }
        let mut items = Vec::with_capacity(len);
        for _ in 0..len {
            items.push(f(self)?);
        }
        Ok(items)
    }

    fn read_opt<T, F>(&mut self, mut f: F) -> Result<Option<T>, MvmError>
    where
        F: FnMut(&mut Self) -> Result<T, MvmError>,
    {
        match self.read_u8()? {
            0 => Ok(None),
            1 => Ok(Some(f(self)?)),
            other => Err(MvmError(format!(
                "corrupted .mync bundle: invalid option tag {}",
                other
            ))),
        }
    }

    fn read_span(&mut self) -> Result<Span, MvmError> {
        if self.strip_spans {
            return Ok(Span::new(0, 0, 0, 0));
        }
        Ok(Span::new(
            self.read_usize()?,
            self.read_usize()?,
            self.read_usize()?,
            self.read_usize()?,
        ))
    }

    fn read_ownership(&mut self) -> Result<Ownership, MvmError> {
        match self.read_u8()? {
            0 => Ok(Ownership::Default),
            1 => Ok(Ownership::Own),
            2 => Ok(Ownership::Ref),
            3 => Ok(Ownership::MutRef),
            other => Err(MvmError(format!(
                "corrupted .mync bundle: invalid ownership tag {}",
                other
            ))),
        }
    }

    fn read_unary_op(&mut self) -> Result<UnaryOp, MvmError> {
        match self.read_u8()? {
            0 => Ok(UnaryOp::Neg),
            1 => Ok(UnaryOp::Not),
            2 => Ok(UnaryOp::BitNot),
            other => Err(MvmError(format!(
                "corrupted .mync bundle: invalid unary op tag {}",
                other
            ))),
        }
    }

    fn read_bin_op(&mut self) -> Result<BinOp, MvmError> {
        match self.read_u8()? {
            0 => Ok(BinOp::Add),
            1 => Ok(BinOp::Sub),
            2 => Ok(BinOp::Mul),
            3 => Ok(BinOp::Div),
            4 => Ok(BinOp::Mod),
            5 => Ok(BinOp::Eq),
            6 => Ok(BinOp::Ne),
            7 => Ok(BinOp::Lt),
            8 => Ok(BinOp::Le),
            9 => Ok(BinOp::Gt),
            10 => Ok(BinOp::Ge),
            11 => Ok(BinOp::And),
            12 => Ok(BinOp::Or),
            13 => Ok(BinOp::BitAnd),
            14 => Ok(BinOp::BitOr),
            15 => Ok(BinOp::BitXor),
            16 => Ok(BinOp::Shl),
            17 => Ok(BinOp::Shr),
            other => Err(MvmError(format!(
                "corrupted .mync bundle: invalid binary op tag {}",
                other
            ))),
        }
    }

    fn read_ty(&mut self) -> Result<Ty, MvmError> {
        match self.read_u8()? {
            0 => Ok(Ty::I64),
            1 => Ok(Ty::F64),
            2 => Ok(Ty::Bool),
            3 => Ok(Ty::Str),
            4 => Ok(Ty::List(Box::new(self.read_ty()?))),
            5 => Ok(Ty::Dict(
                Box::new(self.read_ty()?),
                Box::new(self.read_ty()?),
            )),
            6 => Ok(Ty::Struct(self.read_usize()?)),
            7 => Ok(Ty::Enum(self.read_usize()?)),
            8 => Ok(Ty::Option(Box::new(self.read_ty()?))),
            9 => Ok(Ty::Result(
                Box::new(self.read_ty()?),
                Box::new(self.read_ty()?),
            )),
            10 => Ok(Ty::Void),
            11 => Ok(Ty::Task(Box::new(self.read_ty()?))),
            other => Err(MvmError(format!(
                "corrupted .mync bundle: invalid type tag {}",
                other
            ))),
        }
    }

    fn read_param(&mut self) -> Result<(String, Ownership, Ty), MvmError> {
        let name = self.read_str()?;
        let own = self.read_ownership()?;
        let ty = self.read_ty()?;
        Ok((name, own, ty))
    }

    fn read_contract(&mut self) -> Result<TypedContract, MvmError> {
        match self.read_u8()? {
            0 => {
                let expr = self.read_expr()?;
                let span = self.read_span()?;
                Ok(TypedContract::Requires(expr, span))
            }
            1 => {
                let expr = self.read_expr()?;
                let span = self.read_span()?;
                Ok(TypedContract::Ensures(expr, span))
            }
            other => Err(MvmError(format!(
                "corrupted .mync bundle: invalid contract tag {}",
                other
            ))),
        }
    }

    fn read_pattern(&mut self) -> Result<TypedPattern, MvmError> {
        match self.read_u8()? {
            0 => Ok(TypedPattern::Wildcard),
            1 => Ok(TypedPattern::Int(self.read_i64()?)),
            2 => Ok(TypedPattern::Bool(self.read_bool()?)),
            3 => Ok(TypedPattern::Str(self.read_str()?)),
            4 => {
                let tag = self.read_usize()?;
                let bindings = self.read_vec(|r| {
                    let name = r.read_str()?;
                    let ty = r.read_ty()?;
                    Ok((name, ty))
                })?;
                Ok(TypedPattern::Variant { tag, bindings })
            }
            other => Err(MvmError(format!(
                "corrupted .mync bundle: invalid pattern tag {}",
                other
            ))),
        }
    }

    fn read_stmt(&mut self) -> Result<TypedStmt, MvmError> {
        match self.read_u8()? {
            0 => Ok(TypedStmt::Let {
                name: self.read_str()?,
                ty: self.read_ty()?,
                value: self.read_expr()?,
                span: self.read_span()?,
            }),
            1 => Ok(TypedStmt::Assign {
                target: self.read_str()?,
                value: self.read_expr()?,
                span: self.read_span()?,
            }),
            2 => Ok(TypedStmt::FieldAssign {
                target: self.read_expr()?,
                struct_id: self.read_usize()?,
                field_idx: self.read_usize()?,
                value: self.read_expr()?,
                span: self.read_span()?,
            }),
            3 => Ok(TypedStmt::IndexAssign {
                target: self.read_expr()?,
                index: self.read_expr()?,
                value: self.read_expr()?,
                bounds_checked: self.read_bool()?,
                span: self.read_span()?,
            }),
            4 => Ok(TypedStmt::Break(
                self.read_opt(Self::read_str)?,
                self.read_span()?,
            )),
            5 => Ok(TypedStmt::Continue(
                self.read_opt(Self::read_str)?,
                self.read_span()?,
            )),
            6 => Ok(TypedStmt::Return {
                value: self.read_opt(Self::read_expr)?,
                span: self.read_span()?,
            }),
            7 => Ok(TypedStmt::If {
                cond: self.read_expr()?,
                then_body: self.read_vec(Self::read_stmt)?,
                else_body: self.read_vec(Self::read_stmt)?,
                span: self.read_span()?,
            }),
            8 => Ok(TypedStmt::While {
                label: self.read_opt(Self::read_str)?,
                cond: self.read_expr()?,
                body: self.read_vec(Self::read_stmt)?,
                span: self.read_span()?,
            }),
            9 => Ok(TypedStmt::Match {
                scrutinee: self.read_expr()?,
                arms: self.read_vec(|r| {
                    Ok(TypedMatchArm {
                        pattern: r.read_pattern()?,
                        body: r.read_vec(Self::read_stmt)?,
                        span: r.read_span()?,
                    })
                })?,
                span: self.read_span()?,
            }),
            10 => Ok(TypedStmt::ExprStmt {
                expr: self.read_expr()?,
                span: self.read_span()?,
            }),
            other => Err(MvmError(format!(
                "corrupted .mync bundle: invalid statement tag {}",
                other
            ))),
        }
    }

    fn read_expr(&mut self) -> Result<TypedExpr, MvmError> {
        let kind = match self.read_u8()? {
            0 => TypedExprKind::Int(self.read_i64()?),
            1 => TypedExprKind::Float(self.read_f64()?),
            2 => TypedExprKind::Bool(self.read_bool()?),
            3 => TypedExprKind::Str(self.read_str()?),
            4 => TypedExprKind::Var(self.read_str()?),
            5 => TypedExprKind::ListLit(self.read_vec(Self::read_expr)?),
            6 => TypedExprKind::Index {
                target: Box::new(self.read_expr()?),
                index: Box::new(self.read_expr()?),
                bounds_checked: self.read_bool()?,
            },
            7 => TypedExprKind::MethodCall {
                target: Box::new(self.read_expr()?),
                method: self.read_str()?,
                args: self.read_vec(Self::read_expr)?,
            },
            8 => TypedExprKind::StructInit {
                struct_id: self.read_usize()?,
                args: self.read_vec(Self::read_expr)?,
            },
            9 => TypedExprKind::EnumInit {
                tag: self.read_usize()?,
                args: self.read_vec(Self::read_expr)?,
            },
            10 => TypedExprKind::FieldAccess {
                target: Box::new(self.read_expr()?),
                struct_id: self.read_usize()?,
                field_idx: self.read_usize()?,
            },
            11 => TypedExprKind::Unary {
                op: self.read_unary_op()?,
                expr: Box::new(self.read_expr()?),
            },
            12 => TypedExprKind::Binary {
                op: self.read_bin_op()?,
                lhs: Box::new(self.read_expr()?),
                rhs: Box::new(self.read_expr()?),
            },
            13 => TypedExprKind::Call {
                callee: self.read_str()?,
                args: self.read_vec(Self::read_expr)?,
            },
            14 => TypedExprKind::Try {
                expr: Box::new(self.read_expr()?),
            },
            15 => TypedExprKind::FuncAddr(self.read_str()?),
            16 => TypedExprKind::AsyncCall {
                callee: self.read_str()?,
                args: self.read_vec(Self::read_expr)?,
            },
            17 => TypedExprKind::Await(Box::new(self.read_expr()?)),
            18 => TypedExprKind::DictLit(self.read_vec(|r| {
                let k = r.read_expr()?;
                let v = r.read_expr()?;
                Ok((k, v))
            })?),
            other => {
                return Err(MvmError(format!(
                    "corrupted .mync bundle: invalid expression tag {}",
                    other
                )))
            }
        };
        let ty = self.read_ty()?;
        let span = self.read_span()?;
        Ok(TypedExpr { kind, ty, span })
    }

    fn read_program(&mut self) -> Result<TypedProgram, MvmError> {
        let structs = self.read_vec(|r| {
            let name = r.read_str()?;
            let fields = r.read_vec(|fr| {
                let fname = fr.read_str()?;
                let fty = fr.read_ty()?;
                Ok((fname, fty))
            })?;
            Ok(TypedStruct { name, fields })
        })?;

        let enums = self.read_vec(|r| {
            let name = r.read_str()?;
            let variants = r.read_vec(|vr| {
                let vname = vr.read_str()?;
                let vtys = vr.read_vec(Self::read_ty)?;
                Ok((vname, vtys))
            })?;
            Ok(TypedEnum { name, variants })
        })?;

        let functions = self.read_vec(|r| {
            let exported = r.read_bool()?;
            let is_async = r.read_bool()?;
            let name = r.read_str()?;
            let params = r.read_vec(Self::read_param)?;
            let ret_type = r.read_ty()?;
            let contracts = r.read_vec(Self::read_contract)?;
            let body = r.read_vec(Self::read_stmt)?;
            let span = r.read_span()?;
            Ok(TypedFn {
                exported,
                is_async,
                name,
                params,
                ret_type,
                contracts,
                body,
                span,
            })
        })?;

        let externals = self.read_vec(|r| {
            let name = r.read_str()?;
            let params = r.read_vec(Self::read_param)?;
            let ret_type = r.read_ty()?;
            let contracts = r.read_vec(Self::read_contract)?;
            Ok(ExternalFn {
                name,
                params,
                ret_type,
                contracts,
            })
        })?;

        Ok(TypedProgram {
            structs,
            enums,
            functions,
            externals,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mayon_borrowck::{check_borrows, BorrowMode};
    use mayon_hir::lower;
    use mayon_lexer::tokenize;
    use mayon_parser::parse;
    use mayon_typeck::check;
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

    #[test]
    fn test_mvm_roundtrip_execution() {
        let src = r#"
struct Point:
    x: int
    y: int

enum Action:
    Move(int, int)
    Stay

def safe_div(a: int, b: int) -> Result[int, str]:
    requires b != 0
    return Ok(a / b)

def compute(x: int) -> Result[int, str]:
    let d: int = safe_div(x, 2)?
    return Ok(d + 5)

def main() -> int:
    let p: Point = Point(3, 4)
    let act: Action = Action.Move(p.x, p.y)
    let mut acc: int = 0
    match act:
        case Action.Move(dx, dy):
            acc = dx * dx + dy * dy
        case Action.Stay:
            acc = 0
    let nums: List[int] = [10, 20, 30]
    for i in 0..nums.len():
        acc += nums[i]
    let f: float = 2.5
    if f > 2.0:
        acc += 1
    let label: str = "ok"
    if label == "ok":
        acc += 2
    let mut bonus: int = 0
    match compute(8):
        case Ok(v):
            bonus = v
        case Err(_):
            bonus = 0
    return acc + bonus
"#;
        let program = compile_src(src);
        let bytes = encode_bundle(&program, "roundtrip_app", "0.2.0", true).unwrap();
        let bundle = decode_bundle(&bytes).unwrap();

        assert_eq!(bundle.header.version, MVM_FORMAT_VERSION);
        assert_eq!(
            bundle.header.flags,
            FLAG_RELEASE_OPT | FLAG_COMPRESSED | FLAG_STRING_TABLE
        );
        assert!(bundle.header.sha256.is_some());
        assert_eq!(bundle.header.app_name, "roundtrip_app");
        assert_eq!(bundle.header.compiler_version, "0.2.0");

        let ret = run_bundle(&bundle, None).unwrap();
        // 3*3 + 4*4 = 25; + (10+20+30) = 85; + 1 + 2 = 88; + (8/2 + 5 = 9) = 97
        assert_eq!(ret, 97);
    }

    #[test]
    fn test_mvm_rejects_bad_magic() {
        let mut bytes = encode_bundle(&compile_src("def main() -> int:\n    return 1\n"), "a", "0.2.0", false).unwrap();
        bytes[0] = b'X';
        let err = decode_bundle(&bytes).unwrap_err();
        assert!(err.0.contains("bad magic"));
    }

    #[test]
    fn test_mvm_rejects_unsupported_version() {
        let mut bytes = encode_bundle(&compile_src("def main() -> int:\n    return 1\n"), "a", "0.2.0", false).unwrap();
        bytes[4] = 99;
        let err = decode_bundle(&bytes).unwrap_err();
        assert!(err.0.contains("unsupported .mync format version"));
    }

    #[test]
    fn test_mvm_rejects_checksum_mismatch() {
        let mut bytes = encode_bundle(&compile_src("def main() -> int:\n    return 1\n"), "a", "0.2.0", false).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        let err = decode_bundle(&bytes).unwrap_err();
        assert!(err.0.contains("checksum mismatch"));
    }

    #[test]
    fn test_mvm_rejects_truncated_bundle() {
        let bytes = encode_bundle(&compile_src("def main() -> int:\n    return 1\n"), "a", "0.2.0", false).unwrap();
        let err = decode_bundle(&bytes[..8]).unwrap_err();
        assert!(err.0.contains("expected at least"));
    }

    #[test]
    fn test_mvm_rejects_trailing_bytes() {
        let opts = EncodeOptions {
            release_opt: false,
            compress: false,
            strip_spans: false,
            intern_strings: true,
        };
        let mut bytes = encode_bundle_with_options(
            &compile_src("def main() -> int:\n    return 1\n"),
            "a",
            "0.3.0",
            opts,
        )
        .unwrap();
        bytes.push(0xAA);
        let digest: [u8; 32] = Sha256::digest(&bytes[HEADER_SIZE_V2..]).into();
        bytes[8..40].copy_from_slice(&digest);
        let err = decode_bundle(&bytes).unwrap_err();
        assert!(err.0.contains("trailing byte"));
    }

    #[test]
    fn test_mvm_v2_strip_spans_and_uncompressed() {
        let program = compile_src("def add(a: int, b: int) -> int:\n    return a + b\n\ndef main() -> int:\n    return add(19, 23)\n");
        let opts = EncodeOptions {
            release_opt: true,
            compress: false,
            strip_spans: true,
            intern_strings: true,
        };
        let bytes = encode_bundle_with_options(&program, "stripped", "0.3.0", opts).unwrap();
        let bundle = decode_bundle(&bytes).unwrap();
        assert_eq!(bundle.header.version, MVM_FORMAT_VERSION);
        assert_ne!(bundle.header.flags & FLAG_STRIP_SPANS, 0);
        assert_eq!(bundle.header.flags & FLAG_COMPRESSED, 0);
        assert_eq!(run_bundle(&bundle, None).unwrap(), 42);
    }

    #[test]
    fn test_mvm_v2_compression_and_interning_reduces_size() {
        let mut src = String::new();
        for i in 0..20 {
            src.push_str(&format!(
                "def helper_{i}(x: int) -> int:\n    let acc: int = x + {i}\n    return acc * 2\n\n"
            ));
        }
        src.push_str("def main() -> int:\n    return helper_0(5) + helper_19(1)\n");
        let program = compile_src(&src);

        let raw = encode_bundle_with_options(
            &program,
            "size_test",
            "0.3.0",
            EncodeOptions {
                release_opt: true,
                compress: false,
                strip_spans: false,
                intern_strings: false,
            },
        )
        .unwrap();
        let v2_default = encode_bundle(&program, "size_test", "0.3.0", true).unwrap();
        let v2_stripped = encode_bundle_with_options(
            &program,
            "size_test",
            "0.3.0",
            EncodeOptions {
                release_opt: true,
                compress: true,
                strip_spans: true,
                intern_strings: true,
            },
        )
        .unwrap();

        assert!(v2_default.len() < raw.len());
        assert!(v2_stripped.len() <= v2_default.len());
        assert_eq!(run_bundle(&decode_bundle(&v2_stripped).unwrap(), None).unwrap(), 50);
    }

    #[test]
    fn test_mvm_v1_backward_compatibility() {
        let program = compile_src("def main() -> int:\n    return 77\n");
        let mut writer = Writer::new(false, false);
        writer.write_str("legacy_app").unwrap();
        writer.write_str("0.2.0").unwrap();
        writer.write_program(&program).unwrap();

        let checksum = fnv1a_64(&writer.buf);
        let mut v1_bytes = Vec::with_capacity(HEADER_SIZE_V1 + writer.buf.len());
        v1_bytes.extend_from_slice(&MVM_MAGIC);
        v1_bytes.extend_from_slice(&MVM_FORMAT_VERSION_V1.to_le_bytes());
        v1_bytes.extend_from_slice(&FLAG_RELEASE_OPT.to_le_bytes());
        v1_bytes.extend_from_slice(&checksum.to_le_bytes());
        v1_bytes.extend_from_slice(&writer.buf);

        let bundle = decode_bundle(&v1_bytes).unwrap();
        assert_eq!(bundle.header.version, 1);
        assert!(bundle.header.sha256.is_none());
        assert_eq!(bundle.header.app_name, "legacy_app");
        assert_eq!(run_bundle(&bundle, None).unwrap(), 77);
    }

    #[test]
    fn test_mvm_rejects_externals() {
        let mut prog = compile_src("def main() -> int:\n    return 1\n");
        prog.externals.push(ExternalFn {
            name: "ext_fn".to_string(),
            params: vec![],
            ret_type: Ty::I64,
            contracts: vec![],
        });
        let err = encode_bundle(&prog, "ext_app", "0.2.0", true).unwrap_err();
        assert!(err.0.contains(".mylib"));
    }

    #[test]
    fn test_mvm_bitwise_ops_roundtrip() {
        let src = "\
def main() -> int:
    let x: int = (5 << 3) | 6
    let y: int = (x ^ 15) & 63
    let z: int = (y >> 1) + ((~0) & 3)
    print(z)
    return z
";
        // x = 46, y = 33, z = 16 + 3 = 19
        let program = compile_src(src);
        let bytes = encode_bundle(&program, "bit_app", "0.3.0", true).unwrap();
        let bundle = decode_bundle(&bytes).unwrap();
        assert_eq!(run_bundle(&bundle, None).unwrap(), 19);
    }

    #[test]
    fn test_mvm_fstrings_and_dict_literals_roundtrip() {
        let src = "\
def main() -> int:
    let d: Dict[str, int] = {\"x\": 12, \"y\": 30}
    let label: str = f\"val={d.get(\\\"x\\\") + d.get(\\\"y\\\")}\"
    if label == \"val=42\":
        return d.len() + 40
    return 0
";
        let program = compile_src(src);
        let bytes = encode_bundle(&program, "fstr_dict_app", "0.3.0", true).unwrap();
        let bundle = decode_bundle(&bytes).unwrap();
        assert_eq!(run_bundle(&bundle, None).unwrap(), 42);
    }
}
