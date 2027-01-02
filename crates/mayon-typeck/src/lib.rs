//! Static type checker, `.myni` interface loader, and inference for Mayon HIR.

use std::collections::{HashMap, HashSet};
use std::fmt;

use mayon_hir::{lower, HirContract, HirExpr, HirFn, HirProgram, HirStmt};
use mayon_lexer::{tokenize, Span};
use mayon_parser::{parse, BinOp, Ownership, Pattern, TypeExpr, UnaryOp};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ty {
    I64,
    F64,
    Bool,
    Str,
    List(Box<Ty>),
    Dict(Box<Ty>, Box<Ty>),
    Struct(usize),
    Enum(usize),
    Option(Box<Ty>),
    Result(Box<Ty>, Box<Ty>),
    Task(Box<Ty>),
    Void,
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::I64 => write!(f, "int"),
            Ty::F64 => write!(f, "float"),
            Ty::Bool => write!(f, "bool"),
            Ty::Str => write!(f, "str"),
            Ty::List(inner) => write!(f, "List[{}]", inner),
            Ty::Dict(k, v) => write!(f, "Dict[{}, {}]", k, v),
            Ty::Struct(id) => write!(f, "struct#{}", id),
            Ty::Enum(id) => write!(f, "enum#{}", id),
            Ty::Option(inner) => write!(f, "Option[{}]", inner),
            Ty::Result(ok, err) => write!(f, "Result[{}, {}]", ok, err),
            Ty::Task(inner) => write!(f, "Task[{}]", inner),
            Ty::Void => write!(f, "void"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeError {
    pub message: String,
    pub span: Span,
}

impl fmt::Display for TypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "type error at {}:{}: {}",
            self.span.line, self.span.col, self.message
        )
    }
}

impl std::error::Error for TypeError {}

#[derive(Debug, Clone)]
pub struct ExternalFn {
    pub name: String,
    pub params: Vec<(String, Ownership, Ty)>,
    pub ret_type: Ty,
    pub contracts: Vec<TypedContract>,
}

#[derive(Debug, Clone)]
pub struct TypedStruct {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
}

#[derive(Debug, Clone)]
pub struct TypedEnum {
    pub name: String,
    pub variants: Vec<(String, Vec<Ty>)>,
}

#[derive(Debug, Clone)]
pub struct TypedProgram {
    pub structs: Vec<TypedStruct>,
    pub enums: Vec<TypedEnum>,
    pub functions: Vec<TypedFn>,
    pub externals: Vec<ExternalFn>,
}

#[derive(Debug, Clone)]
pub enum TypedContract {
    Requires(TypedExpr, Span),
    Ensures(TypedExpr, Span),
}

