//! Mayon Virtual Machine (MVM) portable `.mync` bundle codec and JIT execution engine.

use std::fmt;
use std::fs;
use std::path::Path;

use mayon_lexer::Span;
use mayon_parser::{BinOp, Ownership, UnaryOp};
use mayon_typeck::{
    ExternalFn, Ty, TypedContract, TypedEnum, TypedExpr, TypedExprKind, TypedFn, TypedMatchArm,
    TypedPattern, TypedProgram, TypedStmt, TypedStruct,
};

/// Magic header bytes identifying a portable Mayon bytecode/IR bundle (`.mync`).
pub const MVM_MAGIC: [u8; 4] = *b"MYNC";

/// Current `.mync` binary format version.
pub const MVM_FORMAT_VERSION: u16 = 1;

/// Flag bit indicating the bundle should run with release-level JIT optimizations by default.
pub const FLAG_RELEASE_OPT: u16 = 1 << 0;

const HEADER_SIZE: usize = 4 + 2 + 2 + 8;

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
    pub app_name: String,
    pub compiler_version: String,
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

/// Encodes a verified [`TypedProgram`] into a portable `.mync` binary bundle.
pub fn encode_bundle(
    program: &TypedProgram,
    app_name: &str,
    compiler_version: &str,
    release_opt: bool,
) -> Result<Vec<u8>, MvmError> {
    if !program.externals.is_empty() {
        return Err(MvmError(
            "cannot build portable .mync bundle for programs with native .mylib imports; \
             .mylib archives are OS-specific and cannot yet be embedded in portable bundles"
                .to_string(),
        ));
    }

    let mut payload = Vec::new();
    write_str(&mut payload, app_name)?;
    write_str(&mut payload, compiler_version)?;
    write_program(&mut payload, program)?;

    let checksum = fnv1a_64(&payload);
    let flags = if release_opt { FLAG_RELEASE_OPT } else { 0 };

    let mut out = Vec::with_capacity(HEADER_SIZE + payload.len());
    out.extend_from_slice(&MVM_MAGIC);
    out.extend_from_slice(&MVM_FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&checksum.to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decodes and verifies a `.mync` binary bundle from raw bytes.
pub fn decode_bundle(bytes: &[u8]) -> Result<MvmBundle, MvmError> {
    if bytes.len() < HEADER_SIZE {
        return Err(MvmError(format!(
            "invalid .mync bundle: expected at least {} header bytes, got {}",
            HEADER_SIZE,
            bytes.len()
        )));
    }
    if bytes[0..4] != MVM_MAGIC {
        return Err(MvmError(
            "invalid .mync bundle: bad magic header (expected 'MYNC')".to_string(),
        ));
    }

    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != MVM_FORMAT_VERSION {
        return Err(MvmError(format!(
            "unsupported .mync format version {} (supported: {})",
            version, MVM_FORMAT_VERSION
        )));
    }

    let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
    let expected_checksum = u64::from_le_bytes([
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15],
    ]);

    let payload = &bytes[HEADER_SIZE..];
    let actual_checksum = fnv1a_64(payload);
    if actual_checksum != expected_checksum {
        return Err(MvmError(format!(
            "corrupted .mync bundle: checksum mismatch (expected 0x{:016x}, got 0x{:016x})",
            expected_checksum, actual_checksum
        )));
    }

    let mut reader = Reader::new(payload);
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
            app_name,
            compiler_version,
        },
        program,
    })
}