#[derive(Debug, Clone)]
pub struct TypedFn {
    pub exported: bool,
    pub is_async: bool,
    pub name: String,
    pub params: Vec<(String, Ownership, Ty)>,
    pub ret_type: Ty,
    pub contracts: Vec<TypedContract>,
    pub body: Vec<TypedStmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum TypedPattern {
    Wildcard,
    Int(i64),
    Bool(bool),
    Str(String),
    Variant {
        tag: usize,
        bindings: Vec<(String, Ty)>,
    },
}

#[derive(Debug, Clone)]
pub struct TypedMatchArm {
    pub pattern: TypedPattern,
    pub body: Vec<TypedStmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum TypedStmt {
    Let {
        name: String,
        ty: Ty,
        value: TypedExpr,
        span: Span,
    },
    Assign {
        target: String,
        value: TypedExpr,
        span: Span,
    },
    FieldAssign {
        target: TypedExpr,
        struct_id: usize,
        field_idx: usize,
        value: TypedExpr,
        span: Span,
    },
    IndexAssign {
        target: TypedExpr,
        index: TypedExpr,
        value: TypedExpr,
        bounds_checked: bool,
        span: Span,
    },
    Break(Option<String>, Span),
    Continue(Option<String>, Span),
    Return {
        value: Option<TypedExpr>,
        span: Span,
    },
    If {
        cond: TypedExpr,
        then_body: Vec<TypedStmt>,
        else_body: Vec<TypedStmt>,
        span: Span,
    },
    While {
        label: Option<String>,
        cond: TypedExpr,
        body: Vec<TypedStmt>,
        span: Span,
    },
    Match {
        scrutinee: TypedExpr,
        arms: Vec<TypedMatchArm>,
        span: Span,
    },
    ExprStmt {
        expr: TypedExpr,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub struct TypedExpr {
    pub kind: TypedExprKind,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum TypedExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Var(String),
    ListLit(Vec<TypedExpr>),
    DictLit(Vec<(TypedExpr, TypedExpr)>),
    Index {
        target: Box<TypedExpr>,
        index: Box<TypedExpr>,
        bounds_checked: bool,
    },
    MethodCall {
        target: Box<TypedExpr>,
        method: String,
        args: Vec<TypedExpr>,
    },
    StructInit {
        struct_id: usize,
        args: Vec<TypedExpr>,
    },
    EnumInit {
        tag: usize,
        args: Vec<TypedExpr>,
    },
    FieldAccess {
        target: Box<TypedExpr>,
        struct_id: usize,
        field_idx: usize,
    },
    Unary {
        op: UnaryOp,
        expr: Box<TypedExpr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<TypedExpr>,
        rhs: Box<TypedExpr>,
    },
    Call {
        callee: String,
        args: Vec<TypedExpr>,
    },
    Try {
        expr: Box<TypedExpr>,
    },
    AsyncCall {
        callee: String,
        args: Vec<TypedExpr>,
    },
    Await(Box<TypedExpr>),
    FuncAddr(String),
}

#[derive(Clone)]
struct FnSig {
    params: Vec<Ty>,
    ret: Ty,
}

#[derive(Clone)]
struct VarInfo {
    ty: Ty,
    mutable: bool,
}

/// Parses an opaque `.myni` interface file into [`ExternalFn`] declarations.
pub fn load_myni(myni_src: &str) -> Result<Vec<ExternalFn>, TypeError> {
    let mut synth = String::new();
    let mut in_fn = false;
    for raw in myni_src.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with("export def ") {
            if in_fn {
                synth.push_str("    pass\n");
            }
            synth.push_str(trimmed);
            if !trimmed.ends_with(':') {
                synth.push(':');
            }
            synth.push('\n');
            in_fn = true;
        } else if trimmed.starts_with("requires ") || trimmed.starts_with("ensures ") {
            synth.push_str("    ");
            synth.push_str(trimmed);
            synth.push('\n');
        }
    }
    if in_fn {
        synth.push_str("    pass\n");
    }

    let tokens = tokenize(&synth).map_err(|e| TypeError {
        message: format!("invalid .myni interface: {}", e.message),
        span: e.span,
    })?;
    let ast = parse(&tokens).map_err(|e| TypeError {
        message: format!("invalid .myni interface: {}", e.message),
        span: e.span,
    })?;
    let hir = lower(&ast);
    let typed = check(&hir)?;
    Ok(typed
        .functions
        .into_iter()
        .map(|f| ExternalFn {
            name: f.name,
            params: f.params,
            ret_type: f.ret_type,
            contracts: f.contracts,
        })
        .collect())
}

/// Type-checks a [`HirProgram`] without external imports.
pub fn check(hir: &HirProgram) -> Result<TypedProgram, TypeError> {
    check_with_imports(hir, &[])
}

/// Type-checks a [`HirProgram`] against imported opaque [`ExternalFn`] declarations.
pub fn check_with_imports(
    hir: &HirProgram,
    externals: &[ExternalFn],
) -> Result<TypedProgram, TypeError> {
    let mut fns: HashMap<String, FnSig> = HashMap::new();
    // Built-in runtime functions
    fns.insert(
        "print_int".to_string(),
        FnSig {
            params: vec![Ty::I64],
            ret: Ty::Void,
        },
    );
    fns.insert(
        "print_str".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Void,
        },
    );
    fns.insert(
        "print_float".to_string(),
        FnSig {
            params: vec![Ty::F64],
            ret: Ty::Void,
        },
    );
    fns.insert(
        "sqrt".to_string(),
        FnSig {
            params: vec![Ty::F64],
            ret: Ty::F64,
        },
    );
    fns.insert(
        "print_bool".to_string(),
        FnSig {
            params: vec![Ty::Bool],
            ret: Ty::Void,
        },
    );
    fns.insert(
        "fs_write".to_string(),
        FnSig {
            params: vec![Ty::Str, Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "fs_read".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Str,
        },
    );
    fns.insert(
        "fs_exists".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "fs_remove".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "env_get".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Str,
        },
    );
    fns.insert(
        "time_now_ms".to_string(),
        FnSig {
            params: vec![],
            ret: Ty::I64,
        },
    );
    fns.insert(
        "time_sleep_ms".to_string(),
        FnSig {
            params: vec![Ty::I64],
            ret: Ty::Void,
        },
    );
    fns.insert(
        "abs".to_string(),
        FnSig {
            params: vec![Ty::I64],
            ret: Ty::I64,
        },
    );
    fns.insert(
        "min".to_string(),
        FnSig {
            params: vec![Ty::I64, Ty::I64],
            ret: Ty::I64,
        },
    );
    fns.insert(
        "max".to_string(),
        FnSig {
            params: vec![Ty::I64, Ty::I64],
            ret: Ty::I64,
        },
    );
    fns.insert(
        "sum".to_string(),
        FnSig {
            params: vec![Ty::List(Box::new(Ty::I64))],
            ret: Ty::I64,
        },
    );
    fns.insert(
        "iter_range".to_string(),
        FnSig {
            params: vec![Ty::I64, Ty::I64, Ty::I64],
            ret: Ty::I64,
        },
    );
    fns.insert(
        "iter_has_next".to_string(),
        FnSig {
            params: vec![Ty::I64],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "next".to_string(),
        FnSig {
            params: vec![Ty::I64],
            ret: Ty::I64,
        },
    );
    for (name, params, ret) in [
        ("math_sin", vec![Ty::F64], Ty::F64),
        ("math_cos", vec![Ty::F64], Ty::F64),
        ("math_tan", vec![Ty::F64], Ty::F64),
        ("math_sqrt", vec![Ty::F64], Ty::F64),
        ("math_pow", vec![Ty::F64, Ty::F64], Ty::F64),
        ("math_log", vec![Ty::F64], Ty::F64),
        ("math_log10", vec![Ty::F64], Ty::F64),
        ("math_exp", vec![Ty::F64], Ty::F64),
        ("math_floor", vec![Ty::F64], Ty::F64),
        ("math_ceil", vec![Ty::F64], Ty::F64),
        ("math_round", vec![Ty::F64], Ty::F64),
        ("math_fabs", vec![Ty::F64], Ty::F64),
        ("math_pi", vec![], Ty::F64),
        ("math_e", vec![], Ty::F64),
        ("re_is_match", vec![Ty::Str, Ty::Str], Ty::Bool),
        ("re_find", vec![Ty::Str, Ty::Str], Ty::Str),
        ("re_replace", vec![Ty::Str, Ty::Str, Ty::Str], Ty::Str),
        ("re_split", vec![Ty::Str, Ty::Str], Ty::List(Box::new(Ty::Str))),
        ("dt_now_utc", vec![], Ty::Str),
        ("dt_today", vec![], Ty::Str),
        ("dt_timestamp", vec![], Ty::I64),
        ("dt_from_timestamp", vec![Ty::I64], Ty::Str),
        ("log_set_level", vec![Ty::I64], Ty::Void),
        ("log_debug", vec![Ty::Str], Ty::Void),
        ("log_info", vec![Ty::Str], Ty::Void),
        ("log_warn", vec![Ty::Str], Ty::Void),
        ("log_error", vec![Ty::Str], Ty::Void),
        ("hash_sha256", vec![Ty::Str], Ty::Str),
        ("hash_sha512", vec![Ty::Str], Ty::Str),
        ("hash_hmac_sha256", vec![Ty::Str, Ty::Str], Ty::Str),
        ("secrets_token_hex", vec![Ty::I64], Ty::Str),
        ("secrets_randbelow", vec![Ty::I64], Ty::I64),
        ("b64_encode", vec![Ty::Str], Ty::Str),
        ("b64_decode", vec![Ty::Str], Ty::Str),
        ("b64_urlsafe_encode", vec![Ty::Str], Ty::Str),
        ("b64_urlsafe_decode", vec![Ty::Str], Ty::Str),
        ("url_quote", vec![Ty::Str], Ty::Str),
        ("url_unquote", vec![Ty::Str], Ty::Str),
        ("csv_parse_row", vec![Ty::Str], Ty::List(Box::new(Ty::Str))),
        ("csv_format_row", vec![Ty::List(Box::new(Ty::Str))], Ty::Str),
        ("zlib_compress_b64", vec![Ty::Str], Ty::Str),
        ("zlib_decompress_b64", vec![Ty::Str], Ty::Str),
        ("uuid_v4", vec![], Ty::Str),
        ("uuid_v7", vec![], Ty::Str),
        ("subproc_run_stdout", vec![Ty::Str], Ty::Str),
        ("subproc_run_status", vec![Ty::Str], Ty::I64),
        ("test_assert_true", vec![Ty::Bool, Ty::Str], Ty::Void),
        ("test_assert_eq_int", vec![Ty::I64, Ty::I64, Ty::Str], Ty::Void),
        ("test_assert_eq_str", vec![Ty::Str, Ty::Str, Ty::Str], Ty::Void),
        ("test_summary", vec![], Ty::I64),
        ("sqlite_open", vec![Ty::Str], Ty::I64),
        ("sqlite_execute", vec![Ty::I64, Ty::Str], Ty::Bool),
        ("sqlite_query_int", vec![Ty::I64, Ty::Str], Ty::I64),
        ("sqlite_query_str", vec![Ty::I64, Ty::Str], Ty::Str),
        ("sqlite_close", vec![Ty::I64], Ty::Void),
    ] {
        fns.insert(name.to_string(), FnSig { params, ret });
    }
    fns.insert(
        "fs_append".to_string(),
        FnSig {
            params: vec![Ty::Str, Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "fs_mkdir".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "fs_rmdir".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "fs_is_file".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "fs_is_dir".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "fs_copy".to_string(),
        FnSig {
            params: vec![Ty::Str, Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "fs_rename".to_string(),
        FnSig {
            params: vec![Ty::Str, Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "fs_size".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::I64,
        },
    );
    fns.insert(
        "fs_list_dir".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::List(Box::new(Ty::Str)),
        },
    );
    fns.insert(
        "env_set".to_string(),
        FnSig {
            params: vec![Ty::Str, Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "env_remove".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "env_has".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "os_cwd".to_string(),
        FnSig {
            params: vec![],
            ret: Ty::Str,
        },
    );
    fns.insert(
        "os_chdir".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Bool,
        },
    );
    fns.insert(
        "os_name".to_string(),
        FnSig {
            params: vec![],
            ret: Ty::Str,
        },
    );
    fns.insert(
        "os_arch".to_string(),
        FnSig {
            params: vec![],
            ret: Ty::Str,
        },
    );
    fns.insert(
        "os_pid".to_string(),
        FnSig {
            params: vec![],
            ret: Ty::I64,
        },
    );
    fns.insert(
        "os_exit".to_string(),
        FnSig {
            params: vec![Ty::I64],
            ret: Ty::Void,
        },
    );
    fns.insert(
        "proc_run".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::I64,
        },
    );
    fns.insert(
        "proc_output".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Str,
        },
    );
    fns.insert(
        "path_join".to_string(),
        FnSig {
            params: vec![Ty::Str, Ty::Str],
            ret: Ty::Str,
        },
    );
    fns.insert(
        "path_basename".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Str,
        },
    );
    fns.insert(
        "path_dirname".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Str,
        },
    );
    fns.insert(
        "path_ext".to_string(),
        FnSig {
            params: vec![Ty::Str],
            ret: Ty::Str,
        },
    );
    fns.insert(
        "last_error".to_string(),
        FnSig {
            params: vec![],
            ret: Ty::Str,
        },
    );
    fns.insert(
        "clear_error".to_string(),
        FnSig {
            params: vec![],
            ret: Ty::Void,
        },
    );
    fns.insert(
        "dict_new".to_string(),
        FnSig {
            params: vec![],
            ret: Ty::Dict(Box::new(Ty::Str), Box::new(Ty::I64)),
        },
    );
    // Multithreading & multiprocessing builtins
    for (name, params, ret) in [
        ("cpu_count", vec![], Ty::I64),
        ("thread_id", vec![], Ty::I64),
        ("thread_sleep_ms", vec![Ty::I64], Ty::Void),
        ("thread_spawn", vec![Ty::I64, Ty::I64], Ty::I64),
        ("thread_join", vec![Ty::I64], Ty::I64),
        ("thread_is_finished", vec![Ty::I64], Ty::Bool),
        ("mutex_new", vec![], Ty::I64),
        ("mutex_lock", vec![Ty::I64], Ty::Void),
        ("mutex_unlock", vec![Ty::I64], Ty::Void),
        ("mutex_free", vec![Ty::I64], Ty::Void),
        ("atomic_new", vec![Ty::I64], Ty::I64),
        ("atomic_load", vec![Ty::I64], Ty::I64),
        ("atomic_store", vec![Ty::I64, Ty::I64], Ty::Void),
        ("atomic_add", vec![Ty::I64, Ty::I64], Ty::I64),
        ("atomic_cas", vec![Ty::I64, Ty::I64, Ty::I64], Ty::Bool),
        ("atomic_free", vec![Ty::I64], Ty::Void),
        ("chan_new", vec![], Ty::I64),
        ("chan_send", vec![Ty::I64, Ty::I64], Ty::Bool),
        ("chan_recv", vec![Ty::I64], Ty::I64),
        ("chan_try_recv", vec![Ty::I64], Ty::I64),
        ("chan_len", vec![Ty::I64], Ty::I64),
        ("chan_close", vec![Ty::I64], Ty::Void),
        ("chan_free", vec![Ty::I64], Ty::Void),
        ("proc_spawn", vec![Ty::Str], Ty::I64),
        ("proc_pid", vec![Ty::I64], Ty::I64),
        ("proc_wait", vec![Ty::I64], Ty::I64),
        ("proc_try_wait", vec![Ty::I64], Ty::I64),
        ("proc_kill", vec![Ty::I64], Ty::Bool),
        // std.json
        ("json_parse", vec![Ty::Str], Ty::I64),
        ("json_is_valid", vec![Ty::Str], Ty::Bool),
        ("json_get_str", vec![Ty::I64, Ty::Str], Ty::Str),
        ("json_get_int", vec![Ty::I64, Ty::Str], Ty::I64),
        ("json_get_float", vec![Ty::I64, Ty::Str], Ty::F64),
        ("json_get_bool", vec![Ty::I64, Ty::Str], Ty::Bool),
        ("json_has", vec![Ty::I64, Ty::Str], Ty::Bool),
        ("json_stringify", vec![Ty::I64], Ty::Str),
        ("json_obj_new", vec![], Ty::I64),
        ("json_obj_set_str", vec![Ty::I64, Ty::Str, Ty::Str], Ty::Void),
        ("json_obj_set_int", vec![Ty::I64, Ty::Str, Ty::I64], Ty::Void),
        ("json_obj_set_bool", vec![Ty::I64, Ty::Str, Ty::Bool], Ty::Void),
        ("json_free", vec![Ty::I64], Ty::Void),
        // std.net (TCP & HTTP)
        ("net_tcp_listen", vec![Ty::Str], Ty::I64),
        ("net_tcp_local_port", vec![Ty::I64], Ty::I64),
        ("net_tcp_accept", vec![Ty::I64], Ty::I64),
        ("net_tcp_connect", vec![Ty::Str], Ty::I64),
        ("net_tcp_write", vec![Ty::I64, Ty::Str], Ty::I64),
        ("net_tcp_read", vec![Ty::I64, Ty::I64], Ty::Str),
        ("net_tcp_close", vec![Ty::I64], Ty::Void),
        ("net_tcp_listener_close", vec![Ty::I64], Ty::Void),
        ("http_get", vec![Ty::Str], Ty::Str),
        ("http_respond", vec![Ty::I64, Ty::I64, Ty::Str, Ty::Str], Ty::I64),
        // std.io & recursive fs
        ("io_open", vec![Ty::Str, Ty::Str], Ty::I64),
        ("io_read", vec![Ty::I64], Ty::Str),
        ("io_read_n", vec![Ty::I64, Ty::I64], Ty::Str),
        ("io_readline", vec![Ty::I64], Ty::Str),
        ("io_readlines", vec![Ty::I64], Ty::List(Box::new(Ty::Str))),
        ("io_write", vec![Ty::I64, Ty::Str], Ty::I64),
        ("io_flush", vec![Ty::I64], Ty::Bool),
        ("io_seek", vec![Ty::I64, Ty::I64], Ty::I64),
        ("io_tell", vec![Ty::I64], Ty::I64),
        ("io_close", vec![Ty::I64], Ty::Void),
        ("fs_mkdir_all", vec![Ty::Str], Ty::Bool),
        ("fs_remove_all", vec![Ty::Str], Ty::Bool),
        ("fs_read_lines", vec![Ty::Str], Ty::List(Box::new(Ty::Str))),
        // std.os (Phase 2)
        ("os_argc", vec![], Ty::I64),
        ("os_argv", vec![Ty::I64], Ty::Str),
        ("os_args", vec![], Ty::List(Box::new(Ty::Str))),
        ("os_home_dir", vec![], Ty::Str),
        ("path_abs", vec![Ty::Str], Ty::Str),
        ("path_is_abs", vec![Ty::Str], Ty::Bool),
        // std.time (Phase 2)
        ("time_now_sec", vec![], Ty::F64),
        ("time_sleep_sec", vec![Ty::F64], Ty::Void),
        ("time_monotonic_ms", vec![], Ty::I64),
        ("time_monotonic_ns", vec![], Ty::I64),
        ("time_perf_counter", vec![], Ty::F64),
        ("time_utc_iso", vec![], Ty::Str),
        ("time_format_utc", vec![Ty::I64, Ty::Str], Ty::Str),
        // std.tempfile (Phase 2)
        ("tempfile_gettempdir", vec![], Ty::Str),
        ("tempfile_mkstemp", vec![Ty::Str, Ty::Str], Ty::Str),
        ("tempfile_mkdtemp", vec![Ty::Str], Ty::Str),
        ("tempfile_write_temp", vec![Ty::Str, Ty::Str, Ty::Str], Ty::Str),
        ("tempfile_cleanup", vec![Ty::Str], Ty::Bool),
        // std.net (Phase 3)
        ("net_tcp_set_timeout_ms", vec![Ty::I64, Ty::I64], Ty::Bool),
        ("net_udp_bind", vec![Ty::Str], Ty::I64),
        ("net_udp_local_port", vec![Ty::I64], Ty::I64),
        ("net_udp_send_to", vec![Ty::I64, Ty::Str, Ty::Str], Ty::I64),
        ("net_udp_recv_from", vec![Ty::I64, Ty::I64], Ty::Str),
        ("net_udp_close", vec![Ty::I64], Ty::Void),
        ("net_dns_lookup", vec![Ty::Str], Ty::Str),
        ("http_post", vec![Ty::Str, Ty::Str, Ty::Str], Ty::Str),
        // Debugger
        ("breakpoint", vec![], Ty::Void),
    ] {
        fns.insert(name.to_string(), FnSig { params, ret });
    }

    for ext in externals {
        fns.insert(
            ext.name.clone(),
            FnSig {
                params: ext.params.iter().map(|(_, _, t)| t.clone()).collect(),
                ret: ext.ret_type.clone(),
            },
        );
    }

    let mut struct_ids: HashMap<String, usize> = HashMap::new();
    for (idx, s) in hir.structs.iter().enumerate() {
        if struct_ids.insert(s.name.clone(), idx).is_some() {
            return Err(TypeError {
                message: format!("duplicate struct definition '{}'", s.name),
                span: s.span,
            });
        }
    }

    let mut enum_ids: HashMap<String, usize> = HashMap::new();
    for (idx, e) in hir.enums.iter().enumerate() {
        if struct_ids.contains_key(&e.name) {
            return Err(TypeError {
                message: format!("enum '{}' conflicts with struct of the same name", e.name),
                span: e.span,
            });
        }
        if enum_ids.insert(e.name.clone(), idx).is_some() {
            return Err(TypeError {
                message: format!("duplicate enum definition '{}'", e.name),
                span: e.span,
            });
        }
    }

    let mut typed_structs = Vec::with_capacity(hir.structs.len());
    for s in &hir.structs {
        let mut fields = Vec::with_capacity(s.fields.len());
        for (fname, fte) in &s.fields {
            fields.push((fname.clone(), resolve_type(fte, &struct_ids, &enum_ids)?));
        }
        typed_structs.push(TypedStruct {
            name: s.name.clone(),
            fields,
        });
    }

    let mut typed_enums = Vec::with_capacity(hir.enums.len());
    for e in &hir.enums {
        let mut variants = Vec::with_capacity(e.variants.len());
        let mut seen_variants = HashSet::new();
        for v in &e.variants {
            if !seen_variants.insert(v.name.clone()) {
                return Err(TypeError {
                    message: format!("duplicate variant '{}' in enum '{}'", v.name, e.name),
                    span: v.span,
                });
            }
            let mut field_tys = Vec::with_capacity(v.fields.len());
            for fte in &v.fields {
                field_tys.push(resolve_type(fte, &struct_ids, &enum_ids)?);
            }
            variants.push((v.name.clone(), field_tys));
        }
        typed_enums.push(TypedEnum {
            name: e.name.clone(),
            variants,
        });
    }

    let mut consts: HashMap<String, (Ty, ConstVal)> = HashMap::new();
    for c in &hir.consts {
        if consts.contains_key(&c.name) {
            return Err(TypeError {
                message: format!("duplicate constant definition '{}'", c.name),
                span: c.span,
            });
        }
        let val = eval_const_expr(&c.value, &consts)?;
        let val_ty = val.ty();
        let final_ty = if let Some(te) = &c.ty {
            let ann = resolve_type(te, &struct_ids, &enum_ids)?;
            if ann != val_ty {
                return Err(TypeError {
                    message: format!(
                        "type mismatch in const '{}': expected {}, found {}",
                        c.name, ann, val_ty
                    ),
                    span: c.span,
                });
            }
            ann
        } else {
            val_ty
        };
        consts.insert(c.name.clone(), (final_ty, val));
    }

    let mut all_externals = externals.to_vec();
    for ext in &hir.extern_fns {
        let mut typed_params = Vec::with_capacity(ext.params.len());
        let mut sig_params = Vec::with_capacity(ext.params.len());
        for (pname, pown, te, _) in &ext.params {
            let ty = resolve_type(te, &struct_ids, &enum_ids)?;
            sig_params.push(ty.clone());
            typed_params.push((pname.clone(), *pown, ty));
        }
        let ret = match &ext.ret_type {
            Some(te) => resolve_type(te, &struct_ids, &enum_ids)?,
            None => Ty::Void,
        };
        fns.insert(
            ext.name.clone(),
            FnSig {
                params: sig_params,
                ret: ret.clone(),
            },
        );
        all_externals.push(ExternalFn {
            name: ext.name.clone(),
            params: typed_params,
            ret_type: ret,
            contracts: vec![],
        });
    }

    let mut generic_fns: HashMap<String, HirFn> = HashMap::new();
    let mut concrete_hir_fns: Vec<&HirFn> = Vec::new();
    let mut seen_fn_names: HashSet<String> = HashSet::new();
    let mut async_fns: HashSet<String> = HashSet::new();
    for f in &hir.functions {
        if !seen_fn_names.insert(f.name.clone()) {
            return Err(TypeError {
                message: format!("duplicate function definition '{}'", f.name),
                span: f.span,
            });
        }
        if f.is_async {
            if f.params.len() > 1 {
                return Err(TypeError {
                    message: format!("async def '{}' supports at most 1 parameter", f.name),
                    span: f.span,
                });
            }
            for (pname, own, _, pspan) in &f.params {
                if *own == Ownership::MutRef {
                    return Err(TypeError {
                        message: format!(
                            "async def '{}' parameter '{}' cannot be `mut ref` (prevents data races)",
                            f.name, pname
                        ),
                        span: *pspan,
                    });
                }
            }
            async_fns.insert(f.name.clone());
        }
        if !f.type_params.is_empty() {
            generic_fns.insert(f.name.clone(), f.clone());
            continue;
        }
        let mut params = Vec::with_capacity(f.params.len());
        for (_, _, te, _) in &f.params {
            params.push(resolve_type(te, &struct_ids, &enum_ids)?);
        }
        let ret = match &f.ret_type {
            Some(te) => resolve_type(te, &struct_ids, &enum_ids)?,
            None => Ty::Void,
        };
        fns.insert(f.name.clone(), FnSig { params, ret });
        concrete_hir_fns.push(f);
    }

    let imported_stdlib: HashSet<String> = hir
        .imports
        .iter()
        .filter(|m| is_stdlib_module(m))
        .cloned()
        .collect();

    let mut mono = MonoState {
        fns,
        mono_fns: Vec::new(),
        instantiated: HashSet::new(),
    };
    let ctx = CheckCtx {
        generic_fns: &generic_fns,
        async_fns: &async_fns,
        struct_ids: &struct_ids,
        structs: &typed_structs,
        enum_ids: &enum_ids,
        enums: &typed_enums,
        consts: &consts,
        imported_stdlib: &imported_stdlib,
    };

    let mut typed_fns = Vec::with_capacity(concrete_hir_fns.len());
    for f in concrete_hir_fns {
        typed_fns.push(check_fn(f, &ctx, &mut mono)?);
    }
    typed_fns.extend(mono.mono_fns);

    Ok(TypedProgram {
        structs: typed_structs,
        enums: typed_enums,
        functions: typed_fns,
        externals: all_externals,
    })
}

#[derive(Debug, Clone)]
enum ConstVal {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
}

impl ConstVal {
    fn ty(&self) -> Ty {
        match self {
            ConstVal::Int(_) => Ty::I64,
            ConstVal::Float(_) => Ty::F64,
            ConstVal::Bool(_) => Ty::Bool,
            ConstVal::Str(_) => Ty::Str,
        }
    }

    fn to_typed_expr(&self, span: Span) -> TypedExpr {
        match self {
            ConstVal::Int(v) => TypedExpr {
                kind: TypedExprKind::Int(*v),
                ty: Ty::I64,
                span,
            },
            ConstVal::Float(v) => TypedExpr {
                kind: TypedExprKind::Float(*v),
                ty: Ty::F64,
                span,
            },
            ConstVal::Bool(v) => TypedExpr {
                kind: TypedExprKind::Bool(*v),
                ty: Ty::Bool,
                span,
            },
            ConstVal::Str(s) => TypedExpr {
                kind: TypedExprKind::Str(s.clone()),
                ty: Ty::Str,
                span,
            },
        }
    }
}

fn eval_const_expr(
    expr: &HirExpr,
    consts: &HashMap<String, (Ty, ConstVal)>,
) -> Result<ConstVal, TypeError> {
    match expr {
        HirExpr::Int(v, _) => Ok(ConstVal::Int(*v)),
        HirExpr::Float(v, _) => Ok(ConstVal::Float(*v)),
        HirExpr::Bool(v, _) => Ok(ConstVal::Bool(*v)),
        HirExpr::Str(s, _) => Ok(ConstVal::Str(s.clone())),
        HirExpr::Var(name, s) => {
            if let Some((_, val)) = consts.get(name) {
                Ok(val.clone())
            } else {
                Err(TypeError {
                    message: format!("unknown constant '{}' in const initializer", name),
                    span: *s,
                })
            }
        }
        HirExpr::Unary { op, expr, span } => {
            let v = eval_const_expr(expr, consts)?;
            match (op, v) {
                (UnaryOp::Neg, ConstVal::Int(n)) => Ok(ConstVal::Int(-n)),
                (UnaryOp::Neg, ConstVal::Float(f)) => Ok(ConstVal::Float(-f)),
                (UnaryOp::Not, ConstVal::Bool(b)) => Ok(ConstVal::Bool(!b)),
                (UnaryOp::BitNot, ConstVal::Int(n)) => Ok(ConstVal::Int(!n)),
                _ => Err(TypeError {
                    message: "invalid unary operation in const expression".to_string(),
                    span: *span,
                }),
            }
        }
        HirExpr::Binary { op, lhs, rhs, span } => {
            let l = eval_const_expr(lhs, consts)?;
            let r = eval_const_expr(rhs, consts)?;
            match (op, l, r) {
                (BinOp::Add, ConstVal::Int(a), ConstVal::Int(b)) => Ok(ConstVal::Int(a + b)),
                (BinOp::Sub, ConstVal::Int(a), ConstVal::Int(b)) => Ok(ConstVal::Int(a - b)),
                (BinOp::Mul, ConstVal::Int(a), ConstVal::Int(b)) => Ok(ConstVal::Int(a * b)),
                (BinOp::Div, ConstVal::Int(a), ConstVal::Int(b)) if b != 0 => {
                    Ok(ConstVal::Int(a / b))
                }
                (BinOp::Mod, ConstVal::Int(a), ConstVal::Int(b)) if b != 0 => {
                    Ok(ConstVal::Int(a % b))
                }
                (BinOp::Add, ConstVal::Float(a), ConstVal::Float(b)) => Ok(ConstVal::Float(a + b)),
                (BinOp::Sub, ConstVal::Float(a), ConstVal::Float(b)) => Ok(ConstVal::Float(a - b)),
                (BinOp::Mul, ConstVal::Float(a), ConstVal::Float(b)) => Ok(ConstVal::Float(a * b)),
                (BinOp::Div, ConstVal::Float(a), ConstVal::Float(b)) => Ok(ConstVal::Float(a / b)),
                (BinOp::Add, ConstVal::Str(a), ConstVal::Str(b)) => {
                    Ok(ConstVal::Str(format!("{}{}", a, b)))
                }
                (BinOp::Eq, ConstVal::Int(a), ConstVal::Int(b)) => Ok(ConstVal::Bool(a == b)),
                (BinOp::Ne, ConstVal::Int(a), ConstVal::Int(b)) => Ok(ConstVal::Bool(a != b)),
                (BinOp::Lt, ConstVal::Int(a), ConstVal::Int(b)) => Ok(ConstVal::Bool(a < b)),
                (BinOp::Le, ConstVal::Int(a), ConstVal::Int(b)) => Ok(ConstVal::Bool(a <= b)),
                (BinOp::Gt, ConstVal::Int(a), ConstVal::Int(b)) => Ok(ConstVal::Bool(a > b)),
                (BinOp::Ge, ConstVal::Int(a), ConstVal::Int(b)) => Ok(ConstVal::Bool(a >= b)),
                (BinOp::And, ConstVal::Bool(a), ConstVal::Bool(b)) => Ok(ConstVal::Bool(a && b)),
                (BinOp::Or, ConstVal::Bool(a), ConstVal::Bool(b)) => Ok(ConstVal::Bool(a || b)),
                (BinOp::BitAnd, ConstVal::Int(a), ConstVal::Int(b)) => Ok(ConstVal::Int(a & b)),
                (BinOp::BitOr, ConstVal::Int(a), ConstVal::Int(b)) => Ok(ConstVal::Int(a | b)),
                (BinOp::BitXor, ConstVal::Int(a), ConstVal::Int(b)) => Ok(ConstVal::Int(a ^ b)),
                (BinOp::Shl, ConstVal::Int(a), ConstVal::Int(b)) => {
                    Ok(ConstVal::Int(a.wrapping_shl(b as u32)))
                }
                (BinOp::Shr, ConstVal::Int(a), ConstVal::Int(b)) => {
                    Ok(ConstVal::Int(a.wrapping_shr(b as u32)))
                }
                _ => Err(TypeError {
                    message: "unsupported operation in const expression".to_string(),
                    span: *span,
                }),
            }
        }
        _ => Err(TypeError {
            message: "const initializer must be a compile-time constant expression".to_string(),
            span: Span::new(0, 0, 1, 1),
        }),
    }
}

struct MonoState {
    fns: HashMap<String, FnSig>,
    mono_fns: Vec<TypedFn>,
    instantiated: HashSet<String>,
}

struct CheckCtx<'a> {
    generic_fns: &'a HashMap<String, HirFn>,
    async_fns: &'a HashSet<String>,
    struct_ids: &'a HashMap<String, usize>,
    structs: &'a [TypedStruct],
    enum_ids: &'a HashMap<String, usize>,
    enums: &'a [TypedEnum],
    consts: &'a HashMap<String, (Ty, ConstVal)>,
    imported_stdlib: &'a HashSet<String>,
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

fn resolve_stdlib_fn(module: &str, method: &str) -> Option<&'static str> {
    match (module, method) {
        ("io", "open") => Some("io_open"),
        ("io", "read") => Some("io_read"),
        ("io", "read_n") => Some("io_read_n"),
        ("io", "readline") => Some("io_readline"),
        ("io", "readlines") => Some("io_readlines"),
        ("io", "write") => Some("io_write"),
        ("io", "flush") => Some("io_flush"),
        ("io", "seek") => Some("io_seek"),
        ("io", "tell") => Some("io_tell"),
        ("io", "close") => Some("io_close"),
        ("io", "read_lines") => Some("fs_read_lines"),

        ("os", "getcwd") => Some("os_cwd"),
        ("os", "chdir") => Some("os_chdir"),
        ("os", "listdir") => Some("fs_list_dir"),
        ("os", "getenv") => Some("env_get"),
        ("os", "setenv") => Some("env_set"),
        ("os", "unsetenv") => Some("env_remove"),
        ("os", "hasenv") => Some("env_has"),
        ("os", "remove") => Some("fs_remove"),
        ("os", "rename") => Some("fs_rename"),
        ("os", "copy") => Some("fs_copy"),
        ("os", "mkdir") => Some("fs_mkdir"),
        ("os", "makedirs") => Some("fs_mkdir_all"),
        ("os", "rmdir") => Some("fs_rmdir"),
        ("os", "rmtree") => Some("fs_remove_all"),
        ("os", "exists") => Some("fs_exists"),
        ("os", "is_file") => Some("fs_is_file"),
        ("os", "is_dir") => Some("fs_is_dir"),
        ("os", "size") => Some("fs_size"),
        ("os", "getpid") => Some("os_pid"),
        ("os", "name") => Some("os_name"),
        ("os", "arch") => Some("os_arch"),
        ("os", "cpu_count") => Some("cpu_count"),
        ("os", "exit") => Some("os_exit"),
        ("os", "path_join") => Some("path_join"),
        ("os", "basename") => Some("path_basename"),
        ("os", "dirname") => Some("path_dirname"),
        ("os", "ext") => Some("path_ext"),
        ("os", "argc") => Some("os_argc"),
        ("os", "argv") => Some("os_argv"),
        ("os", "args") => Some("os_args"),
        ("os", "home_dir") => Some("os_home_dir"),
        ("os", "path_abs") => Some("path_abs"),
        ("os", "path_is_abs") => Some("path_is_abs"),

        ("json", "loads" | "parse") => Some("json_parse"),
        ("json", "dumps" | "stringify") => Some("json_stringify"),
        ("json", "is_valid") => Some("json_is_valid"),
        ("json", "has") => Some("json_has"),
        ("json", "get_str") => Some("json_get_str"),
        ("json", "get_int") => Some("json_get_int"),
        ("json", "get_float") => Some("json_get_float"),
        ("json", "get_bool") => Some("json_get_bool"),
        ("json", "obj_new") => Some("json_obj_new"),
        ("json", "obj_set_str") => Some("json_obj_set_str"),
        ("json", "obj_set_int") => Some("json_obj_set_int"),
        ("json", "obj_set_bool") => Some("json_obj_set_bool"),
        ("json", "free") => Some("json_free"),

        ("net", "tcp_listen") => Some("net_tcp_listen"),
        ("net", "tcp_local_port") => Some("net_tcp_local_port"),
        ("net", "tcp_accept") => Some("net_tcp_accept"),
        ("net", "tcp_connect") => Some("net_tcp_connect"),
        ("net", "tcp_write") => Some("net_tcp_write"),
        ("net", "tcp_read") => Some("net_tcp_read"),
        ("net", "tcp_close") => Some("net_tcp_close"),
        ("net", "tcp_listener_close") => Some("net_tcp_listener_close"),
        ("net", "http_get") => Some("http_get"),
        ("net", "http_post") => Some("http_post"),
        ("net", "http_respond") => Some("http_respond"),
        ("net", "tcp_set_timeout_ms") => Some("net_tcp_set_timeout_ms"),
        ("net", "udp_bind") => Some("net_udp_bind"),
        ("net", "udp_local_port") => Some("net_udp_local_port"),
        ("net", "udp_send_to") => Some("net_udp_send_to"),
        ("net", "udp_recv_from") => Some("net_udp_recv_from"),
        ("net", "udp_close") => Some("net_udp_close"),
        ("net", "dns_lookup") => Some("net_dns_lookup"),

        ("time", "now_ms") => Some("time_now_ms"),
        ("time", "sleep_ms") => Some("time_sleep_ms"),
        ("time", "time") => Some("time_now_sec"),
        ("time", "sleep") => Some("time_sleep_sec"),
        ("time", "monotonic_ms") => Some("time_monotonic_ms"),
        ("time", "monotonic_ns") => Some("time_monotonic_ns"),
        ("time", "perf_counter") => Some("time_perf_counter"),
        ("time", "utc_iso") => Some("time_utc_iso"),
        ("time", "format_utc" | "strftime") => Some("time_format_utc"),

        ("tempfile", "gettempdir") => Some("tempfile_gettempdir"),
        ("tempfile", "mkstemp") => Some("tempfile_mkstemp"),
        ("tempfile", "mkdtemp") => Some("tempfile_mkdtemp"),
        ("tempfile", "write_temp") => Some("tempfile_write_temp"),
        ("tempfile", "cleanup") => Some("tempfile_cleanup"),

        ("pdb", "set_trace" | "breakpoint") => Some("breakpoint"),

        ("math", "sin") => Some("math_sin"),
        ("math", "cos") => Some("math_cos"),
        ("math", "tan") => Some("math_tan"),
        ("math", "sqrt") => Some("math_sqrt"),
        ("math", "pow") => Some("math_pow"),
        ("math", "log") => Some("math_log"),
        ("math", "log10") => Some("math_log10"),
        ("math", "exp") => Some("math_exp"),
        ("math", "floor") => Some("math_floor"),
        ("math", "ceil") => Some("math_ceil"),
        ("math", "round") => Some("math_round"),
        ("math", "fabs") => Some("math_fabs"),
        ("math", "pi") => Some("math_pi"),
        ("math", "e") => Some("math_e"),

        ("re", "is_match" | "match") => Some("re_is_match"),
        ("re", "find" | "search") => Some("re_find"),
        ("re", "replace" | "sub") => Some("re_replace"),
        ("re", "split") => Some("re_split"),

        ("datetime", "now_utc" | "utcnow") => Some("dt_now_utc"),
        ("datetime", "today") => Some("dt_today"),
        ("datetime", "timestamp") => Some("dt_timestamp"),
        ("datetime", "from_timestamp" | "utcfromtimestamp") => Some("dt_from_timestamp"),

        ("logging", "set_level") => Some("log_set_level"),
        ("logging", "debug") => Some("log_debug"),
        ("logging", "info") => Some("log_info"),
        ("logging", "warn" | "warning") => Some("log_warn"),
        ("logging", "error") => Some("log_error"),

        ("pathlib", "join") => Some("path_join"),
        ("pathlib", "basename" | "name") => Some("path_basename"),
        ("pathlib", "dirname" | "parent") => Some("path_dirname"),
        ("pathlib", "ext" | "suffix") => Some("path_ext"),
        ("pathlib", "abs" | "resolve") => Some("path_abs"),
        ("pathlib", "is_abs") => Some("path_is_abs"),
        ("pathlib", "exists") => Some("fs_exists"),
        ("pathlib", "is_file") => Some("fs_is_file"),
        ("pathlib", "is_dir") => Some("fs_is_dir"),
        ("pathlib", "read_text") => Some("fs_read"),
        ("pathlib", "write_text") => Some("fs_write"),
        ("pathlib", "mkdir") => Some("fs_mkdir_all"),
        ("pathlib", "unlink") => Some("fs_remove"),

        ("sys", "argv") => Some("os_args"),
        ("sys", "argc") => Some("os_argc"),
        ("sys", "exit") => Some("os_exit"),
        ("sys", "platform") => Some("os_name"),
        ("sys", "arch") => Some("os_arch"),
        ("sys", "cpu_count") => Some("cpu_count"),

        ("hashlib", "sha256") => Some("hash_sha256"),
        ("hashlib", "sha512") => Some("hash_sha512"),
        ("hashlib", "hmac_sha256") => Some("hash_hmac_sha256"),

        ("secrets", "token_hex") => Some("secrets_token_hex"),
        ("secrets", "randbelow") => Some("secrets_randbelow"),

        ("base64", "b64encode" | "encode") => Some("b64_encode"),
        ("base64", "b64decode" | "decode") => Some("b64_decode"),
        ("base64", "urlsafe_b64encode" | "urlsafe_encode") => Some("b64_urlsafe_encode"),
        ("base64", "urlsafe_b64decode" | "urlsafe_decode") => Some("b64_urlsafe_decode"),

        ("urllib", "quote" | "urlencode") => Some("url_quote"),
        ("urllib", "unquote" | "urldecode") => Some("url_unquote"),

        ("csv", "parse_row") => Some("csv_parse_row"),
        ("csv", "format_row") => Some("csv_format_row"),

        ("zlib", "compress") => Some("zlib_compress_b64"),
        ("zlib", "decompress") => Some("zlib_decompress_b64"),

        ("http", "get") => Some("http_get"),
        ("http", "post") => Some("http_post"),
        ("http", "respond") => Some("http_respond"),

        ("uuid", "uuid4" | "v4") => Some("uuid_v4"),
        ("uuid", "uuid7" | "v7") => Some("uuid_v7"),

        ("subprocess", "run_stdout" | "check_output") => Some("subproc_run_stdout"),
        ("subprocess", "run_status" | "call") => Some("subproc_run_status"),

        ("unittest", "assert_true") => Some("test_assert_true"),
        ("unittest", "assert_eq_int") => Some("test_assert_eq_int"),
        ("unittest", "assert_eq_str") => Some("test_assert_eq_str"),
        ("unittest", "summary") => Some("test_summary"),

        ("sqlite3", "connect" | "open") => Some("sqlite_open"),
        ("sqlite3", "execute") => Some("sqlite_execute"),
        ("sqlite3", "query_int") => Some("sqlite_query_int"),
        ("sqlite3", "query_str") => Some("sqlite_query_str"),
        ("sqlite3", "close") => Some("sqlite_close"),
        _ => None,
    }
}

fn resolve_type(
    te: &TypeExpr,
    struct_ids: &HashMap<String, usize>,
    enum_ids: &HashMap<String, usize>,
) -> Result<Ty, TypeError> {
    match te.name.as_str() {
        "int" | "i8" | "i16" | "i32" | "i64" | "isize" => Ok(Ty::I64),
        "u8" | "u16" | "u32" | "u64" | "usize" | "byte" => Ok(Ty::I64),
        "char" => Ok(Ty::I64),
        "float" | "f32" | "f64" => Ok(Ty::F64),
        "bool" => Ok(Ty::Bool),
        "str" => Ok(Ty::Str),
        "void" | "None" => Ok(Ty::Void),
        "bytes" | "Bytes" => Ok(Ty::List(Box::new(Ty::I64))),
        "List" if te.args.len() == 1 => {
            let elem = resolve_type(&te.args[0], struct_ids, enum_ids)?;
            Ok(Ty::List(Box::new(elem)))
        }
        "Dict" if te.args.len() == 2 => {
            let k = resolve_type(&te.args[0], struct_ids, enum_ids)?;
            let v = resolve_type(&te.args[1], struct_ids, enum_ids)?;
            Ok(Ty::Dict(Box::new(k), Box::new(v)))
        }
        "Option" if te.args.len() == 1 => {
            let inner = resolve_type(&te.args[0], struct_ids, enum_ids)?;
            Ok(Ty::Option(Box::new(inner)))
        }
        "Result" if te.args.len() == 2 => {
            let ok = resolve_type(&te.args[0], struct_ids, enum_ids)?;
            let err = resolve_type(&te.args[1], struct_ids, enum_ids)?;
            Ok(Ty::Result(Box::new(ok), Box::new(err)))
        }
        "Task" if te.args.len() == 1 => {
            let inner = resolve_type(&te.args[0], struct_ids, enum_ids)?;
            Ok(Ty::Task(Box::new(inner)))
        }
        other => {
            if let Some(&sid) = struct_ids.get(other) {
                Ok(Ty::Struct(sid))
            } else if let Some(&eid) = enum_ids.get(other) {
                Ok(Ty::Enum(eid))
            } else {
                Err(TypeError {
                    message: format!("unknown type '{}'", other),
                    span: te.span,
                })
            }
        }
    }
}

fn check_fn(f: &HirFn, ctx: &CheckCtx<'_>, mono: &mut MonoState) -> Result<TypedFn, TypeError> {
    let sig = mono.fns[&f.name].clone();
    let mut scopes: Vec<HashMap<String, VarInfo>> = vec![HashMap::new()];
    let mut typed_params = Vec::with_capacity(f.params.len());

    for ((pname, pown, _, _), pty) in f.params.iter().zip(sig.params.iter()) {
        scopes[0].insert(
            pname.clone(),
            VarInfo {
                ty: pty.clone(),
                mutable: matches!(pown, Ownership::MutRef),
            },
        );
        typed_params.push((pname.clone(), *pown, pty.clone()));
    }

    let mut typed_contracts = Vec::with_capacity(f.contracts.len());
    for c in &f.contracts {
        match c {
            HirContract::Requires(e, span) => {
                let te = check_expr(e, &scopes, ctx, mono)?;
                if te.ty != Ty::Bool {
                    return Err(TypeError {
                        message: format!("requires contract must be bool, found {}", te.ty),
                        span: *span,
                    });
                }
                typed_contracts.push(TypedContract::Requires(te, *span));
            }
            HirContract::Ensures(e, span) => {
                scopes.push(HashMap::new());
                if sig.ret != Ty::Void {
                    scopes.last_mut().unwrap().insert(
                        "result".to_string(),
                        VarInfo {
                            ty: sig.ret.clone(),
                            mutable: false,
                        },
                    );
                }
                let te = check_expr(e, &scopes, ctx, mono);
                scopes.pop();
                let te = te?;
                if te.ty != Ty::Bool {
                    return Err(TypeError {
                        message: format!("ensures contract must be bool, found {}", te.ty),
                        span: *span,
                    });
                }
                typed_contracts.push(TypedContract::Ensures(te, *span));
            }
        }
    }

    let body = check_block(&f.body, &sig.ret, &[], &mut scopes, ctx, mono)?;

    Ok(TypedFn {
        exported: f.exported,
        is_async: f.is_async,
        name: f.name.clone(),
        params: typed_params,
        ret_type: sig.ret,
        contracts: typed_contracts,
        body,
        span: f.span,
    })
}

fn lookup_var(scopes: &[HashMap<String, VarInfo>], name: &str) -> Option<VarInfo> {
    for scope in scopes.iter().rev() {
        if let Some(info) = scope.get(name) {
            return Some(info.clone());
        }
    }
    None
}

fn check_block(
    stmts: &[HirStmt],
    expected_ret: &Ty,
    loop_labels: &[Option<String>],
    scopes: &mut Vec<HashMap<String, VarInfo>>,
    ctx: &CheckCtx<'_>,
    mono: &mut MonoState,
) -> Result<Vec<TypedStmt>, TypeError> {
    scopes.push(HashMap::new());
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        out.push(check_stmt(s, expected_ret, loop_labels, scopes, ctx, mono)?);
    }
    scopes.pop();
    Ok(out)
}

fn check_stmt(
    stmt: &HirStmt,
    expected_ret: &Ty,
    loop_labels: &[Option<String>],
    scopes: &mut Vec<HashMap<String, VarInfo>>,
    ctx: &CheckCtx<'_>,
    mono: &mut MonoState,
) -> Result<TypedStmt, TypeError> {
    match stmt {
        HirStmt::Let {
            name,
            mutable,
            ty,
            value,
            span,
        } => {
            let ann = if let Some(te) = ty {
                Some(resolve_type(te, ctx.struct_ids, ctx.enum_ids)?)
            } else {
                None
            };
            let mut val = check_expr_with_expected(value, ann.as_ref(), expected_ret, scopes, ctx, mono)?;
            let final_ty = if let Some(ann) = ann {
                if (matches!(ann, Ty::List(_))
                    && matches!(&val.kind, TypedExprKind::ListLit(elems) if elems.is_empty()))
                    || (matches!(ann, Ty::Dict(_, _))
                        && (matches!(&val.kind, TypedExprKind::Call { callee, args } if callee == "dict_new" && args.is_empty())
                            || matches!(&val.kind, TypedExprKind::DictLit(entries) if entries.is_empty())))
                {
                    val.ty = ann.clone();
                } else if ann != val.ty {
                    return Err(TypeError {
                        message: format!(
                            "type mismatch in let '{}': expected {}, found {}",
                            name, ann, val.ty
                        ),
                        span: *span,
                    });
                }
                ann
            } else {
                val.ty.clone()
            };
            scopes.last_mut().unwrap().insert(
                name.clone(),
                VarInfo {
                    ty: final_ty.clone(),
                    mutable: *mutable,
                },
            );
            Ok(TypedStmt::Let {
                name: name.clone(),
                ty: final_ty,
                value: val,
                span: *span,
            })
        }
        HirStmt::Assign {
            target,
            value,
            span,
        } => {
            if ctx.consts.contains_key(target) && lookup_var(scopes, target).is_none() {
                return Err(TypeError {
                    message: format!("cannot assign to constant '{}'", target),
                    span: *span,
                });
            }
            let info = lookup_var(scopes, target).ok_or_else(|| TypeError {
                message: format!("undefined variable '{}'", target),
                span: *span,
            })?;
            if !info.mutable {
                return Err(TypeError {
                    message: format!("cannot assign to immutable variable '{}'", target),
                    span: *span,
                });
            }
            let val = check_expr_with_expected(value, Some(&info.ty), expected_ret, scopes, ctx, mono)?;
            if val.ty != info.ty {
                return Err(TypeError {
                    message: format!(
                        "type mismatch in assignment to '{}': expected {}, found {}",
                        target, info.ty, val.ty
                    ),
                    span: *span,
                });
            }
            Ok(TypedStmt::Assign {
                target: target.clone(),
                value: val,
                span: *span,
            })
        }
        HirStmt::FieldAssign {
            target,
            field,
            value,
            span,
        } => {
            if let HirExpr::Var(vname, vspan) = target {
                if let Some(info) = lookup_var(scopes, vname) {
                    if !info.mutable {
                        return Err(TypeError {
                            message: format!("cannot mutate field on immutable variable '{}'", vname),
                            span: *vspan,
                        });
                    }
                }
            }
            let ttarget = check_expr(target, scopes, ctx, mono)?;
            let Ty::Struct(sid) = ttarget.ty else {
                return Err(TypeError {
                    message: format!("cannot assign field '{}' on type {}", field, ttarget.ty),
                    span: *span,
                });
            };
            let sdef = &ctx.structs[sid];
            let Some((fidx, (_, fty))) = sdef
                .fields
                .iter()
                .enumerate()
                .find(|(_, (fname, _))| fname == field)
            else {
                return Err(TypeError {
                    message: format!("struct '{}' has no field '{}'", sdef.name, field),
                    span: *span,
                });
            };
            let tval = check_expr(value, scopes, ctx, mono)?;
            if tval.ty != *fty {
                return Err(TypeError {
                    message: format!(
                        "type mismatch in field '{}.{}': expected {}, found {}",
                        sdef.name, field, fty, tval.ty
                    ),
                    span: *span,
                });
            }
            Ok(TypedStmt::FieldAssign {
                target: ttarget,
                struct_id: sid,
                field_idx: fidx,
                value: tval,
                span: *span,
            })
        }
        HirStmt::IndexAssign {
            target,
            index,
            value,
            span,
        } => {
            let ttarget = check_expr(target, scopes, ctx, mono)?;
            let Ty::List(elem_ty) = &ttarget.ty else {
                return Err(TypeError {
                    message: format!("cannot index-assign into type {}", ttarget.ty),
                    span: *span,
                });
            };
            let tidx = check_expr(index, scopes, ctx, mono)?;
            if tidx.ty != Ty::I64 {
                return Err(TypeError {
                    message: format!("list index must be int, found {}", tidx.ty),
                    span: tidx.span,
                });
            }
            let tval = check_expr(value, scopes, ctx, mono)?;
            if tval.ty != **elem_ty {
                return Err(TypeError {
                    message: format!(
                        "{} element must be {}, found {}",
                        ttarget.ty, elem_ty, tval.ty
                    ),
                    span: tval.span,
                });
            }
            Ok(TypedStmt::IndexAssign {
                target: ttarget,
                index: tidx,
                value: tval,
                bounds_checked: true,
                span: *span,
            })
        }
        HirStmt::Break(label, span) => {
            if let Some(lbl) = label {
                if !loop_labels.iter().any(|l| l.as_deref() == Some(lbl.as_str())) {
                    return Err(TypeError {
                        message: format!("unknown loop label '{}' in `break`", lbl),
                        span: *span,
                    });
                }
            } else if loop_labels.is_empty() {
                return Err(TypeError {
                    message: "`break` used outside of a loop".to_string(),
                    span: *span,
                });
            }
            Ok(TypedStmt::Break(label.clone(), *span))
        }
        HirStmt::Continue(label, span) => {
            if let Some(lbl) = label {
                if !loop_labels.iter().any(|l| l.as_deref() == Some(lbl.as_str())) {
                    return Err(TypeError {
                        message: format!("unknown loop label '{}' in `continue`", lbl),
                        span: *span,
                    });
                }
            } else if loop_labels.is_empty() {
                return Err(TypeError {
                    message: "`continue` used outside of a loop".to_string(),
                    span: *span,
                });
            }
            Ok(TypedStmt::Continue(label.clone(), *span))
        }
        HirStmt::Return { value, span } => {
            let typed_val = match value {
                Some(e) => {
                    let te = check_expr_with_expected(
                        e,
                        Some(expected_ret),
                        expected_ret,
                        scopes,
                        ctx,
                        mono,
                    )?;
                    if te.ty != *expected_ret {
                        return Err(TypeError {
                            message: format!(
                                "return type mismatch: expected {}, found {}",
                                expected_ret, te.ty
                            ),
                            span: *span,
                        });
                    }
                    Some(te)
                }
                None => {
                    if *expected_ret != Ty::Void {
                        return Err(TypeError {
                            message: format!("expected return value of type {}", expected_ret),
                            span: *span,
                        });
                    }
                    None
                }
            };
            Ok(TypedStmt::Return {
                value: typed_val,
                span: *span,
            })
        }
        HirStmt::If {
            cond,
            then_body,
            else_body,
            span,
        } => {
            let tcond = check_expr(cond, scopes, ctx, mono)?;
            if tcond.ty != Ty::Bool {
                return Err(TypeError {
                    message: format!("if condition must be bool, found {}", tcond.ty),
                    span: tcond.span,
                });
            }
            let tthen = check_block(then_body, expected_ret, loop_labels, scopes, ctx, mono)?;
            let telse = check_block(else_body, expected_ret, loop_labels, scopes, ctx, mono)?;
            Ok(TypedStmt::If {
                cond: tcond,
                then_body: tthen,
                else_body: telse,
                span: *span,
            })
        }
        HirStmt::While {
            label,
            cond,
            body,
            span,
        } => {
            let tcond = check_expr(cond, scopes, ctx, mono)?;
            if tcond.ty != Ty::Bool {
                return Err(TypeError {
                    message: format!("while condition must be bool, found {}", tcond.ty),
                    span: tcond.span,
                });
            }
            let mut next_labels = loop_labels.to_vec();
            next_labels.push(label.clone());
            let tbody = check_block(body, expected_ret, &next_labels, scopes, ctx, mono)?;
            Ok(TypedStmt::While {
                label: label.clone(),
                cond: tcond,
                body: tbody,
                span: *span,
            })
        }
        HirStmt::Match {
            scrutinee,
            arms,
            span,
        } => {
            if arms.is_empty() {
                return Err(TypeError {
                    message: "match statement must have at least one case arm".to_string(),
                    span: *span,
                });
            }
            let tscrut = check_expr_with_expected(scrutinee, None, expected_ret, scopes, ctx, mono)?;
            let mut has_wildcard = false;
            let mut covered_tags: HashSet<usize> = HashSet::new();
            let mut covered_bools: HashSet<bool> = HashSet::new();
            let mut tarms = Vec::with_capacity(arms.len());

            for arm in arms {
                let tpat = check_pattern(&arm.pattern, &tscrut.ty, ctx)?;
                match &tpat {
                    TypedPattern::Wildcard => has_wildcard = true,
                    TypedPattern::Variant { tag, .. } => {
                        covered_tags.insert(*tag);
                    }
                    TypedPattern::Bool(b) => {
                        covered_bools.insert(*b);
                    }
                    _ => {}
                }
                scopes.push(HashMap::new());
                if let TypedPattern::Variant { bindings, .. } = &tpat {
                    for (bname, bty) in bindings {
                        if bname != "_" {
                            scopes.last_mut().unwrap().insert(
                                bname.clone(),
                                VarInfo {
                                    ty: bty.clone(),
                                    mutable: false,
                                },
                            );
                        }
                    }
                }
                let tbody = check_block(&arm.body, expected_ret, loop_labels, scopes, ctx, mono)?;
                scopes.pop();
                tarms.push(TypedMatchArm {
                    pattern: tpat,
                    body: tbody,
                    span: arm.span,
                });
            }

            if !has_wildcard {
                match &tscrut.ty {
                    Ty::Enum(eid) => {
                        let edef = &ctx.enums[*eid];
                        for (idx, (vname, _)) in edef.variants.iter().enumerate() {
                            if !covered_tags.contains(&idx) {
                                return Err(TypeError {
                                    message: format!(
                                        "non-exhaustive match on enum '{}': missing variant '{}'",
                                        edef.name, vname
                                    ),
                                    span: *span,
                                });
                            }
                        }
                    }
                    Ty::Option(_) => {
                        if !covered_tags.contains(&0) || !covered_tags.contains(&1) {
                            return Err(TypeError {
                                message: "non-exhaustive match on Option: must cover both None and Some(_)".to_string(),
                                span: *span,
                            });
                        }
                    }
                    Ty::Result(_, _) => {
                        if !covered_tags.contains(&0) || !covered_tags.contains(&1) {
                            return Err(TypeError {
                                message: "non-exhaustive match on Result: must cover both Ok(_) and Err(_)".to_string(),
                                span: *span,
                            });
                        }
                    }
                    Ty::Bool => {
                        if !covered_bools.contains(&true) || !covered_bools.contains(&false) {
                            return Err(TypeError {
                                message: "non-exhaustive match on bool: must cover both true and false".to_string(),
                                span: *span,
                            });
                        }
                    }
                    other => {
                        return Err(TypeError {
                            message: format!(
                                "non-exhaustive match on type {}: add a `case _:` wildcard arm",
                                other
                            ),
                            span: *span,
                        });
                    }
                }
            }

            Ok(TypedStmt::Match {
                scrutinee: tscrut,
                arms: tarms,
                span: *span,
            })
        }
        HirStmt::ExprStmt { expr, span } => {
            let texpr = check_expr_with_expected(expr, None, expected_ret, scopes, ctx, mono)?;
            Ok(TypedStmt::ExprStmt {
                expr: texpr,
                span: *span,
            })
        }
    }
}

fn check_pattern(
    pat: &Pattern,
    scrut_ty: &Ty,
    ctx: &CheckCtx<'_>,
) -> Result<TypedPattern, TypeError> {
    match pat {
        Pattern::Wildcard(_) => Ok(TypedPattern::Wildcard),
        Pattern::Int(v, s) => {
            if *scrut_ty != Ty::I64 {
                return Err(TypeError {
                    message: format!("integer pattern cannot match type {}", scrut_ty),
                    span: *s,
                });
            }
            Ok(TypedPattern::Int(*v))
        }
        Pattern::Bool(b, s) => {
            if *scrut_ty != Ty::Bool {
                return Err(TypeError {
                    message: format!("bool pattern cannot match type {}", scrut_ty),
                    span: *s,
                });
            }
            Ok(TypedPattern::Bool(*b))
        }
        Pattern::Str(st, s) => {
            if *scrut_ty != Ty::Str {
                return Err(TypeError {
                    message: format!("string pattern cannot match type {}", scrut_ty),
                    span: *s,
                });
            }
            Ok(TypedPattern::Str(st.clone()))
        }
        Pattern::Variant {
            enum_name,
            variant,
            bindings,
            span,
        } => match scrut_ty {
            Ty::Enum(eid) => {
                let edef = &ctx.enums[*eid];
                if let Some(en) = enum_name {
                    if en != &edef.name {
                        return Err(TypeError {
                            message: format!(
                                "pattern enum '{}' does not match scrutinee enum '{}'",
                                en, edef.name
                            ),
                            span: *span,
                        });
                    }
                }
                let Some((tag, (_, field_tys))) = edef
                    .variants
                    .iter()
                    .enumerate()
                    .find(|(_, (vname, _))| vname == variant)
                else {
                    return Err(TypeError {
                        message: format!("enum '{}' has no variant '{}'", edef.name, variant),
                        span: *span,
                    });
                };
                if bindings.len() != field_tys.len() {
                    return Err(TypeError {
                        message: format!(
                            "variant '{}.{}' expects {} bindings, got {}",
                            edef.name,
                            variant,
                            field_tys.len(),
                            bindings.len()
                        ),
                        span: *span,
                    });
                }
                let typed_bindings = bindings
                    .iter()
                    .cloned()
                    .zip(field_tys.iter().cloned())
                    .collect();
                Ok(TypedPattern::Variant {
                    tag,
                    bindings: typed_bindings,
                })
            }
            Ty::Option(inner) => {
                if enum_name.is_some() {
                    return Err(TypeError {
                        message: "Option patterns use `None` or `Some(x)` without qualifier"
                            .to_string(),
                        span: *span,
                    });
                }
                match variant.as_str() {
                    "None" => {
                        if !bindings.is_empty() {
                            return Err(TypeError {
                                message: "`None` takes no bindings".to_string(),
                                span: *span,
                            });
                        }
                        Ok(TypedPattern::Variant {
                            tag: 0,
                            bindings: vec![],
                        })
                    }
                    "Some" => {
                        if bindings.len() != 1 {
                            return Err(TypeError {
                                message: format!("`Some` expects 1 binding, got {}", bindings.len()),
                                span: *span,
                            });
                        }
                        Ok(TypedPattern::Variant {
                            tag: 1,
                            bindings: vec![(bindings[0].clone(), (**inner).clone())],
                        })
                    }
                    other => Err(TypeError {
                        message: format!("Option has no variant '{}'", other),
                        span: *span,
                    }),
                }
            }
            Ty::Result(ok_ty, err_ty) => {
                if enum_name.is_some() {
                    return Err(TypeError {
                        message: "Result patterns use `Ok(x)` or `Err(e)` without qualifier"
                            .to_string(),
                        span: *span,
                    });
                }
                match variant.as_str() {
                    "Ok" => {
                        if bindings.len() != 1 {
                            return Err(TypeError {
                                message: format!("`Ok` expects 1 binding, got {}", bindings.len()),
                                span: *span,
                            });
                        }
                        Ok(TypedPattern::Variant {
                            tag: 0,
                            bindings: vec![(bindings[0].clone(), (**ok_ty).clone())],
                        })
                    }
                    "Err" => {
                        if bindings.len() != 1 {
                            return Err(TypeError {
                                message: format!("`Err` expects 1 binding, got {}", bindings.len()),
                                span: *span,
                            });
                        }
                        Ok(TypedPattern::Variant {
                            tag: 1,
                            bindings: vec![(bindings[0].clone(), (**err_ty).clone())],
                        })
                    }
                    other => Err(TypeError {
                        message: format!("Result has no variant '{}'", other),
                        span: *span,
                    }),
                }
            }
            other => Err(TypeError {
                message: format!("variant pattern '{}' cannot match type {}", variant, other),
                span: *span,
            }),
        },
    }
}

fn check_expr(
    expr: &HirExpr,
    scopes: &[HashMap<String, VarInfo>],
    ctx: &CheckCtx<'_>,
    mono: &mut MonoState,
) -> Result<TypedExpr, TypeError> {
    check_expr_with_expected(expr, None, &Ty::Void, scopes, ctx, mono)
}

fn check_expr_with_expected(
    expr: &HirExpr,
    expected: Option<&Ty>,
    fn_ret: &Ty,
    scopes: &[HashMap<String, VarInfo>],
    ctx: &CheckCtx<'_>,
    mono: &mut MonoState,
) -> Result<TypedExpr, TypeError> {
    match expr {
        HirExpr::Int(v, s) => Ok(TypedExpr {
            kind: TypedExprKind::Int(*v),
            ty: Ty::I64,
            span: *s,
        }),
        HirExpr::Float(v, s) => Ok(TypedExpr {
            kind: TypedExprKind::Float(*v),
            ty: Ty::F64,
            span: *s,
        }),
        HirExpr::Bool(v, s) => Ok(TypedExpr {
            kind: TypedExprKind::Bool(*v),
            ty: Ty::Bool,
            span: *s,
        }),
        HirExpr::Str(v, s) => Ok(TypedExpr {
            kind: TypedExprKind::Str(v.clone()),
            ty: Ty::Str,
            span: *s,
        }),
        HirExpr::NoneLit(s) => {
            if let Some(Ty::Option(inner)) = expected {
                Ok(TypedExpr {
                    kind: TypedExprKind::EnumInit {
                        tag: 0,
                        args: vec![],
                    },
                    ty: Ty::Option(inner.clone()),
                    span: *s,
                })
            } else {
                Err(TypeError {
                    message: "cannot infer type for `None`; add an Option[T] type annotation"
                        .to_string(),
                    span: *s,
                })
            }
        }
        HirExpr::Var(name, s) => {
            if let Some(info) = lookup_var(scopes, name) {
                return Ok(TypedExpr {
                    kind: TypedExprKind::Var(name.clone()),
                    ty: info.ty,
                    span: *s,
                });
            }
            if let Some((_, cval)) = ctx.consts.get(name) {
                return Ok(cval.to_typed_expr(*s));
            }
            Err(TypeError {
                message: format!("undefined variable '{}'", name),
                span: *s,
            })
        }
        HirExpr::ListLit(elems, s) => {
            if elems.is_empty() {
                return Ok(TypedExpr {
                    kind: TypedExprKind::ListLit(vec![]),
                    ty: Ty::List(Box::new(Ty::I64)),
                    span: *s,
                });
            }
            let first = check_expr(&elems[0], scopes, ctx, mono)?;
            let elem_ty = first.ty.clone();
            let mut telems = Vec::with_capacity(elems.len());
            telems.push(first);
            for e in &elems[1..] {
                let te = check_expr(e, scopes, ctx, mono)?;
                if te.ty != elem_ty {
                    return Err(TypeError {
                        message: format!(
                            "List[{}] element must be {}, found {}",
                            elem_ty, elem_ty, te.ty
                        ),
                        span: te.span,
                    });
                }
                telems.push(te);
            }
            Ok(TypedExpr {
                kind: TypedExprKind::ListLit(telems),
                ty: Ty::List(Box::new(elem_ty)),
                span: *s,
            })
        }
        HirExpr::DictLit(entries, s) => {
            if entries.is_empty() {
                let ty = match expected {
                    Some(Ty::Dict(_, _)) => expected.unwrap().clone(),
                    _ => Ty::Dict(Box::new(Ty::Str), Box::new(Ty::I64)),
                };
                return Ok(TypedExpr {
                    kind: TypedExprKind::DictLit(vec![]),
                    ty,
                    span: *s,
                });
            }
            let (first_k_raw, first_v_raw) = &entries[0];
            let first_k = check_expr(first_k_raw, scopes, ctx, mono)?;
            let first_v = check_expr(first_v_raw, scopes, ctx, mono)?;
            let k_ty = first_k.ty.clone();
            let v_ty = first_v.ty.clone();
            let mut tentries = Vec::with_capacity(entries.len());
            tentries.push((first_k, first_v));
            for (k_raw, v_raw) in &entries[1..] {
                let tk = check_expr(k_raw, scopes, ctx, mono)?;
                if tk.ty != k_ty {
                    return Err(TypeError {
                        message: format!(
                            "Dict[{}, {}] key must be {}, found {}",
                            k_ty, v_ty, k_ty, tk.ty
                        ),
                        span: tk.span,
                    });
                }
                let tv = check_expr(v_raw, scopes, ctx, mono)?;
                if tv.ty != v_ty {
                    return Err(TypeError {
                        message: format!(
                            "Dict[{}, {}] value must be {}, found {}",
                            k_ty, v_ty, v_ty, tv.ty
                        ),
                        span: tv.span,
                    });
                }
                tentries.push((tk, tv));
            }
            Ok(TypedExpr {
                kind: TypedExprKind::DictLit(tentries),
                ty: Ty::Dict(Box::new(k_ty), Box::new(v_ty)),
                span: *s,
            })
        }
        HirExpr::Index {
            target,
            index,
            span,
        } => {
            let ttarget = check_expr(target, scopes, ctx, mono)?;
            let Ty::List(elem_ty) = &ttarget.ty else {
                return Err(TypeError {
                    message: format!("cannot index into type {}", ttarget.ty),
                    span: *span,
                });
            };
            let tidx = check_expr(index, scopes, ctx, mono)?;
            if tidx.ty != Ty::I64 {
                return Err(TypeError {
                    message: format!("list index must be int, found {}", tidx.ty),
                    span: tidx.span,
                });
            }
            let res_ty = (**elem_ty).clone();
            Ok(TypedExpr {
                kind: TypedExprKind::Index {
                    target: Box::new(ttarget),
                    index: Box::new(tidx),
                    bounds_checked: true,
                },
                ty: res_ty,
                span: *span,
            })
        }
        HirExpr::MethodCall {
            target,
            method,
            args,
            span,
        } => {
            if let HirExpr::Var(enum_name, _) = target.as_ref() {
                if lookup_var(scopes, enum_name).is_none() {
                    if let Some(&eid) = ctx.enum_ids.get(enum_name) {
                        let edef = &ctx.enums[eid];
                        let Some((tag, (_, field_tys))) = edef
                            .variants
                            .iter()
                            .enumerate()
                            .find(|(_, (vname, _))| vname == method)
                        else {
                            return Err(TypeError {
                                message: format!("enum '{}' has no variant '{}'", enum_name, method),
                                span: *span,
                            });
                        };
                        if args.len() != field_tys.len() {
                            return Err(TypeError {
                                message: format!(
                                    "variant '{}.{}' expects {} args, got {}",
                                    enum_name,
                                    method,
                                    field_tys.len(),
                                    args.len()
                                ),
                                span: *span,
                            });
                        }
                        let mut targs = Vec::with_capacity(args.len());
                        for (arg, expected_ty) in args.iter().zip(field_tys.iter()) {
                            let targ = check_expr_with_expected(
                                arg,
                                Some(expected_ty),
                                fn_ret,
                                scopes,
                                ctx,
                                mono,
                            )?;
                            if targ.ty != *expected_ty {
                                return Err(TypeError {
                                    message: format!(
                                        "variant '{}.{}' expects {}, found {}",
                                        enum_name, method, expected_ty, targ.ty
                                    ),
                                    span: targ.span,
                                });
                            }
                            targs.push(targ);
                        }
                        return Ok(TypedExpr {
                            kind: TypedExprKind::EnumInit { tag, args: targs },
                            ty: Ty::Enum(eid),
                            span: *span,
                        });
                    }
                    if ctx.imported_stdlib.contains(enum_name) {
                        let mapped = resolve_stdlib_fn(enum_name, method).ok_or_else(|| TypeError {
                            message: format!("stdlib module '{}' has no function '{}'", enum_name, method),
                            span: *span,
                        })?;
                        return check_expr_with_expected(
                            &HirExpr::Call {
                                callee: mapped.to_string(),
                                args: args.clone(),
                                span: *span,
                            },
                            expected,
                            fn_ret,
                            scopes,
                            ctx,
                            mono,
                        );
                    }
                }
            }
            let ttarget = check_expr_with_expected(target, None, fn_ret, scopes, ctx, mono)?;
            match (&ttarget.ty, method.as_str()) {
                (Ty::Option(_), "is_some" | "is_none") if args.is_empty() => Ok(TypedExpr {
                    kind: TypedExprKind::MethodCall {
                        target: Box::new(ttarget),
                        method: method.clone(),
                        args: vec![],
                    },
                    ty: Ty::Bool,
                    span: *span,
                }),
                (Ty::Option(inner), "unwrap_or") if args.len() == 1 => {
                    let einner = (**inner).clone();
                    let targ = check_expr_with_expected(
                        &args[0],
                        Some(&einner),
                        fn_ret,
                        scopes,
                        ctx,
                        mono,
                    )?;
                    if targ.ty != einner {
                        return Err(TypeError {
                            message: format!(
                                "Option.unwrap_or() expects {}, found {}",
                                einner, targ.ty
                            ),
                            span: targ.span,
                        });
                    }
                    Ok(TypedExpr {
                        kind: TypedExprKind::MethodCall {
                            target: Box::new(ttarget),
                            method: method.clone(),
                            args: vec![targ],
                        },
                        ty: einner,
                        span: *span,
                    })
                }
                (Ty::Result(_, _), "is_ok" | "is_err") if args.is_empty() => Ok(TypedExpr {
                    kind: TypedExprKind::MethodCall {
                        target: Box::new(ttarget),
                        method: method.clone(),
                        args: vec![],
                    },
                    ty: Ty::Bool,
                    span: *span,
                }),
                (Ty::Result(ok_ty, _), "unwrap_or") if args.len() == 1 => {
                    let eok = (**ok_ty).clone();
                    let targ = check_expr_with_expected(
                        &args[0],
                        Some(&eok),
                        fn_ret,
                        scopes,
                        ctx,
                        mono,
                    )?;
                    if targ.ty != eok {
                        return Err(TypeError {
                            message: format!(
                                "Result.unwrap_or() expects {}, found {}",
                                eok, targ.ty
                            ),
                            span: targ.span,
                        });
                    }
                    Ok(TypedExpr {
                        kind: TypedExprKind::MethodCall {
                            target: Box::new(ttarget),
                            method: method.clone(),
                            args: vec![targ],
                        },
                        ty: eok,
                        span: *span,
                    })
                }
                (Ty::List(_), "len") if args.is_empty() => Ok(TypedExpr {
                    kind: TypedExprKind::MethodCall {
                        target: Box::new(ttarget),
                        method: method.clone(),
                        args: vec![],
                    },
                    ty: Ty::I64,
                    span: *span,
                }),
                (Ty::List(elem_ty), "push") if args.len() == 1 => {
                    let expected = (**elem_ty).clone();
                    let targ = check_expr(&args[0], scopes, ctx, mono)?;
                    if targ.ty != expected {
                        return Err(TypeError {
                            message: format!("push() expects {}, found {}", expected, targ.ty),
                            span: targ.span,
                        });
                    }
                    Ok(TypedExpr {
                        kind: TypedExprKind::MethodCall {
                            target: Box::new(ttarget),
                            method: method.clone(),
                            args: vec![targ],
                        },
                        ty: Ty::Void,
                        span: *span,
                    })
                }
                (Ty::Dict(k_ty, v_ty), "set") if args.len() == 2 => {
                    let ek = (**k_ty).clone();
                    let ev = (**v_ty).clone();
                    let k = check_expr(&args[0], scopes, ctx, mono)?;
                    let v = check_expr(&args[1], scopes, ctx, mono)?;
                    if k.ty != ek || v.ty != ev {
                        return Err(TypeError {
                            message: format!(
                                "Dict.set(k, v) expects ({}, {}), found ({}, {})",
                                ek, ev, k.ty, v.ty
                            ),
                            span: *span,
                        });
                    }
                    Ok(TypedExpr {
                        kind: TypedExprKind::MethodCall {
                            target: Box::new(ttarget),
                            method: method.clone(),
                            args: vec![k, v],
                        },
                        ty: Ty::Void,
                        span: *span,
                    })
                }
                (Ty::Dict(k_ty, v_ty), "get") if args.len() == 1 => {
                    let ek = (**k_ty).clone();
                    let ev = (**v_ty).clone();
                    let k = check_expr(&args[0], scopes, ctx, mono)?;
                    if k.ty != ek {
                        return Err(TypeError {
                            message: format!("Dict.get(k) expects {}, found {}", ek, k.ty),
                            span: k.span,
                        });
                    }
                    Ok(TypedExpr {
                        kind: TypedExprKind::MethodCall {
                            target: Box::new(ttarget),
                            method: method.clone(),
                            args: vec![k],
                        },
                        ty: ev,
                        span: *span,
                    })
                }
                (Ty::Dict(k_ty, _), "has") if args.len() == 1 => {
                    let ek = (**k_ty).clone();
                    let k = check_expr(&args[0], scopes, ctx, mono)?;
                    if k.ty != ek {
                        return Err(TypeError {
                            message: format!("Dict.has(k) expects {}, found {}", ek, k.ty),
                            span: k.span,
                        });
                    }
                    Ok(TypedExpr {
                        kind: TypedExprKind::MethodCall {
                            target: Box::new(ttarget),
                            method: method.clone(),
                            args: vec![k],
                        },
                        ty: Ty::Bool,
                        span: *span,
                    })
                }
                (Ty::Dict(_, _), "len") if args.is_empty() => Ok(TypedExpr {
                    kind: TypedExprKind::MethodCall {
                        target: Box::new(ttarget),
                        method: method.clone(),
                        args: vec![],
                    },
                    ty: Ty::I64,
                    span: *span,
                }),
                (Ty::Str, "len") if args.is_empty() => Ok(TypedExpr {
                    kind: TypedExprKind::MethodCall {
                        target: Box::new(ttarget),
                        method: method.clone(),
                        args: vec![],
                    },
                    ty: Ty::I64,
                    span: *span,
                }),
                (Ty::Struct(sid), _) => {
                    let sid = *sid;
                    let mangled = format!("{}__{}", ctx.structs[sid].name, method);
                    let sig = mono.fns.get(&mangled).cloned().ok_or_else(|| TypeError {
                        message: format!(
                            "struct '{}' has no method '{}'",
                            ctx.structs[sid].name, method
                        ),
                        span: *span,
                    })?;
                    if args.len() + 1 != sig.params.len() {
                        return Err(TypeError {
                            message: format!(
                                "method '{}.{}' expects {} args, got {}",
                                ctx.structs[sid].name,
                                method,
                                sig.params.len().saturating_sub(1),
                                args.len()
                            ),
                            span: *span,
                        });
                    }
                    if ttarget.ty != sig.params[0] {
                        return Err(TypeError {
                            message: format!(
                                "method '{}.{}' receiver mismatch: expected {}, found {}",
                                ctx.structs[sid].name, method, sig.params[0], ttarget.ty
                            ),
                            span: *span,
                        });
                    }
                    let mut all_args = Vec::with_capacity(args.len() + 1);
                    all_args.push(ttarget);
                    for (arg, expected_ty) in args.iter().zip(sig.params[1..].iter()) {
                        let targ = check_expr(arg, scopes, ctx, mono)?;
                        if targ.ty != *expected_ty {
                            return Err(TypeError {
                                message: format!(
                                    "argument type mismatch in '{}.{}': expected {}, found {}",
                                    ctx.structs[sid].name, method, expected_ty, targ.ty
                                ),
                                span: targ.span,
                            });
                        }
                        all_args.push(targ);
                    }
                    Ok(TypedExpr {
                        kind: TypedExprKind::Call {
                            callee: mangled,
                            args: all_args,
                        },
                        ty: sig.ret,
                        span: *span,
                    })
                }
                _ => Err(TypeError {
                    message: format!(
                        "no method '{}' on type {} with {} args",
                        method,
                        ttarget.ty,
                        args.len()
                    ),
                    span: *span,
                }),
            }
        }
        HirExpr::FieldAccess {
            target,
            field,
            span,
        } => {
            if let HirExpr::Var(enum_name, _) = target.as_ref() {
                if lookup_var(scopes, enum_name).is_none() {
                    if let Some(&eid) = ctx.enum_ids.get(enum_name) {
                        let edef = &ctx.enums[eid];
                        let Some((tag, (_, field_tys))) = edef
                            .variants
                            .iter()
                            .enumerate()
                            .find(|(_, (vname, _))| vname == field)
                        else {
                            return Err(TypeError {
                                message: format!("enum '{}' has no variant '{}'", enum_name, field),
                                span: *span,
                            });
                        };
                        if !field_tys.is_empty() {
                            return Err(TypeError {
                                message: format!(
                                    "variant '{}.{}' requires {} arguments",
                                    enum_name,
                                    field,
                                    field_tys.len()
                                ),
                                span: *span,
                            });
                        }
                        return Ok(TypedExpr {
                            kind: TypedExprKind::EnumInit {
                                tag,
                                args: vec![],
                            },
                            ty: Ty::Enum(eid),
                            span: *span,
                        });
                    }
                }
            }
            let ttarget = check_expr_with_expected(target, None, fn_ret, scopes, ctx, mono)?;
            if let Ty::Struct(sid) = ttarget.ty {
                let sdef = &ctx.structs[sid];
                if let Some((fidx, (_, fty))) = sdef
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, (fname, _))| fname == field)
                {
                    Ok(TypedExpr {
                        kind: TypedExprKind::FieldAccess {
                            target: Box::new(ttarget),
                            struct_id: sid,
                            field_idx: fidx,
                        },
                        ty: fty.clone(),
                        span: *span,
                    })
                } else {
                    Err(TypeError {
                        message: format!("struct '{}' has no field '{}'", sdef.name, field),
                        span: *span,
                    })
                }
            } else {
                Err(TypeError {
                    message: format!("cannot access field '{}' on type {}", field, ttarget.ty),
                    span: *span,
                })
            }
        }
        HirExpr::Unary { op, expr, span } => {
            let inner = check_expr(expr, scopes, ctx, mono)?;
            let ty = match op {
                UnaryOp::Neg => {
                    if matches!(inner.ty, Ty::I64 | Ty::F64) {
                        inner.ty.clone()
                    } else {
                        return Err(TypeError {
                            message: format!("cannot negate type {}", inner.ty),
                            span: *span,
                        });
                    }
                }
                UnaryOp::Not => {
                    if inner.ty == Ty::Bool {
                        Ty::Bool
                    } else {
                        return Err(TypeError {
                            message: format!("`not` requires bool, found {}", inner.ty),
                            span: *span,
                        });
                    }
                }
                UnaryOp::BitNot => {
                    if inner.ty == Ty::I64 {
                        Ty::I64
                    } else {
                        return Err(TypeError {
                            message: format!("`~` requires int, found {}", inner.ty),
                            span: *span,
                        });
                    }
                }
            };
            Ok(TypedExpr {
                kind: TypedExprKind::Unary {
                    op: *op,
                    expr: Box::new(inner),
                },
                ty,
                span: *span,
            })
        }
        HirExpr::Binary { op, lhs, rhs, span } => {
            let tlhs = check_expr(lhs, scopes, ctx, mono)?;
            let trhs = check_expr(rhs, scopes, ctx, mono)?;
            if tlhs.ty != trhs.ty {
                return Err(TypeError {
                    message: format!(
                        "binary operator {:?} type mismatch: {} vs {}",
                        op, tlhs.ty, trhs.ty
                    ),
                    span: *span,
                });
            }
            let ty = match op {
                BinOp::Add if tlhs.ty == Ty::Str => Ty::Str,
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                    if !matches!(tlhs.ty, Ty::I64 | Ty::F64) {
                        return Err(TypeError {
                            message: format!("arithmetic requires numeric type, found {}", tlhs.ty),
                            span: *span,
                        });
                    }
                    tlhs.ty.clone()
                }
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => Ty::Bool,
                BinOp::And | BinOp::Or => {
                    if tlhs.ty != Ty::Bool {
                        return Err(TypeError {
                            message: format!("logical operator requires bool, found {}", tlhs.ty),
                            span: *span,
                        });
                    }
                    Ty::Bool
                }
                BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
                    if tlhs.ty != Ty::I64 {
                        return Err(TypeError {
                            message: format!("bitwise operator requires int, found {}", tlhs.ty),
                            span: *span,
                        });
                    }
                    Ty::I64
                }
            };
            Ok(TypedExpr {
                kind: TypedExprKind::Binary {
                    op: *op,
                    lhs: Box::new(tlhs),
                    rhs: Box::new(trhs),
                },
                ty,
                span: *span,
            })
        }
        HirExpr::Try { expr, span } => {
            let inner = check_expr_with_expected(expr, None, fn_ret, scopes, ctx, mono)?;
            match (&inner.ty, fn_ret) {
                (Ty::Option(t), Ty::Option(_)) => Ok(TypedExpr {
                    ty: (**t).clone(),
                    kind: TypedExprKind::Try {
                        expr: Box::new(inner),
                    },
                    span: *span,
                }),
                (Ty::Option(_), other) => Err(TypeError {
                    message: format!(
                        "`?` on Option requires enclosing function to return Option, found {}",
                        other
                    ),
                    span: *span,
                }),
                (Ty::Result(t, e), Ty::Result(_, fn_e)) if e == fn_e => Ok(TypedExpr {
                    ty: (**t).clone(),
                    kind: TypedExprKind::Try {
                        expr: Box::new(inner),
                    },
                    span: *span,
                }),
                (Ty::Result(_, e), Ty::Result(_, fn_e)) => Err(TypeError {
                    message: format!(
                        "`?` error type mismatch: expected {}, found {}",
                        fn_e, e
                    ),
                    span: *span,
                }),
                (Ty::Result(_, _), other) => Err(TypeError {
                    message: format!(
                        "`?` on Result requires enclosing function to return Result, found {}",
                        other
                    ),
                    span: *span,
                }),
                (other, _) => Err(TypeError {
                    message: format!("`?` requires Option or Result, found {}", other),
                    span: *span,
                }),
            }
        }
        HirExpr::Await { expr, span } => {
            let inner = check_expr_with_expected(expr, None, fn_ret, scopes, ctx, mono)?;
            match inner.ty.clone() {
                Ty::Task(ret_ty) => Ok(TypedExpr {
                    kind: TypedExprKind::Await(Box::new(inner)),
                    ty: *ret_ty,
                    span: *span,
                }),
                other => Err(TypeError {
                    message: format!("`await` requires Task[T], found {}", other),
                    span: *span,
                }),
            }
        }
        HirExpr::Call { callee, args, span } => {
            if callee == "print" {
                if args.len() != 1 {
                    return Err(TypeError {
                        message: format!("print() expects 1 argument, got {}", args.len()),
                        span: *span,
                    });
                }
                let targ = check_expr_with_expected(&args[0], None, fn_ret, scopes, ctx, mono)?;
                let helper = match targ.ty {
                    Ty::I64 => "print_int",
                    Ty::F64 => "print_float",
                    Ty::Bool => "print_bool",
                    Ty::Str => "print_str",
                    _ => {
                        return Err(TypeError {
                            message: format!(
                                "print() expects int, float, bool, or str, found {}",
                                targ.ty
                            ),
                            span: *span,
                        });
                    }
                };
                return Ok(TypedExpr {
                    kind: TypedExprKind::Call {
                        callee: helper.to_string(),
                        args: vec![targ],
                    },
                    ty: Ty::Void,
                    span: *span,
                });
            }
            if matches!(callee.as_str(), "int" | "float" | "str" | "bool") {
                if args.len() != 1 {
                    return Err(TypeError {
                        message: format!("{}() expects 1 argument, got {}", callee, args.len()),
                        span: *span,
                    });
                }
                let targ = check_expr_with_expected(&args[0], None, fn_ret, scopes, ctx, mono)?;
                let dst_ty = match callee.as_str() {
                    "int" => Ty::I64,
                    "float" => Ty::F64,
                    "str" => Ty::Str,
                    "bool" => Ty::Bool,
                    _ => unreachable!(),
                };
                if targ.ty == dst_ty {
                    return Ok(targ);
                }
                let helper = match (&targ.ty, &dst_ty) {
                    (Ty::F64, Ty::I64) => "mayon_float_to_int",
                    (Ty::Bool, Ty::I64) => "mayon_bool_to_int",
                    (Ty::Str, Ty::I64) => "mayon_str_to_int",
                    (Ty::I64, Ty::F64) => "mayon_int_to_float",
                    (Ty::Bool, Ty::F64) => "mayon_bool_to_float",
                    (Ty::Str, Ty::F64) => "mayon_str_to_float",
                    (Ty::I64, Ty::Str) => "mayon_int_to_str",
                    (Ty::F64, Ty::Str) => "mayon_float_to_str",
                    (Ty::Bool, Ty::Str) => "mayon_bool_to_str",
                    (Ty::I64, Ty::Bool) => "mayon_int_to_bool",
                    (Ty::F64, Ty::Bool) => "mayon_float_to_bool",
                    (Ty::Str, Ty::Bool) => "mayon_str_to_bool",
                    _ => {
                        return Err(TypeError {
                            message: format!("cannot cast {} to {}", targ.ty, dst_ty),
                            span: *span,
                        });
                    }
                };
                return Ok(TypedExpr {
                    kind: TypedExprKind::Call {
                        callee: helper.to_string(),
                        args: vec![targ],
                    },
                    ty: dst_ty,
                    span: *span,
                });
            }
            if callee == "Some" {
                if args.len() != 1 {
                    return Err(TypeError {
                        message: format!("Some() expects 1 argument, got {}", args.len()),
                        span: *span,
                    });
                }
                let inner_exp = match expected {
                    Some(Ty::Option(inner)) => Some(inner.as_ref()),
                    _ => None,
                };
                let targ = check_expr_with_expected(&args[0], inner_exp, fn_ret, scopes, ctx, mono)?;
                let ty = Ty::Option(Box::new(targ.ty.clone()));
                return Ok(TypedExpr {
                    kind: TypedExprKind::EnumInit {
                        tag: 1,
                        args: vec![targ],
                    },
                    ty,
                    span: *span,
                });
            }
            if callee == "Ok" {
                if args.len() != 1 {
                    return Err(TypeError {
                        message: format!("Ok() expects 1 argument, got {}", args.len()),
                        span: *span,
                    });
                }
                let (ok_exp, err_ty) = match expected {
                    Some(Ty::Result(ok, err)) => (Some(ok.as_ref()), (**err).clone()),
                    _ => {
                        return Err(TypeError {
                            message: "cannot infer Error type for `Ok(...)`; add a Result[T, E] type annotation".to_string(),
                            span: *span,
                        });
                    }
                };
                let targ = check_expr_with_expected(&args[0], ok_exp, fn_ret, scopes, ctx, mono)?;
                let ty = Ty::Result(Box::new(targ.ty.clone()), Box::new(err_ty));
                return Ok(TypedExpr {
                    kind: TypedExprKind::EnumInit {
                        tag: 0,
                        args: vec![targ],
                    },
                    ty,
                    span: *span,
                });
            }
            if callee == "Err" {
                if args.len() != 1 {
                    return Err(TypeError {
                        message: format!("Err() expects 1 argument, got {}", args.len()),
                        span: *span,
                    });
                }
                let (ok_ty, err_exp) = match expected {
                    Some(Ty::Result(ok, err)) => ((**ok).clone(), Some(err.as_ref())),
                    _ => {
                        return Err(TypeError {
                            message: "cannot infer Ok type for `Err(...)`; add a Result[T, E] type annotation".to_string(),
                            span: *span,
                        });
                    }
                };
                let targ = check_expr_with_expected(&args[0], err_exp, fn_ret, scopes, ctx, mono)?;
                let ty = Ty::Result(Box::new(ok_ty), Box::new(targ.ty.clone()));
                return Ok(TypedExpr {
                    kind: TypedExprKind::EnumInit {
                        tag: 1,
                        args: vec![targ],
                    },
                    ty,
                    span: *span,
                });
            }
            if callee == "thread_spawn" {
                if args.len() != 2 {
                    return Err(TypeError {
                        message: format!(
                            "thread_spawn(worker, arg) expects 2 args, got {}",
                            args.len()
                        ),
                        span: *span,
                    });
                }
                let worker_name = match &args[0] {
                    HirExpr::Var(name, _) => name.clone(),
                    other => {
                        return Err(TypeError {
                            message: format!(
                                "first argument to thread_spawn must be a function name, got {:?}",
                                other
                            ),
                            span: *span,
                        });
                    }
                };
                let worker_sig = mono.fns.get(&worker_name).cloned().ok_or_else(|| TypeError {
                    message: format!("undefined worker function '{}' in thread_spawn", worker_name),
                    span: *span,
                })?;
                if worker_sig.params.len() != 1
                    || worker_sig.params[0] != Ty::I64
                    || worker_sig.ret != Ty::I64
                {
                    return Err(TypeError {
                        message: format!(
                            "thread_spawn worker '{}' must have signature (int) -> int, found ({:?}) -> {}",
                            worker_name, worker_sig.params, worker_sig.ret
                        ),
                        span: *span,
                    });
                }
                let targ = check_expr(&args[1], scopes, ctx, mono)?;
                if targ.ty != Ty::I64 {
                    return Err(TypeError {
                        message: format!(
                            "second argument to thread_spawn must be int (or handle), found {}",
                            targ.ty
                        ),
                        span: targ.span,
                    });
                }
                return Ok(TypedExpr {
                    kind: TypedExprKind::Call {
                        callee: callee.clone(),
                        args: vec![
                            TypedExpr {
                                kind: TypedExprKind::FuncAddr(worker_name),
                                ty: Ty::I64,
                                span: *span,
                            },
                            targ,
                        ],
                    },
                    ty: Ty::I64,
                    span: *span,
                });
            }

            if let Some(&sid) = ctx.struct_ids.get(callee) {
                let sdef = &ctx.structs[sid];
                if args.len() != sdef.fields.len() {
                    return Err(TypeError {
                        message: format!(
                            "struct '{}' expects {} fields, got {}",
                            callee,
                            sdef.fields.len(),
                            args.len()
                        ),
                        span: *span,
                    });
                }
                let mut targs = Vec::with_capacity(args.len());
                for (arg, (fname, expected_ty)) in args.iter().zip(sdef.fields.iter()) {
                    let targ = check_expr_with_expected(
                        arg,
                        Some(expected_ty),
                        fn_ret,
                        scopes,
                        ctx,
                        mono,
                    )?;
                    if targ.ty != *expected_ty {
                        return Err(TypeError {
                            message: format!(
                                "field '{}' of '{}' expects {}, found {}",
                                fname, callee, expected_ty, targ.ty
                            ),
                            span: targ.span,
                        });
                    }
                    targs.push(targ);
                }
                return Ok(TypedExpr {
                    kind: TypedExprKind::StructInit {
                        struct_id: sid,
                        args: targs,
                    },
                    ty: Ty::Struct(sid),
                    span: *span,
                });
            }

            if let Some(template) = ctx.generic_fns.get(callee) {
                if args.len() != template.params.len() {
                    return Err(TypeError {
                        message: format!(
                            "generic function '{}' expects {} args, got {}",
                            callee,
                            template.params.len(),
                            args.len()
                        ),
                        span: *span,
                    });
                }
                let mut targs = Vec::with_capacity(args.len());
                let mut bindings: HashMap<String, Ty> = HashMap::new();
                for (arg, (_, _, pte, _)) in args.iter().zip(template.params.iter()) {
                    let targ = check_expr_with_expected(arg, None, fn_ret, scopes, ctx, mono)?;
                    unify_type_expr(
                        pte,
                        &targ.ty,
                        &template.type_params,
                        &mut bindings,
                        ctx.struct_ids,
                        ctx.enum_ids,
                        targ.span,
                    )?;
                    targs.push(targ);
                }
                let mut mangled_parts = Vec::with_capacity(template.type_params.len());
                for tp in &template.type_params {
                    let bound_ty = bindings.get(tp).ok_or_else(|| TypeError {
                        message: format!(
                            "could not infer type parameter '{}' in call to '{}'",
                            tp, callee
                        ),
                        span: *span,
                    })?;
                    mangled_parts.push(mangle_ty(bound_ty));
                }
                let mangled = format!("{}__{}", callee, mangled_parts.join("_"));
                if !mono.instantiated.contains(&mangled) {
                    let inst_fn = substitute_fn(template, &mangled, &bindings, ctx.structs);
                    let mut params = Vec::with_capacity(inst_fn.params.len());
                    for (_, _, te, _) in &inst_fn.params {
                        params.push(resolve_type(te, ctx.struct_ids, ctx.enum_ids)?);
                    }
                    let ret = match &inst_fn.ret_type {
                        Some(te) => resolve_type(te, ctx.struct_ids, ctx.enum_ids)?,
                        None => Ty::Void,
                    };
                    mono.fns.insert(mangled.clone(), FnSig { params, ret });
                    mono.instantiated.insert(mangled.clone());
                    let typed_inst = check_fn(&inst_fn, ctx, mono)?;
                    mono.mono_fns.push(typed_inst);
                }
                let sig = mono.fns[&mangled].clone();
                return Ok(TypedExpr {
                    kind: TypedExprKind::Call {
                        callee: mangled,
                        args: targs,
                    },
                    ty: sig.ret,
                    span: *span,
                });
            }

            let sig = mono.fns.get(callee).cloned().ok_or_else(|| TypeError {
                message: format!("undefined function '{}'", callee),
                span: *span,
            })?;
            if args.len() != sig.params.len() {
                return Err(TypeError {
                    message: format!(
                        "function '{}' expects {} args, got {}",
                        callee,
                        sig.params.len(),
                        args.len()
                    ),
                    span: *span,
                });
            }
            let mut targs = Vec::with_capacity(args.len());
            for (arg, expected_ty) in args.iter().zip(sig.params.iter()) {
                let targ = check_expr_with_expected(
                    arg,
                    Some(expected_ty),
                    fn_ret,
                    scopes,
                    ctx,
                    mono,
                )?;
                if targ.ty != *expected_ty {
                    return Err(TypeError {
                        message: format!(
                            "argument type mismatch in '{}': expected {}, found {}",
                            callee, expected_ty, targ.ty
                        ),
                        span: targ.span,
                    });
                }
                targs.push(targ);
            }
            if ctx.async_fns.contains(callee) {
                return Ok(TypedExpr {
                    kind: TypedExprKind::AsyncCall {
                        callee: callee.clone(),
                        args: targs,
                    },
                    ty: Ty::Task(Box::new(sig.ret)),
                    span: *span,
                });
            }
            Ok(TypedExpr {
                kind: TypedExprKind::Call {
                    callee: callee.clone(),
                    args: targs,
                },
                ty: sig.ret,
                span: *span,
            })
        }
    }
}

fn mangle_ty(ty: &Ty) -> String {
    match ty {
        Ty::I64 => "int".to_string(),
        Ty::F64 => "float".to_string(),
        Ty::Bool => "bool".to_string(),
        Ty::Str => "str".to_string(),
        Ty::List(inner) => format!("List_{}", mangle_ty(inner)),
        Ty::Dict(k, v) => format!("Dict_{}_{}", mangle_ty(k), mangle_ty(v)),
        Ty::Struct(id) => format!("struct_{}", id),
        Ty::Enum(id) => format!("enum_{}", id),
        Ty::Option(inner) => format!("Option_{}", mangle_ty(inner)),
        Ty::Result(ok, err) => format!("Result_{}_{}", mangle_ty(ok), mangle_ty(err)),
        Ty::Task(inner) => format!("Task_{}", mangle_ty(inner)),
        Ty::Void => "void".to_string(),
    }
}

fn unify_type_expr(
    te: &TypeExpr,
    concrete: &Ty,
    type_params: &[String],
    bindings: &mut HashMap<String, Ty>,
    struct_ids: &HashMap<String, usize>,
    enum_ids: &HashMap<String, usize>,
    span: Span,
) -> Result<(), TypeError> {
    if te.args.is_empty() && type_params.iter().any(|tp| tp == &te.name) {
        if let Some(existing) = bindings.get(&te.name) {
            if existing != concrete {
                return Err(TypeError {
                    message: format!(
                        "type parameter '{}' bound to conflicting types {} and {}",
                        te.name, existing, concrete
                    ),
                    span,
                });
            }
        } else {
            bindings.insert(te.name.clone(), concrete.clone());
        }
        return Ok(());
    }
    match (te.name.as_str(), concrete) {
        ("List", Ty::List(inner)) if te.args.len() == 1 => unify_type_expr(
            &te.args[0],
            inner,
            type_params,
            bindings,
            struct_ids,
            enum_ids,
            span,
        ),
        ("Dict", Ty::Dict(k, v)) if te.args.len() == 2 => {
            unify_type_expr(
                &te.args[0],
                k,
                type_params,
                bindings,
                struct_ids,
                enum_ids,
                span,
            )?;
            unify_type_expr(
                &te.args[1],
                v,
                type_params,
                bindings,
                struct_ids,
                enum_ids,
                span,
            )
        }
        ("Option", Ty::Option(inner)) if te.args.len() == 1 => unify_type_expr(
            &te.args[0],
            inner,
            type_params,
            bindings,
            struct_ids,
            enum_ids,
            span,
        ),
        ("Result", Ty::Result(ok, err)) if te.args.len() == 2 => {
            unify_type_expr(
                &te.args[0],
                ok,
                type_params,
                bindings,
                struct_ids,
                enum_ids,
                span,
            )?;
            unify_type_expr(
                &te.args[1],
                err,
                type_params,
                bindings,
                struct_ids,
                enum_ids,
                span,
            )
        }
        _ => {
            let expected = resolve_type(te, struct_ids, enum_ids)?;
            if &expected != concrete {
                return Err(TypeError {
                    message: format!("argument type mismatch: expected {}, found {}", expected, concrete),
                    span,
                });
            }
            Ok(())
        }
    }
}