/// Encodes `program` and writes it to `path`, creating parent directories if needed.
pub fn write_bundle_file(
    path: &Path,
    program: &TypedProgram,
    app_name: &str,
    compiler_version: &str,
    release_opt: bool,
) -> Result<usize, MvmError> {
    let bytes = encode_bundle(program, app_name, compiler_version, release_opt)?;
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

fn write_u8(buf: &mut Vec<u8>, v: u8) {
    buf.push(v);
}

fn write_bool(buf: &mut Vec<u8>, v: bool) {
    buf.push(if v { 1 } else { 0 });
}

fn write_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn write_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn write_i64(buf: &mut Vec<u8>, v: i64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn write_f64(buf: &mut Vec<u8>, v: f64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn write_usize(buf: &mut Vec<u8>, v: usize) {
    write_u64(buf, v as u64);
}

fn write_str(buf: &mut Vec<u8>, s: &str) -> Result<(), MvmError> {
    let len = u32::try_from(s.len())
        .map_err(|_| MvmError(format!("string exceeds u32 max length ({} bytes)", s.len())))?;
    write_u32(buf, len);
    buf.extend_from_slice(s.as_bytes());
    Ok(())
}

fn write_vec<T, F>(buf: &mut Vec<u8>, items: &[T], mut f: F) -> Result<(), MvmError>
where
    F: FnMut(&mut Vec<u8>, &T) -> Result<(), MvmError>,
{
    write_usize(buf, items.len());
    for item in items {
        f(buf, item)?;
    }
    Ok(())
}

fn write_opt<T, F>(buf: &mut Vec<u8>, opt: Option<&T>, mut f: F) -> Result<(), MvmError>
where
    F: FnMut(&mut Vec<u8>, &T) -> Result<(), MvmError>,
{
    match opt {
        None => write_u8(buf, 0),
        Some(v) => {
            write_u8(buf, 1);
            f(buf, v)?;
        }
    }
    Ok(())
}

fn write_span(buf: &mut Vec<u8>, span: Span) {
    write_usize(buf, span.start);
    write_usize(buf, span.end);
    write_usize(buf, span.line);
    write_usize(buf, span.col);
}

fn write_ownership(buf: &mut Vec<u8>, own: Ownership) {
    let tag = match own {
        Ownership::Default => 0,
        Ownership::Own => 1,
        Ownership::Ref => 2,
        Ownership::MutRef => 3,
    };
    write_u8(buf, tag);
}

fn write_unary_op(buf: &mut Vec<u8>, op: UnaryOp) {
    let tag = match op {
        UnaryOp::Neg => 0,
        UnaryOp::Not => 1,
    };
    write_u8(buf, tag);
}

fn write_bin_op(buf: &mut Vec<u8>, op: BinOp) {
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
    };
    write_u8(buf, tag);
}

fn write_ty(buf: &mut Vec<u8>, ty: &Ty) {
    match ty {
        Ty::I64 => write_u8(buf, 0),
        Ty::F64 => write_u8(buf, 1),
        Ty::Bool => write_u8(buf, 2),
        Ty::Str => write_u8(buf, 3),
        Ty::List(inner) => {
            write_u8(buf, 4);
            write_ty(buf, inner);
        }
        Ty::Dict(k, v) => {
            write_u8(buf, 5);
            write_ty(buf, k);
            write_ty(buf, v);
        }
        Ty::Struct(id) => {
            write_u8(buf, 6);
            write_usize(buf, *id);
        }
        Ty::Enum(id) => {
            write_u8(buf, 7);
            write_usize(buf, *id);
        }
        Ty::Option(inner) => {
            write_u8(buf, 8);
            write_ty(buf, inner);
        }
        Ty::Result(ok, err) => {
            write_u8(buf, 9);
            write_ty(buf, ok);
            write_ty(buf, err);
        }
        Ty::Task(inner) => {
            write_u8(buf, 11);
            write_ty(buf, inner);
        }
        Ty::Void => write_u8(buf, 10),
    }
}

fn write_param(buf: &mut Vec<u8>, (name, own, ty): &(String, Ownership, Ty)) -> Result<(), MvmError> {
    write_str(buf, name)?;
    write_ownership(buf, *own);
    write_ty(buf, ty);
    Ok(())
}

fn write_contract(buf: &mut Vec<u8>, c: &TypedContract) -> Result<(), MvmError> {
    match c {
        TypedContract::Requires(expr, span) => {
            write_u8(buf, 0);
            write_expr(buf, expr)?;
            write_span(buf, *span);
        }
        TypedContract::Ensures(expr, span) => {
            write_u8(buf, 1);
            write_expr(buf, expr)?;
            write_span(buf, *span);
        }
    }
    Ok(())
}

fn write_pattern(buf: &mut Vec<u8>, pat: &TypedPattern) -> Result<(), MvmError> {
    match pat {
        TypedPattern::Wildcard => write_u8(buf, 0),
        TypedPattern::Int(v) => {
            write_u8(buf, 1);
            write_i64(buf, *v);
        }
        TypedPattern::Bool(v) => {
            write_u8(buf, 2);
            write_bool(buf, *v);
        }
        TypedPattern::Str(s) => {
            write_u8(buf, 3);
            write_str(buf, s)?;
        }
        TypedPattern::Variant { tag, bindings } => {
            write_u8(buf, 4);
            write_usize(buf, *tag);
            write_vec(buf, bindings, |b, (name, ty)| {
                write_str(b, name)?;
                write_ty(b, ty);
                Ok(())
            })?;
        }
    }
    Ok(())
}

fn write_stmt(buf: &mut Vec<u8>, stmt: &TypedStmt) -> Result<(), MvmError> {
    match stmt {
        TypedStmt::Let {
            name,
            ty,
            value,
            span,
        } => {
            write_u8(buf, 0);
            write_str(buf, name)?;
            write_ty(buf, ty);
            write_expr(buf, value)?;
            write_span(buf, *span);
        }
        TypedStmt::Assign {
            target,
            value,
            span,
        } => {
            write_u8(buf, 1);
            write_str(buf, target)?;
            write_expr(buf, value)?;
            write_span(buf, *span);
        }
        TypedStmt::FieldAssign {
            target,
            struct_id,
            field_idx,
            value,
            span,
        } => {
            write_u8(buf, 2);
            write_expr(buf, target)?;
            write_usize(buf, *struct_id);
            write_usize(buf, *field_idx);
            write_expr(buf, value)?;
            write_span(buf, *span);
        }
        TypedStmt::IndexAssign {
            target,
            index,
            value,
            bounds_checked,
            span,
        } => {
            write_u8(buf, 3);
            write_expr(buf, target)?;
            write_expr(buf, index)?;
            write_expr(buf, value)?;
            write_bool(buf, *bounds_checked);
            write_span(buf, *span);
        }
        TypedStmt::Break(label, span) => {
            write_u8(buf, 4);
            write_opt(buf, label.as_ref(), |b, s| write_str(b, s))?;
            write_span(buf, *span);
        }
        TypedStmt::Continue(label, span) => {
            write_u8(buf, 5);
            write_opt(buf, label.as_ref(), |b, s| write_str(b, s))?;
            write_span(buf, *span);
        }
        TypedStmt::Return { value, span } => {
            write_u8(buf, 6);
            write_opt(buf, value.as_ref(), write_expr)?;
            write_span(buf, *span);
        }
        TypedStmt::If {
            cond,
            then_body,
            else_body,
            span,
        } => {
            write_u8(buf, 7);
            write_expr(buf, cond)?;
            write_vec(buf, then_body, write_stmt)?;
            write_vec(buf, else_body, write_stmt)?;
            write_span(buf, *span);
        }
        TypedStmt::While {
            label,
            cond,
            body,
            span,
        } => {
            write_u8(buf, 8);
            write_opt(buf, label.as_ref(), |b, s| write_str(b, s))?;
            write_expr(buf, cond)?;
            write_vec(buf, body, write_stmt)?;
            write_span(buf, *span);
        }
        TypedStmt::Match {
            scrutinee,
            arms,
            span,
        } => {
            write_u8(buf, 9);
            write_expr(buf, scrutinee)?;
            write_vec(buf, arms, |b, arm| {
                write_pattern(b, &arm.pattern)?;
                write_vec(b, &arm.body, write_stmt)?;
                write_span(b, arm.span);
                Ok(())
            })?;
            write_span(buf, *span);
        }
        TypedStmt::ExprStmt { expr, span } => {
            write_u8(buf, 10);
            write_expr(buf, expr)?;
            write_span(buf, *span);
        }
    }
    Ok(())
}

fn write_expr(buf: &mut Vec<u8>, expr: &TypedExpr) -> Result<(), MvmError> {
    match &expr.kind {
        TypedExprKind::Int(v) => {
            write_u8(buf, 0);
            write_i64(buf, *v);
        }
        TypedExprKind::Float(v) => {
            write_u8(buf, 1);
            write_f64(buf, *v);
        }
        TypedExprKind::Bool(v) => {
            write_u8(buf, 2);
            write_bool(buf, *v);
        }
        TypedExprKind::Str(s) => {
            write_u8(buf, 3);
            write_str(buf, s)?;
        }
        TypedExprKind::Var(v) => {
            write_u8(buf, 4);
            write_str(buf, v)?;
        }
        TypedExprKind::ListLit(elems) => {
            write_u8(buf, 5);
            write_vec(buf, elems, write_expr)?;
        }
        TypedExprKind::Index {
            target,
            index,
            bounds_checked,
        } => {
            write_u8(buf, 6);
            write_expr(buf, target)?;
            write_expr(buf, index)?;
            write_bool(buf, *bounds_checked);
        }
        TypedExprKind::MethodCall {
            target,
            method,
            args,
        } => {
            write_u8(buf, 7);
            write_expr(buf, target)?;
            write_str(buf, method)?;
            write_vec(buf, args, write_expr)?;
        }
        TypedExprKind::StructInit { struct_id, args } => {
            write_u8(buf, 8);
            write_usize(buf, *struct_id);
            write_vec(buf, args, write_expr)?;
        }
        TypedExprKind::EnumInit { tag, args } => {
            write_u8(buf, 9);
            write_usize(buf, *tag);
            write_vec(buf, args, write_expr)?;
        }
        TypedExprKind::FieldAccess {
            target,
            struct_id,
            field_idx,
        } => {
            write_u8(buf, 10);
            write_expr(buf, target)?;
            write_usize(buf, *struct_id);
            write_usize(buf, *field_idx);
        }
        TypedExprKind::Unary { op, expr: inner } => {
            write_u8(buf, 11);
            write_unary_op(buf, *op);
            write_expr(buf, inner)?;
        }
        TypedExprKind::Binary { op, lhs, rhs } => {
            write_u8(buf, 12);
            write_bin_op(buf, *op);
            write_expr(buf, lhs)?;
            write_expr(buf, rhs)?;
        }
        TypedExprKind::Call { callee, args } => {
            write_u8(buf, 13);
            write_str(buf, callee)?;
            write_vec(buf, args, write_expr)?;
        }
        TypedExprKind::Try { expr: inner } => {
            write_u8(buf, 14);
            write_expr(buf, inner)?;
        }
        TypedExprKind::FuncAddr(name) => {
            write_u8(buf, 15);
            write_str(buf, name)?;
        }
        TypedExprKind::AsyncCall { callee, args } => {
            write_u8(buf, 16);
            write_str(buf, callee)?;
            write_vec(buf, args, write_expr)?;
        }
        TypedExprKind::Await(inner) => {
            write_u8(buf, 17);
            write_expr(buf, inner)?;
        }
    }
    write_ty(buf, &expr.ty);
    write_span(buf, expr.span);
    Ok(())
}

fn write_program(buf: &mut Vec<u8>, program: &TypedProgram) -> Result<(), MvmError> {
    write_vec(buf, &program.structs, |b, s| {
        write_str(b, &s.name)?;
        write_vec(b, &s.fields, |fb, (fname, fty)| {
            write_str(fb, fname)?;
            write_ty(fb, fty);
            Ok(())
        })
    })?;
    write_vec(buf, &program.enums, |b, e| {
        write_str(b, &e.name)?;
        write_vec(b, &e.variants, |vb, (vname, vtys)| {
            write_str(vb, vname)?;
            write_vec(vb, vtys, |tb, ty| {
                write_ty(tb, ty);
                Ok(())
            })
        })
    })?;
    write_vec(buf, &program.functions, |b, f| {
        write_bool(b, f.exported);
        write_bool(b, f.is_async);
        write_str(b, &f.name)?;
        write_vec(b, &f.params, write_param)?;
        write_ty(b, &f.ret_type);
        write_vec(b, &f.contracts, write_contract)?;
        write_vec(b, &f.body, write_stmt)?;
        write_span(b, f.span);
        Ok(())
    })?;
    write_vec(buf, &program.externals, |b, ext| {
        write_str(b, &ext.name)?;
        write_vec(b, &ext.params, write_param)?;
        write_ty(b, &ext.ret_type);
        write_vec(b, &ext.contracts, write_contract)
    })?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Deterministic little-endian binary reader
// ---------------------------------------------------------------------------

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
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

    fn read_str(&mut self) -> Result<String, MvmError> {
        let len = self.read_u32()? as usize;
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(|s| s.to_string())
            .map_err(|e| MvmError(format!("corrupted .mync bundle: invalid UTF-8 string: {}", e)))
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
        assert_eq!(bundle.header.flags, FLAG_RELEASE_OPT);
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
        let mut bytes = encode_bundle(&compile_src("def main() -> int:\n    return 1\n"), "a", "0.2.0", false).unwrap();
        bytes.push(0xAA);
        // Recompute checksum so we specifically hit the trailing-bytes check
        let checksum = fnv1a_64(&bytes[HEADER_SIZE..]);
        bytes[8..16].copy_from_slice(&checksum.to_le_bytes());
        let err = decode_bundle(&bytes).unwrap_err();
        assert!(err.0.contains("trailing byte"));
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
}