fn ty_to_type_expr(ty: &Ty, structs: &[TypedStruct], span: Span) -> TypeExpr {
    match ty {
        Ty::I64 => TypeExpr {
            name: "int".to_string(),
            args: vec![],
            span,
        },
        Ty::F64 => TypeExpr {
            name: "float".to_string(),
            args: vec![],
            span,
        },
        Ty::Bool => TypeExpr {
            name: "bool".to_string(),
            args: vec![],
            span,
        },
        Ty::Str => TypeExpr {
            name: "str".to_string(),
            args: vec![],
            span,
        },
        Ty::List(inner) => TypeExpr {
            name: "List".to_string(),
            args: vec![ty_to_type_expr(inner, structs, span)],
            span,
        },
        Ty::Dict(k, v) => TypeExpr {
            name: "Dict".to_string(),
            args: vec![
                ty_to_type_expr(k, structs, span),
                ty_to_type_expr(v, structs, span),
            ],
            span,
        },
        Ty::Struct(id) => TypeExpr {
            name: structs[*id].name.clone(),
            args: vec![],
            span,
        },
        Ty::Enum(id) => TypeExpr {
            name: format!("enum#{}", id),
            args: vec![],
            span,
        },
        Ty::Option(inner) => TypeExpr {
            name: "Option".to_string(),
            args: vec![ty_to_type_expr(inner, structs, span)],
            span,
        },
        Ty::Result(ok, err) => TypeExpr {
            name: "Result".to_string(),
            args: vec![
                ty_to_type_expr(ok, structs, span),
                ty_to_type_expr(err, structs, span),
            ],
            span,
        },
        Ty::Task(inner) => TypeExpr {
            name: "Task".to_string(),
            args: vec![ty_to_type_expr(inner, structs, span)],
            span,
        },
        Ty::Void => TypeExpr {
            name: "void".to_string(),
            args: vec![],
            span,
        },
    }
}

fn substitute_type_expr(
    te: &TypeExpr,
    bindings: &HashMap<String, Ty>,
    structs: &[TypedStruct],
) -> TypeExpr {
    if te.args.is_empty() {
        if let Some(ty) = bindings.get(&te.name) {
            return ty_to_type_expr(ty, structs, te.span);
        }
    }
    TypeExpr {
        name: te.name.clone(),
        args: te
            .args
            .iter()
            .map(|a| substitute_type_expr(a, bindings, structs))
            .collect(),
        span: te.span,
    }
}

fn substitute_stmt(
    stmt: &HirStmt,
    bindings: &HashMap<String, Ty>,
    structs: &[TypedStruct],
) -> HirStmt {
    match stmt {
        HirStmt::Let {
            name,
            mutable,
            ty,
            value,
            span,
        } => HirStmt::Let {
            name: name.clone(),
            mutable: *mutable,
            ty: ty
                .as_ref()
                .map(|t| substitute_type_expr(t, bindings, structs)),
            value: value.clone(),
            span: *span,
        },
        HirStmt::If {
            cond,
            then_body,
            else_body,
            span,
        } => HirStmt::If {
            cond: cond.clone(),
            then_body: then_body
                .iter()
                .map(|s| substitute_stmt(s, bindings, structs))
                .collect(),
            else_body: else_body
                .iter()
                .map(|s| substitute_stmt(s, bindings, structs))
                .collect(),
            span: *span,
        },
        HirStmt::While {
            label,
            cond,
            body,
            span,
        } => HirStmt::While {
            label: label.clone(),
            cond: cond.clone(),
            body: body
                .iter()
                .map(|s| substitute_stmt(s, bindings, structs))
                .collect(),
            span: *span,
        },
        other => other.clone(),
    }
}

fn substitute_fn(
    template: &HirFn,
    mangled_name: &str,
    bindings: &HashMap<String, Ty>,
    structs: &[TypedStruct],
) -> HirFn {
    HirFn {
        exported: false,
        is_async: template.is_async,
        name: mangled_name.to_string(),
        type_params: vec![],
        params: template
            .params
            .iter()
            .map(|(n, o, te, s)| (n.clone(), *o, substitute_type_expr(te, bindings, structs), *s))
            .collect(),
        ret_type: template
            .ret_type
            .as_ref()
            .map(|te| substitute_type_expr(te, bindings, structs)),
        contracts: template.contracts.clone(),
        body: template
            .body
            .iter()
            .map(|s| substitute_stmt(s, bindings, structs))
            .collect(),
        span: template.span,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_src(src: &str) -> Result<TypedProgram, TypeError> {
        let tokens = tokenize(src).unwrap();
        let ast = parse(&tokens).unwrap();
        let hir = lower(&ast);
        check(&hir)
    }

    #[test]
    fn test_valid_typecheck() {
        let src = "\
def sum_to(n: int) -> int:
    let mut total = 0
    for i in 0..n:
        total += i
    print_int(total)
    return total
";
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn test_list_int_and_load_myni() {
        let myni = "\
# Mayon Opaque Interface (.myni)
# mayon_abi_version = 1.0

export def charge(amount: int) -> int
    requires amount > 0
";
        let exts = load_myni(myni).unwrap();
        assert_eq!(exts.len(), 1);
        assert_eq!(exts[0].name, "charge");

        let consumer = "\
import payments

def main() -> int:
    let nums = [10, 20]
    nums.push(30)
    return charge(500) + nums[0] + nums.len()
";
        let tokens = tokenize(consumer).unwrap();
        let ast = parse(&tokens).unwrap();
        let hir = lower(&ast);
        assert!(check_with_imports(&hir, &exts).is_ok());
    }

    #[test]
    fn test_dict_str_int() {
        let src = "\
def main() -> int:
    let d: Dict[str, int] = dict_new()
    d.set(\"apples\", 10)
    if d.has(\"apples\"):
        return d.get(\"apples\") + d.len()
    return 0
";
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn test_struct_init_and_field_access() {
        let src = "\
struct Point:
    x: int
    y: int

def main() -> int:
    let p = Point(10, 20)
    return p.x + p.y
";
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn test_immutable_assign_error() {
        let src = "\
def bad() -> int:
    let x = 1
    x = 2
    return x
";
        let err = check_src(src).unwrap_err();
        assert!(err.message.contains("immutable"));
    }

    #[test]
    fn test_type_mismatch_error() {
        let src = "\
def bad() -> int:
    let x: int = true
    return x
";
        let err = check_src(src).unwrap_err();
        assert!(err.message.contains("type mismatch"));
    }

    #[test]
    fn test_unknown_fn_error() {
        let src = "\
def bad() -> int:
    return missing(1)
";
        let err = check_src(src).unwrap_err();
        assert!(err.message.contains("undefined function"));
    }

    #[test]
    fn test_break_continue_outside_loop_error() {
        let src = "\
def bad() -> int:
    break
    return 0
";
        let err = check_src(src).unwrap_err();
        assert!(err.message.contains("outside of a loop"));
    }

    #[test]
    fn test_impl_method_field_index_assign_and_str() {
        let src = "\
struct Counter:
    val: int

impl Counter:
    def add(self: mut ref Counter, n: int):
        self.val += n

def main() -> int:
    let mut c = Counter(10)
    c.add(5)
    c.val = 20
    let arr = [1, 2]
    arr[0] = 99
    let s = \"hello\" + \" world\"
    return c.val + arr[0] + s.len()
";
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn test_generic_list_dict_and_fn_monomorphization() {
        let src = "\
struct Point:
    x: int
    y: int

def first[T](arr: ref List[T]) -> T:
    return arr[0]

def main() -> int:
    let pts = [Point(1, 2), Point(3, 4)]
    let p = first(pts)
    let nums = [10, 20]
    let n = first(nums)
    let d: Dict[str, Point] = dict_new()
    d.set(\"origin\", Point(0, 0))
    return p.x + n + d.get(\"origin\").y
";
        let typed = check_src(src).unwrap();
        assert!(typed.functions.iter().any(|f| f.name == "first__struct_0"));
        assert!(typed.functions.iter().any(|f| f.name == "first__int"));
    }

    #[test]
    fn test_extern_fn_and_std_builtins() {
        let src = "\
extern def puts(s: str) -> int

def main() -> int:
    let _t = time_now_ms()
    let _ok = fs_write(\"tmp.txt\", \"hi\")
    let _s = fs_read(\"tmp.txt\")
    let _e = env_get(\"PATH\")
    return puts(\"hello\")
";
        let typed = check_src(src).unwrap();
        assert_eq!(typed.externals.len(), 1);
        assert_eq!(typed.externals[0].name, "puts");
    }

    #[test]
    fn test_extended_data_types() {
        let src = "\
def noop() -> void:
    pass

def noop_none() -> None:
    pass

def sum_widths(a: i8, b: i16, c: i32, d: isize, e: u8, f: u16, g: u32, h: u64, i: usize, j: byte, k: char) -> int:
    return a + b + c + d + e + f + g + h + i + j + k

def main() -> int:
    let x: f32 = 1.5
    let y: f64 = 2.5
    let _z = x + y
    let raw: bytes = [72, 105]
    let _buf: Bytes = raw
    let _u8s: List[u8] = [1, 2, 3]
    let counts: Dict[str, i32] = dict_new()
    counts.set(\"a\", 1)
    noop()
    noop_none()
    return sum_widths(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 65) + counts.get(\"a\")
";
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn test_const_enum_match_option_result_errors() {
        // Non-exhaustive enum match rejected
        let non_exhaustive = "\
enum Color:
    Red
    Blue

def main() -> int:
    let c = Color.Red
    match c:
        case Color.Red:
            return 1
    return 0
";
        let err = check_src(non_exhaustive).unwrap_err();
        assert!(err.message.contains("non-exhaustive"));

        // Reassigning const rejected
        let mut_const = "\
const LIMIT: int = 10

def main() -> int:
    LIMIT = 20
    return 0
";
        let err = check_src(mut_const).unwrap_err();
        assert!(err.message.contains("constant"));

        // `?` error type mismatch rejected
        let try_mismatch = "\
def inner() -> Result[int, str]:
    return Err(\"bad\")

def outer() -> Result[int, int]:
    let v = inner()?
    return Ok(v)
";
        let err = check_src(try_mismatch).unwrap_err();
        assert!(err.message.contains("mismatch"));
    }
}
