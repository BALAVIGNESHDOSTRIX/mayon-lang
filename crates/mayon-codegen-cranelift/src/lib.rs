//! Cranelift JIT and `.mylib` / `.myni` opaque package codegen for Mayon.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, AbiParam, Block, InstBuilder, MemFlags, TrapCode, Type, Value};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{DataDescription, FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use mayon_parser::{BinOp, Ownership, UnaryOp};
use mayon_typeck::{
    Ty, TypedContract, TypedExpr, TypedExprKind, TypedFn, TypedPattern, TypedProgram, TypedStmt,
};

fn cl_type(ty: &Ty) -> Option<Type> {
    match ty {
        Ty::I64
        | Ty::Str
        | Ty::List(_)
        | Ty::Dict(_, _)
        | Ty::Struct(_)
        | Ty::Enum(_)
        | Ty::Option(_)
        | Ty::Result(_, _)
        | Ty::Task(_) => Some(types::I64),
        Ty::F64 => Some(types::F64),
        Ty::Bool => Some(types::I8),
        Ty::Void => None,
    }
}

/// Emits a Java-style opaque `.myni` interface containing only `export` signatures and contracts.
pub fn emit_myni(program: &TypedProgram) -> String {
    let mut out = String::new();
    out.push_str("# Mayon Opaque Interface (.myni)\n");
    out.push_str("# mayon_abi_version = 1.0\n\n");

    for f in &program.functions {
        if !f.exported {
            continue;
        }
        out.push_str("export def ");
        out.push_str(&f.name);
        out.push('(');
        for (i, (pname, pown, pty)) in f.params.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(pname);
            out.push_str(": ");
            match pown {
                Ownership::Default => {}
                Ownership::Own => out.push_str("own "),
                Ownership::Ref => out.push_str("ref "),
                Ownership::MutRef => out.push_str("mut ref "),
            }
            out.push_str(&pty.to_string());
        }
        out.push(')');
        if f.ret_type != Ty::Void {
            out.push_str(" -> ");
            out.push_str(&f.ret_type.to_string());
        }
        out.push('\n');
        for c in &f.contracts {
            match c {
                TypedContract::Requires(e, _) => {
                    out.push_str("    requires ");
                    out.push_str(&format_expr(e));
                    out.push('\n');
                }
                TypedContract::Ensures(e, _) => {
                    out.push_str("    ensures ");
                    out.push_str(&format_expr(e));
                    out.push('\n');
                }
            }
        }
        out.push('\n');
    }
    out
}

fn format_expr(e: &TypedExpr) -> String {
    match &e.kind {
        TypedExprKind::Int(v) => v.to_string(),
        TypedExprKind::Float(v) => v.to_string(),
        TypedExprKind::Bool(v) => v.to_string(),
        TypedExprKind::Str(s) => format!("{:?}", s),
        TypedExprKind::Var(v) => v.clone(),
        TypedExprKind::ListLit(elems) => {
            let items: Vec<String> = elems.iter().map(format_expr).collect();
            format!("[{}]", items.join(", "))
        }
        TypedExprKind::DictLit(entries) => {
            let items: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{}: {}", format_expr(k), format_expr(v)))
                .collect();
            format!("{{{}}}", items.join(", "))
        }
        TypedExprKind::Index { target, index, .. } => {
            format!("{}[{}]", format_expr(target), format_expr(index))
        }
        TypedExprKind::MethodCall {
            target,
            method,
            args,
        } => {
            let a: Vec<String> = args.iter().map(format_expr).collect();
            format!("{}.{}({})", format_expr(target), method, a.join(", "))
        }
        TypedExprKind::StructInit { struct_id, args } => {
            let a: Vec<String> = args.iter().map(format_expr).collect();
            format!("struct#{}({})", struct_id, a.join(", "))
        }
        TypedExprKind::EnumInit { tag, args } => {
            let a: Vec<String> = args.iter().map(format_expr).collect();
            format!("enum#{}({})", tag, a.join(", "))
        }
        TypedExprKind::Try { expr } => format!("{}?", format_expr(expr)),
        TypedExprKind::FieldAccess {
            target, field_idx, ..
        } => {
            format!("{}.#{}", format_expr(target), field_idx)
        }
        TypedExprKind::Unary { op, expr } => {
            let s = match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "not ",
                UnaryOp::BitNot => "~",
            };
            format!("{}{}", s, format_expr(expr))
        }
        TypedExprKind::Binary { op, lhs, rhs } => {
            let s = match op {
                BinOp::Add => "+",
                BinOp::Sub => "-",
                BinOp::Mul => "*",
                BinOp::Div => "/",
                BinOp::Mod => "%",
                BinOp::BitAnd => "&",
                BinOp::BitOr => "|",
                BinOp::BitXor => "^",
                BinOp::Shl => "<<",
                BinOp::Shr => ">>",
                BinOp::Eq => "==",
                BinOp::Ne => "!=",
                BinOp::Lt => "<",
                BinOp::Le => "<=",
                BinOp::Gt => ">",
                BinOp::Ge => ">=",
                BinOp::And => "and",
                BinOp::Or => "or",
            };
            format!("{} {} {}", format_expr(lhs), s, format_expr(rhs))
        }
        TypedExprKind::Call { callee, args } => {
            let a: Vec<String> = args.iter().map(format_expr).collect();
            format!("{}({})", callee, a.join(", "))
        }
        TypedExprKind::FuncAddr(name) => name.clone(),
        TypedExprKind::AsyncCall { callee, args } => {
            let a: Vec<String> = args.iter().map(format_expr).collect();
            format!("{}({})", callee, a.join(", "))
        }
        TypedExprKind::Await(inner) => format!("await {}", format_expr(inner)),
    }
}

fn declare_runtime_imports<M: Module>(
    module: &mut M,
    func_ids: &mut HashMap<String, (FuncId, Ty)>,
) -> Result<(), String> {
    let specs: [(&str, &[Type], Option<Type>, Ty); 242] = [
        ("print_int", &[types::I64], None, Ty::Void),
        ("print_float", &[types::F64], None, Ty::Void),
        ("print_bool", &[types::I8], None, Ty::Void),
        ("print_str", &[types::I64], None, Ty::Void),
        ("__mayon_list_new", &[], Some(types::I64), Ty::List(Box::new(Ty::I64))),
        (
            "__mayon_list_push",
            &[types::I64, types::I64],
            None,
            Ty::Void,
        ),
        (
            "__mayon_list_len",
            &[types::I64],
            Some(types::I64),
            Ty::I64,
        ),
        (
            "__mayon_list_get",
            &[types::I64, types::I64],
            Some(types::I64),
            Ty::I64,
        ),
        (
            "__mayon_list_get_unchecked",
            &[types::I64, types::I64],
            Some(types::I64),
            Ty::I64,
        ),
        (
            "__mayon_list_set",
            &[types::I64, types::I64, types::I64],
            None,
            Ty::Void,
        ),
        ("__mayon_list_retain", &[types::I64], None, Ty::Void),
        ("__mayon_list_free", &[types::I64], None, Ty::Void),
        (
            "__mayon_struct_new",
            &[types::I64],
            Some(types::I64),
            Ty::I64,
        ),
        (
            "__mayon_struct_set",
            &[types::I64, types::I64, types::I64],
            None,
            Ty::Void,
        ),
        (
            "__mayon_struct_get",
            &[types::I64, types::I64],
            Some(types::I64),
            Ty::I64,
        ),
        ("__mayon_struct_retain", &[types::I64], None, Ty::Void),
        ("__mayon_struct_free", &[types::I64], None, Ty::Void),
        (
            "dict_new",
            &[],
            Some(types::I64),
            Ty::Dict(Box::new(Ty::Str), Box::new(Ty::I64)),
        ),
        (
            "__mayon_dict_set",
            &[types::I64, types::I64, types::I64],
            None,
            Ty::Void,
        ),
        (
            "__mayon_dict_get",
            &[types::I64, types::I64],
            Some(types::I64),
            Ty::I64,
        ),
        (
            "__mayon_dict_has",
            &[types::I64, types::I64],
            Some(types::I8),
            Ty::Bool,
        ),
        (
            "__mayon_dict_len",
            &[types::I64],
            Some(types::I64),
            Ty::I64,
        ),
        ("__mayon_dict_retain", &[types::I64], None, Ty::Void),
        ("__mayon_dict_free", &[types::I64], None, Ty::Void),
        ("__mayon_panic_div_zero", &[], None, Ty::Void),
        ("__mayon_panic_div_zero_at", &[types::I64, types::I64], None, Ty::Void),
        ("__mayon_panic_contract", &[types::I64], None, Ty::Void),
        ("__mayon_panic_contract_at", &[types::I64, types::I64, types::I64], None, Ty::Void),
        ("__mayon_str_len", &[types::I64], Some(types::I64), Ty::I64),
        (
            "__mayon_str_eq",
            &[types::I64, types::I64],
            Some(types::I8),
            Ty::Bool,
        ),
        (
            "__mayon_str_concat",
            &[types::I64, types::I64],
            Some(types::I64),
            Ty::Str,
        ),
        ("__mayon_str_retain", &[types::I64], None, Ty::Void),
        ("__mayon_str_free", &[types::I64], None, Ty::Void),
        ("__mayon_rt_cleanup", &[], None, Ty::Void),
        ("__mayon_print_exit", &[types::I64], None, Ty::Void),
        (
            "__mayon_list_set_elem_drop",
            &[types::I64, types::I64],
            None,
            Ty::Void,
        ),
        (
            "__mayon_struct_set_field_drop",
            &[types::I64, types::I64, types::I64],
            None,
            Ty::Void,
        ),
        (
            "__mayon_dict_set_val_drop",
            &[types::I64, types::I64],
            None,
            Ty::Void,
        ),
        ("last_error", &[], Some(types::I64), Ty::Str),
        ("clear_error", &[], None, Ty::Void),
        (
            "fs_write",
            &[types::I64, types::I64],
            Some(types::I8),
            Ty::Bool,
        ),
        ("fs_read", &[types::I64], Some(types::I64), Ty::Str),
        ("fs_exists", &[types::I64], Some(types::I8), Ty::Bool),
        ("fs_remove", &[types::I64], Some(types::I8), Ty::Bool),
        ("env_get", &[types::I64], Some(types::I64), Ty::Str),
        ("time_now_ms", &[], Some(types::I64), Ty::I64),
        ("time_sleep_ms", &[types::I64], None, Ty::Void),
        ("mayon_abs", &[types::I64], Some(types::I64), Ty::I64),
        ("mayon_min", &[types::I64, types::I64], Some(types::I64), Ty::I64),
        ("mayon_max", &[types::I64, types::I64], Some(types::I64), Ty::I64),
        ("mayon_sum_list", &[types::I64], Some(types::I64), Ty::I64),
        ("mayon_iter_range", &[types::I64, types::I64, types::I64], Some(types::I64), Ty::I64),
        ("mayon_iter_has_next", &[types::I64], Some(types::I8), Ty::Bool),
        ("mayon_iter_next", &[types::I64], Some(types::I64), Ty::I64),
        ("mayon_float_to_int", &[types::F64], Some(types::I64), Ty::I64),
        ("mayon_bool_to_int", &[types::I8], Some(types::I64), Ty::I64),
        ("mayon_str_to_int", &[types::I64], Some(types::I64), Ty::I64),
        ("mayon_int_to_float", &[types::I64], Some(types::F64), Ty::F64),
        ("mayon_bool_to_float", &[types::I8], Some(types::F64), Ty::F64),
        ("mayon_str_to_float", &[types::I64], Some(types::F64), Ty::F64),
        ("mayon_int_to_str", &[types::I64], Some(types::I64), Ty::Str),
        ("mayon_float_to_str", &[types::F64], Some(types::I64), Ty::Str),
        ("mayon_bool_to_str", &[types::I8], Some(types::I64), Ty::Str),
        ("mayon_int_to_bool", &[types::I64], Some(types::I8), Ty::Bool),
        ("mayon_float_to_bool", &[types::F64], Some(types::I8), Ty::Bool),
        ("mayon_str_to_bool", &[types::I64], Some(types::I8), Ty::Bool),
        ("mayon_task_spawn", &[types::I64, types::I64], Some(types::I64), Ty::I64),
        ("mayon_task_await", &[types::I64], Some(types::I64), Ty::I64),
        ("math_sin", &[types::F64], Some(types::F64), Ty::F64),
        ("math_cos", &[types::F64], Some(types::F64), Ty::F64),
        ("math_tan", &[types::F64], Some(types::F64), Ty::F64),
        ("math_sqrt", &[types::F64], Some(types::F64), Ty::F64),
        ("math_pow", &[types::F64, types::F64], Some(types::F64), Ty::F64),
        ("math_log", &[types::F64], Some(types::F64), Ty::F64),
        ("math_log10", &[types::F64], Some(types::F64), Ty::F64),
        ("math_exp", &[types::F64], Some(types::F64), Ty::F64),
        ("math_floor", &[types::F64], Some(types::F64), Ty::F64),
        ("math_ceil", &[types::F64], Some(types::F64), Ty::F64),
        ("math_round", &[types::F64], Some(types::F64), Ty::F64),
        ("math_fabs", &[types::F64], Some(types::F64), Ty::F64),
        ("math_pi", &[], Some(types::F64), Ty::F64),
        ("math_e", &[], Some(types::F64), Ty::F64),
        ("re_is_match", &[types::I64, types::I64], Some(types::I8), Ty::Bool),
        ("re_find", &[types::I64, types::I64], Some(types::I64), Ty::Str),
        ("re_replace", &[types::I64, types::I64, types::I64], Some(types::I64), Ty::Str),
        ("re_split", &[types::I64, types::I64], Some(types::I64), Ty::List(Box::new(Ty::Str))),
        ("dt_now_utc", &[], Some(types::I64), Ty::Str),
        ("dt_today", &[], Some(types::I64), Ty::Str),
        ("dt_timestamp", &[], Some(types::I64), Ty::I64),
        ("dt_from_timestamp", &[types::I64], Some(types::I64), Ty::Str),
        ("log_set_level", &[types::I64], None, Ty::Void),
        ("log_debug", &[types::I64], None, Ty::Void),
        ("log_info", &[types::I64], None, Ty::Void),
        ("log_warn", &[types::I64], None, Ty::Void),
        ("log_error", &[types::I64], None, Ty::Void),
        ("hash_sha256", &[types::I64], Some(types::I64), Ty::Str),
        ("hash_sha512", &[types::I64], Some(types::I64), Ty::Str),
        ("hash_hmac_sha256", &[types::I64, types::I64], Some(types::I64), Ty::Str),
        ("secrets_token_hex", &[types::I64], Some(types::I64), Ty::Str),
        ("secrets_randbelow", &[types::I64], Some(types::I64), Ty::I64),
        ("b64_encode", &[types::I64], Some(types::I64), Ty::Str),
        ("b64_decode", &[types::I64], Some(types::I64), Ty::Str),
        ("b64_urlsafe_encode", &[types::I64], Some(types::I64), Ty::Str),
        ("b64_urlsafe_decode", &[types::I64], Some(types::I64), Ty::Str),
        ("url_quote", &[types::I64], Some(types::I64), Ty::Str),
        ("url_unquote", &[types::I64], Some(types::I64), Ty::Str),
        ("csv_parse_row", &[types::I64], Some(types::I64), Ty::List(Box::new(Ty::Str))),
        ("csv_format_row", &[types::I64], Some(types::I64), Ty::Str),
        ("zlib_compress_b64", &[types::I64], Some(types::I64), Ty::Str),
        ("zlib_decompress_b64", &[types::I64], Some(types::I64), Ty::Str),
        ("uuid_v4", &[], Some(types::I64), Ty::Str),
        ("uuid_v7", &[], Some(types::I64), Ty::Str),
        ("subproc_run_stdout", &[types::I64], Some(types::I64), Ty::Str),
        ("subproc_run_status", &[types::I64], Some(types::I64), Ty::I64),
        ("test_assert_true", &[types::I8, types::I64], None, Ty::Void),
        ("test_assert_eq_int", &[types::I64, types::I64, types::I64], None, Ty::Void),
        ("test_assert_eq_str", &[types::I64, types::I64, types::I64], None, Ty::Void),
        ("test_summary", &[], Some(types::I64), Ty::I64),
        ("sqlite_open", &[types::I64], Some(types::I64), Ty::I64),
        ("sqlite_execute", &[types::I64, types::I64], Some(types::I8), Ty::Bool),
        ("sqlite_query_int", &[types::I64, types::I64], Some(types::I64), Ty::I64),
        ("sqlite_query_str", &[types::I64, types::I64], Some(types::I64), Ty::Str),
        ("sqlite_close", &[types::I64], None, Ty::Void),
        ("fs_append", &[types::I64, types::I64], Some(types::I8), Ty::Bool),
        ("fs_mkdir", &[types::I64], Some(types::I8), Ty::Bool),
        ("fs_rmdir", &[types::I64], Some(types::I8), Ty::Bool),
        ("fs_is_file", &[types::I64], Some(types::I8), Ty::Bool),
        ("fs_is_dir", &[types::I64], Some(types::I8), Ty::Bool),
        ("fs_copy", &[types::I64, types::I64], Some(types::I8), Ty::Bool),
        ("fs_rename", &[types::I64, types::I64], Some(types::I8), Ty::Bool),
        ("fs_size", &[types::I64], Some(types::I64), Ty::I64),
        ("fs_list_dir", &[types::I64], Some(types::I64), Ty::List(Box::new(Ty::Str))),
        ("env_set", &[types::I64, types::I64], Some(types::I8), Ty::Bool),
        ("env_remove", &[types::I64], Some(types::I8), Ty::Bool),
        ("env_has", &[types::I64], Some(types::I8), Ty::Bool),
        ("os_cwd", &[], Some(types::I64), Ty::Str),
        ("os_chdir", &[types::I64], Some(types::I8), Ty::Bool),
        ("os_name", &[], Some(types::I64), Ty::Str),
        ("os_arch", &[], Some(types::I64), Ty::Str),
        ("os_pid", &[], Some(types::I64), Ty::I64),
        ("os_exit", &[types::I64], None, Ty::Void),
        ("proc_run", &[types::I64], Some(types::I64), Ty::I64),
        ("proc_output", &[types::I64], Some(types::I64), Ty::Str),
        ("path_join", &[types::I64, types::I64], Some(types::I64), Ty::Str),
        ("path_basename", &[types::I64], Some(types::I64), Ty::Str),
        ("path_dirname", &[types::I64], Some(types::I64), Ty::Str),
        ("path_ext", &[types::I64], Some(types::I64), Ty::Str),
        ("cpu_count", &[], Some(types::I64), Ty::I64),
        ("thread_id", &[], Some(types::I64), Ty::I64),
        ("thread_sleep_ms", &[types::I64], None, Ty::Void),
        ("thread_spawn", &[types::I64, types::I64], Some(types::I64), Ty::I64),
        ("thread_join", &[types::I64], Some(types::I64), Ty::I64),
        ("thread_is_finished", &[types::I64], Some(types::I8), Ty::Bool),
        ("mutex_new", &[], Some(types::I64), Ty::I64),
        ("mutex_lock", &[types::I64], None, Ty::Void),
        ("mutex_unlock", &[types::I64], None, Ty::Void),
        ("mutex_free", &[types::I64], None, Ty::Void),
        ("atomic_new", &[types::I64], Some(types::I64), Ty::I64),
        ("atomic_load", &[types::I64], Some(types::I64), Ty::I64),
        ("atomic_store", &[types::I64, types::I64], None, Ty::Void),
        ("atomic_add", &[types::I64, types::I64], Some(types::I64), Ty::I64),
        ("atomic_cas", &[types::I64, types::I64, types::I64], Some(types::I8), Ty::Bool),
        ("atomic_free", &[types::I64], None, Ty::Void),
        ("chan_new", &[], Some(types::I64), Ty::I64),
        ("chan_send", &[types::I64, types::I64], Some(types::I8), Ty::Bool),
        ("chan_recv", &[types::I64], Some(types::I64), Ty::I64),
        ("chan_try_recv", &[types::I64], Some(types::I64), Ty::I64),
        ("chan_len", &[types::I64], Some(types::I64), Ty::I64),
        ("chan_close", &[types::I64], None, Ty::Void),
        ("chan_free", &[types::I64], None, Ty::Void),
        ("proc_spawn", &[types::I64], Some(types::I64), Ty::I64),
        ("proc_pid", &[types::I64], Some(types::I64), Ty::I64),
        ("proc_wait", &[types::I64], Some(types::I64), Ty::I64),
        ("proc_try_wait", &[types::I64], Some(types::I64), Ty::I64),
        ("proc_kill", &[types::I64], Some(types::I8), Ty::Bool),
        ("json_parse", &[types::I64], Some(types::I64), Ty::I64),
        ("json_is_valid", &[types::I64], Some(types::I8), Ty::Bool),
        ("json_get_str", &[types::I64, types::I64], Some(types::I64), Ty::Str),
        ("json_get_int", &[types::I64, types::I64], Some(types::I64), Ty::I64),
        ("json_get_float", &[types::I64, types::I64], Some(types::F64), Ty::F64),
        ("json_get_bool", &[types::I64, types::I64], Some(types::I8), Ty::Bool),
        ("json_has", &[types::I64, types::I64], Some(types::I8), Ty::Bool),
        ("json_stringify", &[types::I64], Some(types::I64), Ty::Str),
        ("json_obj_new", &[], Some(types::I64), Ty::I64),
        ("json_obj_set_str", &[types::I64, types::I64, types::I64], None, Ty::Void),
        ("json_obj_set_int", &[types::I64, types::I64, types::I64], None, Ty::Void),
        ("json_obj_set_bool", &[types::I64, types::I64, types::I8], None, Ty::Void),
        ("json_free", &[types::I64], None, Ty::Void),
        ("net_tcp_listen", &[types::I64], Some(types::I64), Ty::I64),
        ("net_tcp_local_port", &[types::I64], Some(types::I64), Ty::I64),
        ("net_tcp_accept", &[types::I64], Some(types::I64), Ty::I64),
        ("net_tcp_connect", &[types::I64], Some(types::I64), Ty::I64),
        ("net_tcp_write", &[types::I64, types::I64], Some(types::I64), Ty::I64),
        ("net_tcp_read", &[types::I64, types::I64], Some(types::I64), Ty::Str),
        ("net_tcp_close", &[types::I64], None, Ty::Void),
        ("net_tcp_listener_close", &[types::I64], None, Ty::Void),
        ("http_get", &[types::I64], Some(types::I64), Ty::Str),
        ("http_respond", &[types::I64, types::I64, types::I64, types::I64], Some(types::I64), Ty::I64),
        ("io_open", &[types::I64, types::I64], Some(types::I64), Ty::I64),
        ("io_read", &[types::I64], Some(types::I64), Ty::Str),
        ("io_read_n", &[types::I64, types::I64], Some(types::I64), Ty::Str),
        ("io_readline", &[types::I64], Some(types::I64), Ty::Str),
        ("io_readlines", &[types::I64], Some(types::I64), Ty::List(Box::new(Ty::Str))),
        ("io_write", &[types::I64, types::I64], Some(types::I64), Ty::I64),
        ("io_flush", &[types::I64], Some(types::I8), Ty::Bool),
        ("io_seek", &[types::I64, types::I64], Some(types::I64), Ty::I64),
        ("io_tell", &[types::I64], Some(types::I64), Ty::I64),
        ("io_close", &[types::I64], None, Ty::Void),
        ("fs_mkdir_all", &[types::I64], Some(types::I8), Ty::Bool),
        ("fs_remove_all", &[types::I64], Some(types::I8), Ty::Bool),
        ("fs_read_lines", &[types::I64], Some(types::I64), Ty::List(Box::new(Ty::Str))),
        ("os_argc", &[], Some(types::I64), Ty::I64),
        ("os_argv", &[types::I64], Some(types::I64), Ty::Str),
        ("os_args", &[], Some(types::I64), Ty::List(Box::new(Ty::Str))),
        ("os_home_dir", &[], Some(types::I64), Ty::Str),
        ("path_abs", &[types::I64], Some(types::I64), Ty::Str),
        ("path_is_abs", &[types::I64], Some(types::I8), Ty::Bool),
        ("time_now_sec", &[], Some(types::F64), Ty::F64),
        ("time_sleep_sec", &[types::F64], None, Ty::Void),
        ("time_monotonic_ms", &[], Some(types::I64), Ty::I64),
        ("time_monotonic_ns", &[], Some(types::I64), Ty::I64),
        ("time_perf_counter", &[], Some(types::F64), Ty::F64),
        ("time_utc_iso", &[], Some(types::I64), Ty::Str),
        ("time_format_utc", &[types::I64, types::I64], Some(types::I64), Ty::Str),
        ("tempfile_gettempdir", &[], Some(types::I64), Ty::Str),
        ("tempfile_mkstemp", &[types::I64, types::I64], Some(types::I64), Ty::Str),
        ("tempfile_mkdtemp", &[types::I64], Some(types::I64), Ty::Str),
        ("tempfile_write_temp", &[types::I64, types::I64, types::I64], Some(types::I64), Ty::Str),
        ("tempfile_cleanup", &[types::I64], Some(types::I8), Ty::Bool),
        ("net_tcp_set_timeout_ms", &[types::I64, types::I64], Some(types::I8), Ty::Bool),
        ("net_udp_bind", &[types::I64], Some(types::I64), Ty::I64),
        ("net_udp_local_port", &[types::I64], Some(types::I64), Ty::I64),
        ("net_udp_send_to", &[types::I64, types::I64, types::I64], Some(types::I64), Ty::I64),
        ("net_udp_recv_from", &[types::I64, types::I64], Some(types::I64), Ty::Str),
        ("net_udp_close", &[types::I64], None, Ty::Void),
        ("net_dns_lookup", &[types::I64], Some(types::I64), Ty::Str),
        ("http_post", &[types::I64, types::I64, types::I64], Some(types::I64), Ty::Str),
        ("__mayon_dbg_enter", &[types::I64, types::I64], None, Ty::Void),
        ("__mayon_dbg_exit", &[], None, Ty::Void),
        ("__mayon_dbg_step", &[types::I64, types::I64], None, Ty::Void),
        ("__mayon_dbg_set_local", &[types::I64, types::I64, types::I64], None, Ty::Void),
        ("breakpoint", &[], None, Ty::Void),
    ];

    for (name, params, ret, ty) in specs {
        let mut sig = module.make_signature();
        for &p in params {
            sig.params.push(AbiParam::new(p));
        }
        if let Some(r) = ret {
            sig.returns.push(AbiParam::new(r));
        }
        let id = module
            .declare_function(name, Linkage::Import, &sig)
            .map_err(|e| e.to_string())?;
        func_ids.insert(name.to_string(), (id, ty));
    }

    Ok(())
}

/// Compiles a [`TypedProgram`] into a native `.mylib` object archive on disk.
pub fn emit_mylib(program: &TypedProgram, out_path: &Path) -> Result<(), String> {
    emit_object_internal(program, out_path, None, false)
}

/// Compiles a [`TypedProgram`] into a native object file with `main` exported as `__mayon_main`.
pub fn emit_executable_object(program: &TypedProgram, out_path: &Path) -> Result<(), String> {
    emit_executable_object_with_entry(program, out_path, false)
}

/// Compiles a [`TypedProgram`] into a native object file, optionally emitting a C-ABI `main`
/// wrapper so the object can be linked directly by a system C linker without `rustc`.
pub fn emit_executable_object_with_entry(
    program: &TypedProgram,
    out_path: &Path,
    emit_c_main: bool,
) -> Result<(), String> {
    emit_object_internal(program, out_path, Some("__mayon_main"), emit_c_main)
}

fn emit_object_internal(
    program: &TypedProgram,
    out_path: &Path,
    export_main_as: Option<&str>,
    emit_c_main: bool,
) -> Result<(), String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("opt_level", "speed")
        .map_err(|e| e.to_string())?;
    #[cfg(not(windows))]
    flag_builder
        .set("is_pic", "true")
        .map_err(|e| e.to_string())?;
    let isa_builder = cranelift_native::builder().map_err(|e| e.to_string())?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| e.to_string())?;

    let obj_builder = ObjectBuilder::new(
        isa,
        "mayon_lib",
        cranelift_module::default_libcall_names(),
    )
    .map_err(|e| e.to_string())?;
    let mut module = ObjectModule::new(obj_builder);
    let mut func_ids: HashMap<String, (FuncId, Ty)> = HashMap::new();

    declare_runtime_imports(&mut module, &mut func_ids)?;

    for ext in &program.externals {
        let mut sig = module.make_signature();
        for (_, _, pty) in &ext.params {
            if let Some(ct) = cl_type(pty) {
                sig.params.push(AbiParam::new(ct));
            }
        }
        if let Some(ct) = cl_type(&ext.ret_type) {
            sig.returns.push(AbiParam::new(ct));
        }
        let id = module
            .declare_function(&ext.name, Linkage::Import, &sig)
            .map_err(|e| e.to_string())?;
        func_ids.insert(ext.name.clone(), (id, ext.ret_type.clone()));
    }

    for f in &program.functions {
        let mut sig = module.make_signature();
        for (_, _, pty) in &f.params {
            if let Some(ct) = cl_type(pty) {
                sig.params.push(AbiParam::new(ct));
            }
        }
        if let Some(ct) = cl_type(&f.ret_type) {
            sig.returns.push(AbiParam::new(ct));
        }
        let (symbol_name, linkage) = if f.name == "main" {
            if let Some(main_sym) = export_main_as {
                (main_sym, Linkage::Export)
            } else {
                (f.name.as_str(), Linkage::Local)
            }
        } else if f.exported {
            (f.name.as_str(), Linkage::Export)
        } else {
            (f.name.as_str(), Linkage::Local)
        };
        let id = module
            .declare_function(symbol_name, linkage, &sig)
            .map_err(|e| e.to_string())?;
        func_ids.insert(f.name.clone(), (id, f.ret_type.clone()));
    }

    let allow_inline_list =
        cfg!(target_pointer_width = "64") && program.externals.is_empty() && !program_uses_threads(program);
    let inlinable_fns = collect_inlinable_fns(program);
    let mut builder_ctx = FunctionBuilderContext::new();
    for f in &program.functions {
        compile_fn(f, &mut module, &mut builder_ctx, &func_ids, &inlinable_fns, allow_inline_list, false)?;
    }

    if emit_c_main {
        if let Some(&(mayon_main_id, _)) = func_ids.get("main") {
            let mut c_sig = module.make_signature();
            c_sig.returns.push(AbiParam::new(types::I32));
            let c_main_id = module
                .declare_function("main", Linkage::Export, &c_sig)
                .map_err(|e| e.to_string())?;
            let mut ctx = module.make_context();
            ctx.func.signature = c_sig;
            {
                let mut builder = FunctionBuilder::new(&mut ctx.func, &mut builder_ctx);
                let entry_bb = builder.create_block();
                builder.switch_to_block(entry_bb);
                builder.seal_block(entry_bb);

                let mayon_main_ref = module.declare_func_in_func(mayon_main_id, builder.func);
                let call = builder.ins().call(mayon_main_ref, &[]);
                let ret_val = builder.inst_results(call)[0];

                let (cleanup_id, _) = func_ids["__mayon_rt_cleanup"];
                let cleanup_ref = module.declare_func_in_func(cleanup_id, builder.func);
                builder.ins().call(cleanup_ref, &[]);

                let (print_exit_id, _) = func_ids["__mayon_print_exit"];
                let print_exit_ref = module.declare_func_in_func(print_exit_id, builder.func);
                builder.ins().call(print_exit_ref, &[ret_val]);

                let zero = builder.ins().iconst(types::I32, 0);
                builder.ins().return_(&[zero]);
                builder.finalize();
            }
            module
                .define_function(c_main_id, &mut ctx)
                .map_err(|e| e.to_string())?;
            module.clear_context(&mut ctx);
        }
    }

    let product = module.finish();
    let bytes = product.emit().map_err(|e| e.to_string())?;
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    fs::write(out_path, bytes).map_err(|e| e.to_string())
}

/// A compiled Cranelift JIT program ready for repeated execution without recompiling.
pub struct CompiledJitProgram {
    _module: JITModule,
    main_fn: extern "C" fn() -> i64,
}

impl CompiledJitProgram {
    /// Executes the compiled `main() -> int` entry point and cleans up runtime state.
    pub fn run(&self) -> i64 {
        // Serialize in-process JIT execution so __mayon_rt_cleanup() never frees
        // strings owned by a concurrently executing JIT run (e.g., parallel tests).
        static JIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _jit_guard = JIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let ret = (self.main_fn)();
        mayon_rt::__mayon_rt_cleanup();
        ret
    }
}

/// Compiles a [`TypedProgram`] with Cranelift JIT (`release = true` uses speed opt_level)
/// without executing it, returning a reusable [`CompiledJitProgram`].
pub fn jit_compile_with_opt(program: &TypedProgram, release: bool) -> Result<CompiledJitProgram, String> {
    jit_compile_internal(program, release, false)
}

/// Compiles a [`TypedProgram`] with Cranelift JIT (optimized) and executes `main() -> int`.
pub fn jit_run(program: &TypedProgram) -> Result<i64, String> {
    jit_run_with_opt(program, true)
}

/// Compiles a [`TypedProgram`] with Cranelift JIT (`release = true` uses speed opt_level) and runs `main()`.
pub fn jit_run_with_opt(program: &TypedProgram, release: bool) -> Result<i64, String> {
    jit_run_internal(program, release, false)
}

/// Compiles a [`TypedProgram`] with debug instrumentation and runs `main()` under `(mdb)`.
pub fn jit_run_debug(
    program: &TypedProgram,
    source_path: &str,
    source_text: &str,
) -> Result<i64, String> {
    mayon_rt::dbg_configure(source_path, source_text, true);
    let res = jit_run_internal(program, false, true);
    mayon_rt::dbg_reset();
    res
}

fn jit_run_internal(program: &TypedProgram, release: bool, debug_mode: bool) -> Result<i64, String> {
    Ok(jit_compile_internal(program, release, debug_mode)?.run())
}

fn jit_compile_internal(
    program: &TypedProgram,
    release: bool,
    debug_mode: bool,
) -> Result<CompiledJitProgram, String> {
    if !program.externals.is_empty() {
        return Err(
            "programs with external .myni imports cannot run in JIT mode; compile AOT with `mayon build` and link against the .mylib archive"
                .to_string(),
        );
    }

    let mut flag_builder = settings::builder();
    flag_builder
        .set("opt_level", if release { "speed" } else { "none" })
        .map_err(|e| e.to_string())?;
    let isa_builder = cranelift_native::builder().map_err(|e| e.to_string())?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| e.to_string())?;

    let mut jit_builder = JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
    jit_builder.symbol("print_int", mayon_rt::print_int as *const u8);
    jit_builder.symbol("print_float", mayon_rt::print_float as *const u8);
    jit_builder.symbol("print_bool", mayon_rt::print_bool as *const u8);
    jit_builder.symbol("print_str", mayon_rt::print_str as *const u8);
    jit_builder.symbol("__mayon_list_new", mayon_rt::__mayon_list_new as *const u8);
    jit_builder.symbol("__mayon_list_push", mayon_rt::__mayon_list_push as *const u8);
    jit_builder.symbol("__mayon_list_len", mayon_rt::__mayon_list_len as *const u8);
    jit_builder.symbol("__mayon_list_get", mayon_rt::__mayon_list_get as *const u8);
    jit_builder.symbol(
        "__mayon_list_get_unchecked",
        mayon_rt::__mayon_list_get_unchecked as *const u8,
    );
    jit_builder.symbol("__mayon_list_set", mayon_rt::__mayon_list_set as *const u8);
    jit_builder.symbol(
        "__mayon_list_retain",
        mayon_rt::__mayon_list_retain as *const u8,
    );
    jit_builder.symbol("__mayon_list_free", mayon_rt::__mayon_list_free as *const u8);
    jit_builder.symbol(
        "__mayon_struct_new",
        mayon_rt::__mayon_struct_new as *const u8,
    );
    jit_builder.symbol(
        "__mayon_struct_set",
        mayon_rt::__mayon_struct_set as *const u8,
    );
    jit_builder.symbol(
        "__mayon_struct_get",
        mayon_rt::__mayon_struct_get as *const u8,
    );
    jit_builder.symbol(
        "__mayon_struct_retain",
        mayon_rt::__mayon_struct_retain as *const u8,
    );
    jit_builder.symbol(
        "__mayon_struct_free",
        mayon_rt::__mayon_struct_free as *const u8,
    );
    jit_builder.symbol("dict_new", mayon_rt::dict_new as *const u8);
    jit_builder.symbol("__mayon_dict_set", mayon_rt::__mayon_dict_set as *const u8);
    jit_builder.symbol("__mayon_dict_get", mayon_rt::__mayon_dict_get as *const u8);
    jit_builder.symbol("__mayon_dict_has", mayon_rt::__mayon_dict_has as *const u8);
    jit_builder.symbol("__mayon_dict_len", mayon_rt::__mayon_dict_len as *const u8);
    jit_builder.symbol(
        "__mayon_dict_retain",
        mayon_rt::__mayon_dict_retain as *const u8,
    );
    jit_builder.symbol("__mayon_dict_free", mayon_rt::__mayon_dict_free as *const u8);
    jit_builder.symbol(
        "__mayon_panic_div_zero",
        mayon_rt::__mayon_panic_div_zero as *const u8,
    );
    jit_builder.symbol(
        "__mayon_panic_div_zero_at",
        mayon_rt::__mayon_panic_div_zero_at as *const u8,
    );
    jit_builder.symbol(
        "__mayon_panic_contract",
        mayon_rt::__mayon_panic_contract as *const u8,
    );
    jit_builder.symbol(
        "__mayon_panic_contract_at",
        mayon_rt::__mayon_panic_contract_at as *const u8,
    );
    jit_builder.symbol("__mayon_str_len", mayon_rt::__mayon_str_len as *const u8);
    jit_builder.symbol("__mayon_str_eq", mayon_rt::__mayon_str_eq as *const u8);
    jit_builder.symbol(
        "__mayon_str_concat",
        mayon_rt::__mayon_str_concat as *const u8,
    );
    jit_builder.symbol("__mayon_str_retain", mayon_rt::__mayon_str_retain as *const u8);
    jit_builder.symbol("__mayon_str_free", mayon_rt::__mayon_str_free as *const u8);
    jit_builder.symbol(
        "__mayon_rt_cleanup",
        mayon_rt::__mayon_rt_cleanup as *const u8,
    );
    jit_builder.symbol(
        "__mayon_print_exit",
        mayon_rt::__mayon_print_exit as *const u8,
    );
    jit_builder.symbol(
        "__mayon_list_set_elem_drop",
        mayon_rt::__mayon_list_set_elem_drop as *const u8,
    );
    jit_builder.symbol(
        "__mayon_struct_set_field_drop",
        mayon_rt::__mayon_struct_set_field_drop as *const u8,
    );
    jit_builder.symbol(
        "__mayon_dict_set_val_drop",
        mayon_rt::__mayon_dict_set_val_drop as *const u8,
    );
    jit_builder.symbol("last_error", mayon_rt::last_error as *const u8);
    jit_builder.symbol("clear_error", mayon_rt::clear_error as *const u8);
    jit_builder.symbol("fs_write", mayon_rt::fs_write as *const u8);
    jit_builder.symbol("fs_read", mayon_rt::fs_read as *const u8);
    jit_builder.symbol("fs_exists", mayon_rt::fs_exists as *const u8);
    jit_builder.symbol("fs_remove", mayon_rt::fs_remove as *const u8);
    jit_builder.symbol("env_get", mayon_rt::env_get as *const u8);
    jit_builder.symbol("time_now_ms", mayon_rt::time_now_ms as *const u8);
    jit_builder.symbol("time_sleep_ms", mayon_rt::time_sleep_ms as *const u8);
    jit_builder.symbol("mayon_abs", mayon_rt::mayon_abs as *const u8);
    jit_builder.symbol("mayon_min", mayon_rt::mayon_min as *const u8);
    jit_builder.symbol("mayon_max", mayon_rt::mayon_max as *const u8);
    jit_builder.symbol("mayon_sum_list", mayon_rt::mayon_sum_list as *const u8);
    jit_builder.symbol("mayon_iter_range", mayon_rt::mayon_iter_range as *const u8);
    jit_builder.symbol("mayon_iter_has_next", mayon_rt::mayon_iter_has_next as *const u8);
    jit_builder.symbol("mayon_iter_next", mayon_rt::mayon_iter_next as *const u8);
    jit_builder.symbol("mayon_float_to_int", mayon_rt::mayon_float_to_int as *const u8);
    jit_builder.symbol("mayon_bool_to_int", mayon_rt::mayon_bool_to_int as *const u8);
    jit_builder.symbol("mayon_str_to_int", mayon_rt::mayon_str_to_int as *const u8);
    jit_builder.symbol("mayon_int_to_float", mayon_rt::mayon_int_to_float as *const u8);
    jit_builder.symbol("mayon_bool_to_float", mayon_rt::mayon_bool_to_float as *const u8);
    jit_builder.symbol("mayon_str_to_float", mayon_rt::mayon_str_to_float as *const u8);
    jit_builder.symbol("mayon_int_to_str", mayon_rt::mayon_int_to_str as *const u8);
    jit_builder.symbol("mayon_float_to_str", mayon_rt::mayon_float_to_str as *const u8);
    jit_builder.symbol("mayon_bool_to_str", mayon_rt::mayon_bool_to_str as *const u8);
    jit_builder.symbol("mayon_int_to_bool", mayon_rt::mayon_int_to_bool as *const u8);
    jit_builder.symbol("mayon_float_to_bool", mayon_rt::mayon_float_to_bool as *const u8);
    jit_builder.symbol("mayon_str_to_bool", mayon_rt::mayon_str_to_bool as *const u8);
    jit_builder.symbol("mayon_task_spawn", mayon_rt::mayon_task_spawn as *const u8);
    jit_builder.symbol("mayon_task_await", mayon_rt::mayon_task_await as *const u8);
    jit_builder.symbol("math_sin", mayon_rt::math_sin as *const u8);
    jit_builder.symbol("math_cos", mayon_rt::math_cos as *const u8);
    jit_builder.symbol("math_tan", mayon_rt::math_tan as *const u8);
    jit_builder.symbol("math_sqrt", mayon_rt::math_sqrt as *const u8);
    jit_builder.symbol("math_pow", mayon_rt::math_pow as *const u8);
    jit_builder.symbol("math_log", mayon_rt::math_log as *const u8);
    jit_builder.symbol("math_log10", mayon_rt::math_log10 as *const u8);
    jit_builder.symbol("math_exp", mayon_rt::math_exp as *const u8);
    jit_builder.symbol("math_floor", mayon_rt::math_floor as *const u8);
    jit_builder.symbol("math_ceil", mayon_rt::math_ceil as *const u8);
    jit_builder.symbol("math_round", mayon_rt::math_round as *const u8);
    jit_builder.symbol("math_fabs", mayon_rt::math_fabs as *const u8);
    jit_builder.symbol("math_pi", mayon_rt::math_pi as *const u8);
    jit_builder.symbol("math_e", mayon_rt::math_e as *const u8);
    jit_builder.symbol("re_is_match", mayon_rt::re_is_match as *const u8);
    jit_builder.symbol("re_find", mayon_rt::re_find as *const u8);
    jit_builder.symbol("re_replace", mayon_rt::re_replace as *const u8);
    jit_builder.symbol("re_split", mayon_rt::re_split as *const u8);
    jit_builder.symbol("dt_now_utc", mayon_rt::dt_now_utc as *const u8);
    jit_builder.symbol("dt_today", mayon_rt::dt_today as *const u8);
    jit_builder.symbol("dt_timestamp", mayon_rt::dt_timestamp as *const u8);
    jit_builder.symbol("dt_from_timestamp", mayon_rt::dt_from_timestamp as *const u8);
    jit_builder.symbol("log_set_level", mayon_rt::log_set_level as *const u8);
    jit_builder.symbol("log_debug", mayon_rt::log_debug as *const u8);
    jit_builder.symbol("log_info", mayon_rt::log_info as *const u8);
    jit_builder.symbol("log_warn", mayon_rt::log_warn as *const u8);
    jit_builder.symbol("log_error", mayon_rt::log_error as *const u8);
    jit_builder.symbol("hash_sha256", mayon_rt::hash_sha256 as *const u8);
    jit_builder.symbol("hash_sha512", mayon_rt::hash_sha512 as *const u8);
    jit_builder.symbol("hash_hmac_sha256", mayon_rt::hash_hmac_sha256 as *const u8);
    jit_builder.symbol("secrets_token_hex", mayon_rt::secrets_token_hex as *const u8);
    jit_builder.symbol("secrets_randbelow", mayon_rt::secrets_randbelow as *const u8);
    jit_builder.symbol("b64_encode", mayon_rt::b64_encode as *const u8);
    jit_builder.symbol("b64_decode", mayon_rt::b64_decode as *const u8);
    jit_builder.symbol("b64_urlsafe_encode", mayon_rt::b64_urlsafe_encode as *const u8);
    jit_builder.symbol("b64_urlsafe_decode", mayon_rt::b64_urlsafe_decode as *const u8);
    jit_builder.symbol("url_quote", mayon_rt::url_quote as *const u8);
    jit_builder.symbol("url_unquote", mayon_rt::url_unquote as *const u8);
    jit_builder.symbol("csv_parse_row", mayon_rt::csv_parse_row as *const u8);
    jit_builder.symbol("csv_format_row", mayon_rt::csv_format_row as *const u8);
    jit_builder.symbol("zlib_compress_b64", mayon_rt::zlib_compress_b64 as *const u8);
    jit_builder.symbol("zlib_decompress_b64", mayon_rt::zlib_decompress_b64 as *const u8);
    jit_builder.symbol("uuid_v4", mayon_rt::uuid_v4 as *const u8);
    jit_builder.symbol("uuid_v7", mayon_rt::uuid_v7 as *const u8);
    jit_builder.symbol("subproc_run_stdout", mayon_rt::subproc_run_stdout as *const u8);
    jit_builder.symbol("subproc_run_status", mayon_rt::subproc_run_status as *const u8);
    jit_builder.symbol("test_assert_true", mayon_rt::test_assert_true as *const u8);
    jit_builder.symbol("test_assert_eq_int", mayon_rt::test_assert_eq_int as *const u8);
    jit_builder.symbol("test_assert_eq_str", mayon_rt::test_assert_eq_str as *const u8);
    jit_builder.symbol("test_summary", mayon_rt::test_summary as *const u8);
    jit_builder.symbol("sqlite_open", mayon_rt::sqlite_open as *const u8);
    jit_builder.symbol("sqlite_execute", mayon_rt::sqlite_execute as *const u8);
    jit_builder.symbol("sqlite_query_int", mayon_rt::sqlite_query_int as *const u8);
    jit_builder.symbol("sqlite_query_str", mayon_rt::sqlite_query_str as *const u8);
    jit_builder.symbol("sqlite_close", mayon_rt::sqlite_close as *const u8);
    jit_builder.symbol("fs_append", mayon_rt::fs_append as *const u8);
    jit_builder.symbol("fs_mkdir", mayon_rt::fs_mkdir as *const u8);
    jit_builder.symbol("fs_rmdir", mayon_rt::fs_rmdir as *const u8);
    jit_builder.symbol("fs_is_file", mayon_rt::fs_is_file as *const u8);
    jit_builder.symbol("fs_is_dir", mayon_rt::fs_is_dir as *const u8);
    jit_builder.symbol("fs_copy", mayon_rt::fs_copy as *const u8);
    jit_builder.symbol("fs_rename", mayon_rt::fs_rename as *const u8);
    jit_builder.symbol("fs_size", mayon_rt::fs_size as *const u8);
    jit_builder.symbol("fs_list_dir", mayon_rt::fs_list_dir as *const u8);
    jit_builder.symbol("env_set", mayon_rt::env_set as *const u8);
    jit_builder.symbol("env_remove", mayon_rt::env_remove as *const u8);
    jit_builder.symbol("env_has", mayon_rt::env_has as *const u8);
    jit_builder.symbol("os_cwd", mayon_rt::os_cwd as *const u8);
    jit_builder.symbol("os_chdir", mayon_rt::os_chdir as *const u8);
    jit_builder.symbol("os_name", mayon_rt::os_name as *const u8);
    jit_builder.symbol("os_arch", mayon_rt::os_arch as *const u8);
    jit_builder.symbol("os_pid", mayon_rt::os_pid as *const u8);
    jit_builder.symbol("os_exit", mayon_rt::os_exit as *const u8);
    jit_builder.symbol("proc_run", mayon_rt::proc_run as *const u8);
    jit_builder.symbol("proc_output", mayon_rt::proc_output as *const u8);
    jit_builder.symbol("path_join", mayon_rt::path_join as *const u8);
    jit_builder.symbol("path_basename", mayon_rt::path_basename as *const u8);
    jit_builder.symbol("path_dirname", mayon_rt::path_dirname as *const u8);
    jit_builder.symbol("path_ext", mayon_rt::path_ext as *const u8);
    jit_builder.symbol("cpu_count", mayon_rt::cpu_count as *const u8);
    jit_builder.symbol("thread_id", mayon_rt::thread_id as *const u8);
    jit_builder.symbol("thread_sleep_ms", mayon_rt::thread_sleep_ms as *const u8);
    jit_builder.symbol("thread_spawn", mayon_rt::thread_spawn as *const u8);
    jit_builder.symbol("thread_join", mayon_rt::thread_join as *const u8);
    jit_builder.symbol("thread_is_finished", mayon_rt::thread_is_finished as *const u8);
    jit_builder.symbol("mutex_new", mayon_rt::mutex_new as *const u8);
    jit_builder.symbol("mutex_lock", mayon_rt::mutex_lock as *const u8);
    jit_builder.symbol("mutex_unlock", mayon_rt::mutex_unlock as *const u8);
    jit_builder.symbol("mutex_free", mayon_rt::mutex_free as *const u8);
    jit_builder.symbol("atomic_new", mayon_rt::atomic_new as *const u8);
    jit_builder.symbol("atomic_load", mayon_rt::atomic_load as *const u8);
    jit_builder.symbol("atomic_store", mayon_rt::atomic_store as *const u8);
    jit_builder.symbol("atomic_add", mayon_rt::atomic_add as *const u8);
    jit_builder.symbol("atomic_cas", mayon_rt::atomic_cas as *const u8);
    jit_builder.symbol("atomic_free", mayon_rt::atomic_free as *const u8);
    jit_builder.symbol("chan_new", mayon_rt::chan_new as *const u8);
    jit_builder.symbol("chan_send", mayon_rt::chan_send as *const u8);
    jit_builder.symbol("chan_recv", mayon_rt::chan_recv as *const u8);
    jit_builder.symbol("chan_try_recv", mayon_rt::chan_try_recv as *const u8);
    jit_builder.symbol("chan_len", mayon_rt::chan_len as *const u8);
    jit_builder.symbol("chan_close", mayon_rt::chan_close as *const u8);
    jit_builder.symbol("chan_free", mayon_rt::chan_free as *const u8);
    jit_builder.symbol("proc_spawn", mayon_rt::proc_spawn as *const u8);
    jit_builder.symbol("proc_pid", mayon_rt::proc_pid as *const u8);
    jit_builder.symbol("proc_wait", mayon_rt::proc_wait as *const u8);
    jit_builder.symbol("proc_try_wait", mayon_rt::proc_try_wait as *const u8);
    jit_builder.symbol("proc_kill", mayon_rt::proc_kill as *const u8);
    jit_builder.symbol("json_parse", mayon_rt::json_parse as *const u8);
    jit_builder.symbol("json_is_valid", mayon_rt::json_is_valid as *const u8);
    jit_builder.symbol("json_get_str", mayon_rt::json_get_str as *const u8);
    jit_builder.symbol("json_get_int", mayon_rt::json_get_int as *const u8);
    jit_builder.symbol("json_get_float", mayon_rt::json_get_float as *const u8);
    jit_builder.symbol("json_get_bool", mayon_rt::json_get_bool as *const u8);
    jit_builder.symbol("json_has", mayon_rt::json_has as *const u8);
    jit_builder.symbol("json_stringify", mayon_rt::json_stringify as *const u8);
    jit_builder.symbol("json_obj_new", mayon_rt::json_obj_new as *const u8);
    jit_builder.symbol("json_obj_set_str", mayon_rt::json_obj_set_str as *const u8);
    jit_builder.symbol("json_obj_set_int", mayon_rt::json_obj_set_int as *const u8);
    jit_builder.symbol("json_obj_set_bool", mayon_rt::json_obj_set_bool as *const u8);
    jit_builder.symbol("json_free", mayon_rt::json_free as *const u8);
    jit_builder.symbol("net_tcp_listen", mayon_rt::net_tcp_listen as *const u8);
    jit_builder.symbol("net_tcp_local_port", mayon_rt::net_tcp_local_port as *const u8);
    jit_builder.symbol("net_tcp_accept", mayon_rt::net_tcp_accept as *const u8);
    jit_builder.symbol("net_tcp_connect", mayon_rt::net_tcp_connect as *const u8);
    jit_builder.symbol("net_tcp_write", mayon_rt::net_tcp_write as *const u8);
    jit_builder.symbol("net_tcp_read", mayon_rt::net_tcp_read as *const u8);
    jit_builder.symbol("net_tcp_close", mayon_rt::net_tcp_close as *const u8);
    jit_builder.symbol("net_tcp_listener_close", mayon_rt::net_tcp_listener_close as *const u8);
    jit_builder.symbol("http_get", mayon_rt::http_get as *const u8);
    jit_builder.symbol("http_respond", mayon_rt::http_respond as *const u8);
    jit_builder.symbol("io_open", mayon_rt::io_open as *const u8);
    jit_builder.symbol("io_read", mayon_rt::io_read as *const u8);
    jit_builder.symbol("io_read_n", mayon_rt::io_read_n as *const u8);
    jit_builder.symbol("io_readline", mayon_rt::io_readline as *const u8);
    jit_builder.symbol("io_readlines", mayon_rt::io_readlines as *const u8);
    jit_builder.symbol("io_write", mayon_rt::io_write as *const u8);
    jit_builder.symbol("io_flush", mayon_rt::io_flush as *const u8);
    jit_builder.symbol("io_seek", mayon_rt::io_seek as *const u8);
    jit_builder.symbol("io_tell", mayon_rt::io_tell as *const u8);
    jit_builder.symbol("io_close", mayon_rt::io_close as *const u8);
    jit_builder.symbol("fs_mkdir_all", mayon_rt::fs_mkdir_all as *const u8);
    jit_builder.symbol("fs_remove_all", mayon_rt::fs_remove_all as *const u8);
    jit_builder.symbol("fs_read_lines", mayon_rt::fs_read_lines as *const u8);
    jit_builder.symbol("os_argc", mayon_rt::os_argc as *const u8);
    jit_builder.symbol("os_argv", mayon_rt::os_argv as *const u8);
    jit_builder.symbol("os_args", mayon_rt::os_args as *const u8);
    jit_builder.symbol("os_home_dir", mayon_rt::os_home_dir as *const u8);
    jit_builder.symbol("path_abs", mayon_rt::path_abs as *const u8);
    jit_builder.symbol("path_is_abs", mayon_rt::path_is_abs as *const u8);
    jit_builder.symbol("time_now_sec", mayon_rt::time_now_sec as *const u8);
    jit_builder.symbol("time_sleep_sec", mayon_rt::time_sleep_sec as *const u8);
    jit_builder.symbol("time_monotonic_ms", mayon_rt::time_monotonic_ms as *const u8);
    jit_builder.symbol("time_monotonic_ns", mayon_rt::time_monotonic_ns as *const u8);
    jit_builder.symbol("time_perf_counter", mayon_rt::time_perf_counter as *const u8);
    jit_builder.symbol("time_utc_iso", mayon_rt::time_utc_iso as *const u8);
    jit_builder.symbol("time_format_utc", mayon_rt::time_format_utc as *const u8);
    jit_builder.symbol("tempfile_gettempdir", mayon_rt::tempfile_gettempdir as *const u8);
    jit_builder.symbol("tempfile_mkstemp", mayon_rt::tempfile_mkstemp as *const u8);
    jit_builder.symbol("tempfile_mkdtemp", mayon_rt::tempfile_mkdtemp as *const u8);
    jit_builder.symbol("tempfile_write_temp", mayon_rt::tempfile_write_temp as *const u8);
    jit_builder.symbol("tempfile_cleanup", mayon_rt::tempfile_cleanup as *const u8);
    jit_builder.symbol("net_tcp_set_timeout_ms", mayon_rt::net_tcp_set_timeout_ms as *const u8);
    jit_builder.symbol("net_udp_bind", mayon_rt::net_udp_bind as *const u8);
    jit_builder.symbol("net_udp_local_port", mayon_rt::net_udp_local_port as *const u8);
    jit_builder.symbol("net_udp_send_to", mayon_rt::net_udp_send_to as *const u8);
    jit_builder.symbol("net_udp_recv_from", mayon_rt::net_udp_recv_from as *const u8);
    jit_builder.symbol("net_udp_close", mayon_rt::net_udp_close as *const u8);
    jit_builder.symbol("net_dns_lookup", mayon_rt::net_dns_lookup as *const u8);
    jit_builder.symbol("http_post", mayon_rt::http_post as *const u8);
    jit_builder.symbol("__mayon_dbg_enter", mayon_rt::__mayon_dbg_enter as *const u8);
    jit_builder.symbol("__mayon_dbg_exit", mayon_rt::__mayon_dbg_exit as *const u8);
    jit_builder.symbol("__mayon_dbg_step", mayon_rt::__mayon_dbg_step as *const u8);
    jit_builder.symbol("__mayon_dbg_set_local", mayon_rt::__mayon_dbg_set_local as *const u8);
    jit_builder.symbol("breakpoint", mayon_rt::breakpoint as *const u8);

    let mut module = JITModule::new(jit_builder);
    let mut func_ids: HashMap<String, (FuncId, Ty)> = HashMap::new();

    declare_runtime_imports(&mut module, &mut func_ids)?;

    for f in &program.functions {
        let mut sig = module.make_signature();
        for (_, _, pty) in &f.params {
            if let Some(ct) = cl_type(pty) {
                sig.params.push(AbiParam::new(ct));
            }
        }
        if let Some(ct) = cl_type(&f.ret_type) {
            sig.returns.push(AbiParam::new(ct));
        }
        let id = module
            .declare_function(&f.name, Linkage::Export, &sig)
            .map_err(|e| e.to_string())?;
        func_ids.insert(f.name.clone(), (id, f.ret_type.clone()));
    }

    let allow_inline_list = !debug_mode
        && cfg!(target_pointer_width = "64")
        && program.externals.is_empty()
        && !program_uses_threads(program);
    let inlinable_fns = if debug_mode {
        HashMap::new()
    } else {
        collect_inlinable_fns(program)
    };
    let mut builder_ctx = FunctionBuilderContext::new();
    for f in &program.functions {
        compile_fn(
            f,
            &mut module,
            &mut builder_ctx,
            &func_ids,
            &inlinable_fns,
            allow_inline_list,
            debug_mode,
        )?;
    }

    module.finalize_definitions().map_err(|e| e.to_string())?;

    let (main_id, main_ret) = func_ids
        .get("main")
        .ok_or_else(|| "no `main` function found".to_string())?;
    if *main_ret != Ty::I64 {
        return Err(format!("`main` must return `int`, found {}", main_ret));
    }

    let code_ptr = module.get_finalized_function(*main_id);
    let main_fn: extern "C" fn() -> i64 = unsafe { std::mem::transmute(code_ptr) };
    Ok(CompiledJitProgram {
        _module: module,
        main_fn,
    })
}

fn program_uses_threads(program: &TypedProgram) -> bool {
    fn stmt_uses_threads(s: &TypedStmt) -> bool {
        match s {
            TypedStmt::Let { value, .. }
            | TypedStmt::Assign { value, .. }
            | TypedStmt::ExprStmt { expr: value, .. } => expr_uses_threads(value),
            TypedStmt::FieldAssign { target, value, .. } => {
                expr_uses_threads(target) || expr_uses_threads(value)
            }
            TypedStmt::IndexAssign {
                target,
                index,
                value,
                ..
            } => expr_uses_threads(target) || expr_uses_threads(index) || expr_uses_threads(value),
            TypedStmt::Return { value, .. } => value.as_ref().is_some_and(expr_uses_threads),
            TypedStmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                expr_uses_threads(cond)
                    || then_body.iter().any(stmt_uses_threads)
                    || else_body.iter().any(stmt_uses_threads)
            }
            TypedStmt::While { cond, body, .. } => {
                expr_uses_threads(cond) || body.iter().any(stmt_uses_threads)
            }
            TypedStmt::Match {
                scrutinee, arms, ..
            } => {
                expr_uses_threads(scrutinee)
                    || arms.iter().any(|a| a.body.iter().any(stmt_uses_threads))
            }
            TypedStmt::Break(_, _) | TypedStmt::Continue(_, _) => false,
        }
    }
    fn expr_uses_threads(e: &TypedExpr) -> bool {
        match &e.kind {
            TypedExprKind::Call { callee, args } => {
                callee == "thread_spawn" || args.iter().any(expr_uses_threads)
            }
            TypedExprKind::FuncAddr(_) | TypedExprKind::AsyncCall { .. } => true,
            TypedExprKind::Await(inner) => expr_uses_threads(inner),
            TypedExprKind::ListLit(es)
            | TypedExprKind::StructInit { args: es, .. }
            | TypedExprKind::EnumInit { args: es, .. } => es.iter().any(expr_uses_threads),
            TypedExprKind::DictLit(entries) => entries
                .iter()
                .any(|(k, v)| expr_uses_threads(k) || expr_uses_threads(v)),
            TypedExprKind::Try { expr } => expr_uses_threads(expr),
            TypedExprKind::Index { target, index, .. } => {
                expr_uses_threads(target) || expr_uses_threads(index)
            }
            TypedExprKind::MethodCall { target, args, .. } => {
                expr_uses_threads(target) || args.iter().any(expr_uses_threads)
            }
            TypedExprKind::FieldAccess { target, .. } => expr_uses_threads(target),
            TypedExprKind::Unary { expr, .. } => expr_uses_threads(expr),
            TypedExprKind::Binary { lhs, rhs, .. } => {
                expr_uses_threads(lhs) || expr_uses_threads(rhs)
            }
            _ => false,
        }
    }
    program
        .functions
        .iter()
        .any(|f| f.body.iter().any(stmt_uses_threads))
}

fn is_heap_ty(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Str
            | Ty::List(_)
            | Ty::Dict(_, _)
            | Ty::Struct(_)
            | Ty::Enum(_)
            | Ty::Option(_)
            | Ty::Result(_, _)
    )
}

fn is_scalar_inline_ty(ty: &Ty) -> bool {
    matches!(ty, Ty::I64 | Ty::F64 | Ty::Bool)
}

fn count_stmts(stmts: &[TypedStmt]) -> usize {
    let mut n = 0usize;
    for s in stmts {
        n += 1;
        match s {
            TypedStmt::If {
                then_body,
                else_body,
                ..
            } => {
                n += count_stmts(then_body) + count_stmts(else_body);
            }
            TypedStmt::While { body, .. } => {
                n += count_stmts(body);
            }
            TypedStmt::Match { arms, .. } => {
                for a in arms {
                    n += count_stmts(&a.body);
                }
            }
            _ => {}
        }
    }
    n
}

fn stmts_have_loop_or_funcaddr(stmts: &[TypedStmt]) -> bool {
    fn expr_bad(e: &TypedExpr) -> bool {
        match &e.kind {
            TypedExprKind::FuncAddr(_)
            | TypedExprKind::ListLit(_)
            | TypedExprKind::DictLit(_)
            | TypedExprKind::StructInit { .. }
            | TypedExprKind::EnumInit { .. }
            | TypedExprKind::Try { .. } => true,
            TypedExprKind::Call { args, .. } => args.iter().any(expr_bad),
            TypedExprKind::MethodCall { target, args, .. } => {
                expr_bad(target) || args.iter().any(expr_bad)
            }
            TypedExprKind::Index { target, index, .. } => expr_bad(target) || expr_bad(index),
            TypedExprKind::FieldAccess { target, .. } | TypedExprKind::Unary { expr: target, .. } => {
                expr_bad(target)
            }
            TypedExprKind::Binary { lhs, rhs, .. } => expr_bad(lhs) || expr_bad(rhs),
            _ => false,
        }
    }
    for s in stmts {
        match s {
            TypedStmt::While { .. } => return true,
            TypedStmt::Let { value, .. }
            | TypedStmt::Assign { value, .. }
            | TypedStmt::ExprStmt { expr: value, .. } => {
                if expr_bad(value) {
                    return true;
                }
            }
            TypedStmt::Return { value, .. } => {
                if value.as_ref().is_some_and(expr_bad) {
                    return true;
                }
            }
            TypedStmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                if expr_bad(cond)
                    || stmts_have_loop_or_funcaddr(then_body)
                    || stmts_have_loop_or_funcaddr(else_body)
                {
                    return true;
                }
            }
            TypedStmt::Match {
                scrutinee, arms, ..
            } => {
                if expr_bad(scrutinee) || arms.iter().any(|a| stmts_have_loop_or_funcaddr(&a.body)) {
                    return true;
                }
            }
            TypedStmt::FieldAssign { .. } | TypedStmt::IndexAssign { .. } => return true,
            TypedStmt::Break(_, _) | TypedStmt::Continue(_, _) => return true,
        }
    }
    false
}

fn collect_inlinable_fns(program: &TypedProgram) -> HashMap<String, TypedFn> {
    let mut out = HashMap::new();
    for f in &program.functions {
        if f.name == "main" || !f.contracts.is_empty() {
            continue;
        }
        if !is_scalar_inline_ty(&f.ret_type) {
            continue;
        }
        if !f.params.iter().all(|(_, _, ty)| is_scalar_inline_ty(ty)) {
            continue;
        }
        if count_stmts(&f.body) > 16 || stmts_have_loop_or_funcaddr(&f.body) {
            continue;
        }
        out.insert(f.name.clone(), f.clone());
    }
    out
}

/// Collects `List` variable names that are indexed or `.len()`-checked in `body`
/// and are never reassigned, pushed to, or passed to a function call in `body`.
fn collect_hoistable_lists(
    cond: &TypedExpr,
    body: &[TypedStmt],
    vars: &HashMap<String, (Variable, Ty)>,
) -> Vec<String> {
    use std::collections::HashSet;
    let mut used: HashSet<String> = HashSet::new();
    let mut tainted: HashSet<String> = HashSet::new();

    fn scan_expr(
        e: &TypedExpr,
        used: &mut HashSet<String>,
        tainted: &mut HashSet<String>,
    ) {
        match &e.kind {
            TypedExprKind::Index { target, index, .. } => {
                if let TypedExprKind::Var(name) = &target.kind {
                    used.insert(name.clone());
                } else {
                    scan_expr(target, used, tainted);
                }
                scan_expr(index, used, tainted);
            }
            TypedExprKind::MethodCall {
                target,
                method,
                args,
            } => {
                if let TypedExprKind::Var(name) = &target.kind {
                    if method == "len" {
                        used.insert(name.clone());
                    } else {
                        tainted.insert(name.clone());
                    }
                } else {
                    scan_expr(target, used, tainted);
                }
                for a in args {
                    if let TypedExprKind::Var(name) = &a.kind {
                        tainted.insert(name.clone());
                    } else {
                        scan_expr(a, used, tainted);
                    }
                }
            }
            TypedExprKind::Call { args, .. } => {
                for a in args {
                    if let TypedExprKind::Var(name) = &a.kind {
                        tainted.insert(name.clone());
                    } else {
                        scan_expr(a, used, tainted);
                    }
                }
            }
            TypedExprKind::ListLit(es)
            | TypedExprKind::StructInit { args: es, .. }
            | TypedExprKind::EnumInit { args: es, .. } => {
                for a in es {
                    scan_expr(a, used, tainted);
                }
            }
            TypedExprKind::DictLit(entries) => {
                for (k, v) in entries {
                    scan_expr(k, used, tainted);
                    scan_expr(v, used, tainted);
                }
            }
            TypedExprKind::FieldAccess { target, .. }
            | TypedExprKind::Unary { expr: target, .. }
            | TypedExprKind::Try { expr: target } => {
                scan_expr(target, used, tainted);
            }
            TypedExprKind::Binary { lhs, rhs, .. } => {
                scan_expr(lhs, used, tainted);
                scan_expr(rhs, used, tainted);
            }
            _ => {}
        }
    }

    fn scan_stmts(
        stmts: &[TypedStmt],
        used: &mut HashSet<String>,
        tainted: &mut HashSet<String>,
    ) {
        for s in stmts {
            match s {
                TypedStmt::Let { name, value, .. } => {
                    tainted.insert(name.clone());
                    scan_expr(value, used, tainted);
                }
                TypedStmt::Assign { target, value, .. } => {
                    tainted.insert(target.clone());
                    scan_expr(value, used, tainted);
                }
                TypedStmt::IndexAssign {
                    target,
                    index,
                    value,
                    ..
                } => {
                    if let TypedExprKind::Var(name) = &target.kind {
                        used.insert(name.clone());
                    } else {
                        scan_expr(target, used, tainted);
                    }
                    scan_expr(index, used, tainted);
                    scan_expr(value, used, tainted);
                }
                TypedStmt::FieldAssign { target, value, .. } => {
                    scan_expr(target, used, tainted);
                    scan_expr(value, used, tainted);
                }
                TypedStmt::Return { value, .. } => {
                    if let Some(v) = value {
                        scan_expr(v, used, tainted);
                    }
                }
                TypedStmt::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    scan_expr(cond, used, tainted);
                    scan_stmts(then_body, used, tainted);
                    scan_stmts(else_body, used, tainted);
                }
                TypedStmt::While { cond, body, .. } => {
                    scan_expr(cond, used, tainted);
                    scan_stmts(body, used, tainted);
                }
                TypedStmt::Match {
                    scrutinee, arms, ..
                } => {
                    scan_expr(scrutinee, used, tainted);
                    for a in arms {
                        scan_stmts(&a.body, used, tainted);
                    }
                }
                TypedStmt::ExprStmt { expr, .. } => scan_expr(expr, used, tainted),
                TypedStmt::Break(_, _) | TypedStmt::Continue(_, _) => {}
            }
        }
    }

    scan_expr(cond, &mut used, &mut tainted);
    scan_stmts(body, &mut used, &mut tainted);

    let mut result: Vec<String> = used
        .into_iter()
        .filter(|name| {
            !tainted.contains(name)
                && vars
                    .get(name)
                    .is_some_and(|(_, ty)| matches!(ty, Ty::List(_)))
        })
        .collect();
    result.sort();
    result
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AffineIndex {
    Direct,
    AddVar(String),
    SubVar(String),
}

type InnermostLoopBounds = (String, String, Option<String>, Vec<(String, AffineIndex)>);

fn analyze_innermost_loop_bounds(
    cond: &TypedExpr,
    body: &[TypedStmt],
    hoisted_lists: &HashMap<String, (Value, Value)>,
    vars: &HashMap<String, (Variable, Ty)>,
) -> Option<InnermostLoopBounds> {
    fn has_nested_while(stmts: &[TypedStmt]) -> bool {
        for s in stmts {
            match s {
                TypedStmt::While { .. } => return true,
                TypedStmt::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    if has_nested_while(then_body) || has_nested_while(else_body) {
                        return true;
                    }
                }
                TypedStmt::Match { arms, .. } if arms.iter().any(|a| has_nested_while(&a.body)) => {
                    return true;
                }
                _ => {}
            }
        }
        false
    }
    if has_nested_while(body) {
        return None;
    }

    let (idx_var, upper_var) = match &cond.kind {
        TypedExprKind::Binary {
            op: BinOp::Lt,
            lhs,
            rhs,
        } => match (&lhs.kind, &rhs.kind) {
            (TypedExprKind::Var(iv), TypedExprKind::Var(uv))
                if iv != uv && lhs.ty == Ty::I64 && rhs.ty == Ty::I64 =>
            {
                (iv.clone(), uv.clone())
            }
            _ => return None,
        },
        _ => return None,
    };

    let mut assigned_vars: HashSet<String> = HashSet::new();
    let mut idx_step_ok = true;
    let mut idx_step_var: Option<String> = None;
    let mut saw_idx_assign = false;

    fn collect_assigns(
        stmts: &[TypedStmt],
        idx_var: &str,
        assigned_vars: &mut HashSet<String>,
        idx_step_ok: &mut bool,
        idx_step_var: &mut Option<String>,
        saw_idx_assign: &mut bool,
    ) {
        for s in stmts {
            match s {
                TypedStmt::Let { name, .. } => {
                    if name == idx_var {
                        *idx_step_ok = false;
                    }
                    assigned_vars.insert(name.clone());
                }
                TypedStmt::Assign { target, value, .. } => {
                    assigned_vars.insert(target.clone());
                    if target == idx_var {
                        *saw_idx_assign = true;
                        let valid = match &value.kind {
                            TypedExprKind::Binary {
                                op: BinOp::Add,
                                lhs,
                                rhs,
                            } => {
                                let other = match (&lhs.kind, &rhs.kind) {
                                    (TypedExprKind::Var(v), _) if v == idx_var => Some(rhs.as_ref()),
                                    (_, TypedExprKind::Var(v)) if v == idx_var => Some(lhs.as_ref()),
                                    _ => None,
                                };
                                match other.map(|e| &e.kind) {
                                    Some(TypedExprKind::Int(k)) if *k > 0 => true,
                                    Some(TypedExprKind::Var(sv)) => {
                                        if idx_step_var.as_ref().is_some_and(|prev| prev != sv) {
                                            false
                                        } else {
                                            *idx_step_var = Some(sv.clone());
                                            true
                                        }
                                    }
                                    _ => false,
                                }
                            }
                            _ => false,
                        };
                        if !valid {
                            *idx_step_ok = false;
                        }
                    }
                }
                TypedStmt::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    collect_assigns(
                        then_body,
                        idx_var,
                        assigned_vars,
                        idx_step_ok,
                        idx_step_var,
                        saw_idx_assign,
                    );
                    collect_assigns(
                        else_body,
                        idx_var,
                        assigned_vars,
                        idx_step_ok,
                        idx_step_var,
                        saw_idx_assign,
                    );
                }
                TypedStmt::Match { arms, .. } => {
                    for a in arms {
                        collect_assigns(
                            &a.body,
                            idx_var,
                            assigned_vars,
                            idx_step_ok,
                            idx_step_var,
                            saw_idx_assign,
                        );
                    }
                }
                _ => {}
            }
        }
    }

    collect_assigns(
        body,
        &idx_var,
        &mut assigned_vars,
        &mut idx_step_ok,
        &mut idx_step_var,
        &mut saw_idx_assign,
    );

    if !idx_step_ok || !saw_idx_assign || assigned_vars.contains(&upper_var) {
        return None;
    }
    if let Some(ref sv) = idx_step_var {
        if assigned_vars.contains(sv)
            || !vars.get(sv).is_some_and(|(_, ty)| *ty == Ty::I64)
        {
            return None;
        }
    }

    let classify_affine = |index: &TypedExpr| -> Option<AffineIndex> {
        match &index.kind {
            TypedExprKind::Var(v) if v == &idx_var => Some(AffineIndex::Direct),
            TypedExprKind::Binary {
                op: BinOp::Add,
                lhs,
                rhs,
            } => {
                let base = match (&lhs.kind, &rhs.kind) {
                    (TypedExprKind::Var(v), TypedExprKind::Var(b)) if v == &idx_var => Some(b),
                    (TypedExprKind::Var(b), TypedExprKind::Var(v)) if v == &idx_var => Some(b),
                    _ => None,
                }?;
                if !assigned_vars.contains(base)
                    && vars.get(base).is_some_and(|(_, ty)| *ty == Ty::I64)
                {
                    Some(AffineIndex::AddVar(base.clone()))
                } else {
                    None
                }
            }
            TypedExprKind::Binary {
                op: BinOp::Sub,
                lhs,
                rhs,
            } => {
                if let (TypedExprKind::Var(v), TypedExprKind::Var(b)) = (&lhs.kind, &rhs.kind) {
                    if v == &idx_var
                        && !assigned_vars.contains(b)
                        && vars.get(b).is_some_and(|(_, ty)| *ty == Ty::I64)
                    {
                        return Some(AffineIndex::SubVar(b.clone()));
                    }
                }
                None
            }
            _ => None,
        }
    };

    let mut checks_per_list: HashMap<String, HashSet<AffineIndex>> = HashMap::new();
    let mut bad_lists: HashSet<String> = HashSet::new();

    fn scan_expr_accesses(
        e: &TypedExpr,
        hoisted_lists: &HashMap<String, (Value, Value)>,
        classify_affine: &dyn Fn(&TypedExpr) -> Option<AffineIndex>,
        checks_per_list: &mut HashMap<String, HashSet<AffineIndex>>,
        bad_lists: &mut HashSet<String>,
    ) {
        match &e.kind {
            TypedExprKind::Index { target, index, .. } => {
                scan_expr_accesses(target, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                scan_expr_accesses(index, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                if let TypedExprKind::Var(name) = &target.kind {
                    if hoisted_lists.contains_key(name) && !is_heap_ty(&e.ty) {
                        if let Some(aff) = classify_affine(index) {
                            checks_per_list.entry(name.clone()).or_default().insert(aff);
                        } else {
                            bad_lists.insert(name.clone());
                        }
                    }
                }
            }
            TypedExprKind::ListLit(es)
            | TypedExprKind::Call { args: es, .. }
            | TypedExprKind::StructInit { args: es, .. }
            | TypedExprKind::EnumInit { args: es, .. } => {
                for a in es {
                    scan_expr_accesses(a, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                }
            }
            TypedExprKind::DictLit(entries) => {
                for (k, v) in entries {
                    scan_expr_accesses(k, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                    scan_expr_accesses(v, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                }
            }
            TypedExprKind::MethodCall { target, args, .. } => {
                scan_expr_accesses(target, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                for a in args {
                    scan_expr_accesses(a, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                }
            }
            TypedExprKind::FieldAccess { target, .. }
            | TypedExprKind::Unary { expr: target, .. }
            | TypedExprKind::Try { expr: target } => {
                scan_expr_accesses(target, hoisted_lists, classify_affine, checks_per_list, bad_lists);
            }
            TypedExprKind::Binary { lhs, rhs, .. } => {
                scan_expr_accesses(lhs, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                scan_expr_accesses(rhs, hoisted_lists, classify_affine, checks_per_list, bad_lists);
            }
            _ => {}
        }
    }

    fn scan_stmt_accesses(
        stmts: &[TypedStmt],
        hoisted_lists: &HashMap<String, (Value, Value)>,
        classify_affine: &dyn Fn(&TypedExpr) -> Option<AffineIndex>,
        checks_per_list: &mut HashMap<String, HashSet<AffineIndex>>,
        bad_lists: &mut HashSet<String>,
    ) {
        for s in stmts {
            match s {
                TypedStmt::Let { value, .. }
                | TypedStmt::Assign { value, .. }
                | TypedStmt::ExprStmt { expr: value, .. } => {
                    scan_expr_accesses(value, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                }
                TypedStmt::Return { value: Some(v), .. } => {
                    scan_expr_accesses(v, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                }
                TypedStmt::Return { value: None, .. } => {}
                TypedStmt::FieldAssign { target, value, .. } => {
                    scan_expr_accesses(target, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                    scan_expr_accesses(value, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                }
                TypedStmt::IndexAssign {
                    target,
                    index,
                    value,
                    ..
                } => {
                    scan_expr_accesses(target, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                    scan_expr_accesses(index, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                    scan_expr_accesses(value, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                    if let TypedExprKind::Var(name) = &target.kind {
                        if hoisted_lists.contains_key(name) && !is_heap_ty(&value.ty) {
                            if let Some(aff) = classify_affine(index) {
                                checks_per_list.entry(name.clone()).or_default().insert(aff);
                            } else {
                                bad_lists.insert(name.clone());
                            }
                        }
                    }
                }
                TypedStmt::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    scan_expr_accesses(cond, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                    scan_stmt_accesses(then_body, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                    scan_stmt_accesses(else_body, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                }
                TypedStmt::While { cond, body, .. } => {
                    scan_expr_accesses(cond, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                    scan_stmt_accesses(body, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                }
                TypedStmt::Match {
                    scrutinee, arms, ..
                } => {
                    scan_expr_accesses(scrutinee, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                    for a in arms {
                        scan_stmt_accesses(&a.body, hoisted_lists, classify_affine, checks_per_list, bad_lists);
                    }
                }
                TypedStmt::Break(_, _) | TypedStmt::Continue(_, _) => {}
            }
        }
    }

    scan_stmt_accesses(
        body,
        hoisted_lists,
        &classify_affine,
        &mut checks_per_list,
        &mut bad_lists,
    );

    let mut out = Vec::new();
    let mut list_names: Vec<String> = checks_per_list.keys().cloned().collect();
    list_names.sort();
    for lname in list_names {
        if bad_lists.contains(&lname) {
            continue;
        }
        if let Some(affs) = checks_per_list.get(&lname) {
            for aff in affs {
                out.push((lname.clone(), aff.clone()));
            }
        }
    }
    if out.is_empty() {
        None
    } else {
        Some((idx_var, upper_var, idx_step_var, out))
    }
}

fn compile_fn<M: Module>(
    f: &TypedFn,
    module: &mut M,
    builder_ctx: &mut FunctionBuilderContext,
    func_ids: &HashMap<String, (FuncId, Ty)>,
    inlinable_fns: &HashMap<String, TypedFn>,
    allow_inline_list: bool,
    debug_mode: bool,
) -> Result<(), String> {
    let mut ctx = module.make_context();
    for (_, _, pty) in &f.params {
        if let Some(ct) = cl_type(pty) {
            ctx.func.signature.params.push(AbiParam::new(ct));
        }
    }
    if let Some(ct) = cl_type(&f.ret_type) {
        ctx.func.signature.returns.push(AbiParam::new(ct));
    }

    {
        let mut builder = FunctionBuilder::new(&mut ctx.func, builder_ctx);
        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        builder.seal_block(entry);

        let mut vars: HashMap<String, (Variable, Ty)> = HashMap::new();
        let mut next_var: u32 = 0;
        for (idx, (pname, _, pty)) in f.params.iter().enumerate() {
            if let Some(ct) = cl_type(pty) {
                let var = Variable::from_u32(next_var);
                next_var += 1;
                builder.declare_var(var, ct);
                let val = builder.block_params(entry)[idx];
                builder.def_var(var, val);
                vars.insert(pname.clone(), (var, pty.clone()));
            }
        }

        let mut lowerer = FnLowerer {
            builder,
            module,
            func_ids,
            vars,
            owned_scopes: vec![Vec::new()],
            temp_allocs: Vec::new(),
            loop_stack: Vec::new(),
            contracts: &f.contracts,
            next_var,
            ret_type: f.ret_type.clone(),
            allow_inline_list,
            hoisted_lists: HashMap::new(),
            unchecked_loop_lists: HashSet::new(),
            inlinable_fns,
            inline_return_bb: None,
            inline_depth: 0,
            current_fn_name: f.name.clone(),
            debug_mode,
        };
        if debug_mode {
            let fn_lit = lowerer.emit_cstr_lit(&f.name)?;
            let ln = lowerer.builder.ins().iconst(types::I64, f.span.line as i64);
            lowerer.call_runtime("__mayon_dbg_enter", &[fn_lit, ln]);
            for (pname, _, pty) in &f.params {
                if let Some((var, _)) = lowerer.vars.get(pname).cloned() {
                    let val = lowerer.builder.use_var(var);
                    lowerer.emit_dbg_set_local(pname, pty, val)?;
                }
            }
        }
        lowerer.emit_requires_checks()?;
        let terminated = lowerer.lower_stmts(&f.body)?;
        if !terminated {
            lowerer.release_top_scope();
            if debug_mode {
                lowerer.call_runtime("__mayon_dbg_exit", &[]);
            }
            if f.ret_type == Ty::Void {
                lowerer.builder.ins().return_(&[]);
            } else {
                let zero = match &f.ret_type {
                    Ty::I64
                    | Ty::Str
                    | Ty::List(_)
                    | Ty::Dict(_, _)
                    | Ty::Struct(_)
                    | Ty::Enum(_)
                    | Ty::Option(_)
                    | Ty::Result(_, _)
                    | Ty::Task(_) => lowerer.builder.ins().iconst(types::I64, 0),
                    Ty::F64 => lowerer.builder.ins().f64const(0.0),
                    Ty::Bool => lowerer.builder.ins().iconst(types::I8, 0),
                    Ty::Void => unreachable!(),
                };
                lowerer.builder.ins().return_(&[zero]);
            }
        } else {
            lowerer.owned_scopes.pop();
        }
        lowerer.builder.finalize();
    }

    let (id, _) = func_ids[&f.name];
    module
        .define_function(id, &mut ctx)
        .map_err(|e| e.to_string())?;
    module.clear_context(&mut ctx);
    Ok(())
}

struct FnLowerer<'a, 'b, M: Module> {
    builder: FunctionBuilder<'a>,
    module: &'b mut M,
    func_ids: &'b HashMap<String, (FuncId, Ty)>,
    vars: HashMap<String, (Variable, Ty)>,
    owned_scopes: Vec<Vec<(Variable, Ty)>>,
    temp_allocs: Vec<(Value, Ty)>,
    loop_stack: Vec<(Option<String>, Block, Block, usize)>,
    contracts: &'b [TypedContract],
    next_var: u32,
    ret_type: Ty,
    allow_inline_list: bool,
    hoisted_lists: HashMap<String, (Value, Value)>, // list_var -> (data_ptr, len)
    unchecked_loop_lists: HashSet<String>,
    inlinable_fns: &'b HashMap<String, TypedFn>,
    inline_return_bb: Option<Block>,
    inline_depth: usize,
    current_fn_name: String,
    debug_mode: bool,
}

impl<'a, 'b, M: Module> FnLowerer<'a, 'b, M> {
    fn emit_cstr_lit(&mut self, s: &str) -> Result<Value, String> {
        let mut bytes = s.as_bytes().to_vec();
        bytes.push(0);
        let mut data_desc = DataDescription::new();
        data_desc.define(bytes.into_boxed_slice());
        let data_id = self
            .module
            .declare_anonymous_data(false, false)
            .map_err(|e| e.to_string())?;
        self.module
            .define_data(data_id, &data_desc)
            .map_err(|e| e.to_string())?;
        let gv = self.module.declare_data_in_func(data_id, self.builder.func);
        let ptr_ty = self.module.target_config().pointer_type();
        Ok(self.builder.ins().global_value(ptr_ty, gv))
    }

    fn emit_dbg_set_local(&mut self, name: &str, ty: &Ty, val: Value) -> Result<(), String> {
        let tag = match ty {
            Ty::I64 => 0i64,
            Ty::F64 => 1i64,
            Ty::Bool => 2i64,
            Ty::Str => 3i64,
            _ => 4i64,
        };
        let name_ptr = self.emit_cstr_lit(name)?;
        let tag_val = self.builder.ins().iconst(types::I64, tag);
        let packed = self.pack_to_i64(val, ty);
        self.call_runtime("__mayon_dbg_set_local", &[name_ptr, tag_val, packed]);
        Ok(())
    }
    fn call_runtime(&mut self, name: &str, args: &[Value]) -> Option<Value> {
        let (fid, ret_ty) = self.func_ids.get(name).expect("runtime fn declared").clone();
        let callee = self.module.declare_func_in_func(fid, self.builder.func);
        let call = self.builder.ins().call(callee, args);
        if ret_ty == Ty::Void {
            None
        } else {
            Some(self.builder.inst_results(call)[0])
        }
    }

    fn pack_to_i64(&mut self, val: Value, ty: &Ty) -> Value {
        match ty {
            Ty::F64 => self.builder.ins().bitcast(types::I64, MemFlags::new(), val),
            Ty::Bool => self.builder.ins().uextend(types::I64, val),
            _ => val,
        }
    }

    fn unpack_from_i64(&mut self, raw: Value, ty: &Ty) -> Value {
        match ty {
            Ty::F64 => self.builder.ins().bitcast(types::F64, MemFlags::new(), raw),
            Ty::Bool => self.builder.ins().ireduce(types::I8, raw),
            _ => raw,
        }
    }

    fn drop_fn_name_for(ty: &Ty) -> Option<&'static str> {
        match ty {
            Ty::Str => Some("__mayon_str_free"),
            Ty::List(_) => Some("__mayon_list_free"),
            Ty::Struct(_) | Ty::Enum(_) | Ty::Option(_) | Ty::Result(_, _) => {
                Some("__mayon_struct_free")
            }
            Ty::Dict(_, _) => Some("__mayon_dict_free"),
            _ => None,
        }
    }

    fn drop_fn_addr_for(&mut self, ty: &Ty) -> Option<Value> {
        let name = Self::drop_fn_name_for(ty)?;
        let (fid, _) = self.func_ids.get(name)?;
        let fref = self.module.declare_func_in_func(*fid, self.builder.func);
        Some(self.builder.ins().func_addr(types::I64, fref))
    }

    fn retain_val(&mut self, val: Value, ty: &Ty) {
        match ty {
            Ty::Str => {
                self.call_runtime("__mayon_str_retain", &[val]);
            }
            Ty::List(_) => {
                self.call_runtime("__mayon_list_retain", &[val]);
            }
            Ty::Dict(_, _) => {
                self.call_runtime("__mayon_dict_retain", &[val]);
            }
            Ty::Struct(_) | Ty::Enum(_) | Ty::Option(_) | Ty::Result(_, _) => {
                self.call_runtime("__mayon_struct_retain", &[val]);
            }
            _ => {}
        }
    }

    fn release_val(&mut self, val: Value, ty: &Ty) {
        match ty {
            Ty::Str => {
                self.call_runtime("__mayon_str_free", &[val]);
            }
            Ty::List(_) => {
                self.call_runtime("__mayon_list_free", &[val]);
            }
            Ty::Dict(_, _) => {
                self.call_runtime("__mayon_dict_free", &[val]);
            }
            Ty::Struct(_) | Ty::Enum(_) | Ty::Option(_) | Ty::Result(_, _) => {
                self.call_runtime("__mayon_struct_free", &[val]);
            }
            _ => {}
        }
    }

    fn load_struct_slot(&mut self, handle: Value, slot: usize) -> Value {
        if self.allow_inline_list {
            let flags = MemFlags::trusted();
            let data_ptr = self.builder.ins().load(types::I64, flags, handle, 0);
            self.builder
                .ins()
                .load(types::I64, flags, data_ptr, (slot * 8) as i32)
        } else {
            let idx = self.builder.ins().iconst(types::I64, slot as i64);
            self.call_runtime("__mayon_struct_get", &[handle, idx]).unwrap()
        }
    }

    fn lower_while_body(
        &mut self,
        label: Option<&str>,
        cond: &TypedExpr,
        body: &[TypedStmt],
    ) -> Result<(), String> {
        let header_bb = self.builder.create_block();
        let body_bb = self.builder.create_block();
        let exit_bb = self.builder.create_block();

        self.builder.ins().jump(header_bb, &[]);

        self.builder.switch_to_block(header_bb);
        let cval = self
            .lower_expr(cond)?
            .ok_or_else(|| "missing while condition".to_string())?;
        self.release_temps();
        self.builder.ins().brif(cval, body_bb, &[], exit_bb, &[]);

        self.builder.switch_to_block(body_bb);
        self.builder.seal_block(body_bb);
        self.loop_stack.push((
            label.map(|s| s.to_string()),
            header_bb,
            exit_bb,
            self.owned_scopes.len(),
        ));
        let saved_vars = self.vars.clone();
        self.owned_scopes.push(Vec::new());
        let body_term = self.lower_stmts(body)?;
        self.vars = saved_vars;
        if !body_term {
            self.release_top_scope();
            self.builder.ins().jump(header_bb, &[]);
        } else {
            self.owned_scopes.pop();
        }
        self.loop_stack.pop();

        self.builder.seal_block(header_bb);
        self.builder.switch_to_block(exit_bb);
        self.builder.seal_block(exit_bb);
        Ok(())
    }

    fn release_top_scope(&mut self) {
        if let Some(scope) = self.owned_scopes.pop() {
            for (var, ty) in scope.into_iter().rev() {
                let handle = self.builder.use_var(var);
                self.release_val(handle, &ty);
            }
        }
    }

    fn release_all_scopes(&mut self) {
        let scopes = self.owned_scopes.clone();
        for scope in scopes.into_iter().rev() {
            for (var, ty) in scope.into_iter().rev() {
                let handle = self.builder.use_var(var);
                self.release_val(handle, &ty);
            }
        }
    }

    fn release_scopes_down_to(&mut self, depth: usize) {
        if self.owned_scopes.len() <= depth {
            return;
        }
        let scopes: Vec<Vec<(Variable, Ty)>> = self.owned_scopes[depth..].to_vec();
        for scope in scopes.into_iter().rev() {
            for (var, ty) in scope.into_iter().rev() {
                let handle = self.builder.use_var(var);
                self.release_val(handle, &ty);
            }
        }
    }

    fn take_temp(&mut self, val: Value) -> bool {
        if let Some(pos) = self.temp_allocs.iter().rposition(|(v, _)| *v == val) {
            self.temp_allocs.remove(pos);
            true
        } else {
            false
        }
    }

    fn release_temps(&mut self) {
        let temps: Vec<(Value, Ty)> = std::mem::take(&mut self.temp_allocs);
        for (val, ty) in temps.into_iter().rev() {
            self.release_val(val, &ty);
        }
    }

    fn emit_contract_guard(&mut self, cond_val: Value, kind: i64, line: i64, col: i64) {
        let ok_bb = self.builder.create_block();
        let fail_bb = self.builder.create_block();
        self.builder.ins().brif(cond_val, ok_bb, &[], fail_bb, &[]);

        self.builder.switch_to_block(fail_bb);
        self.builder.seal_block(fail_bb);
        let k = self.builder.ins().iconst(types::I64, kind);
        let line_val = self.builder.ins().iconst(types::I64, line);
        let col_val = self.builder.ins().iconst(types::I64, col);
        self.call_runtime("__mayon_panic_contract_at", &[k, line_val, col_val]);
        self.builder.ins().trap(TrapCode::INTEGER_DIVISION_BY_ZERO);

        self.builder.switch_to_block(ok_bb);
        self.builder.seal_block(ok_bb);
    }

    fn emit_requires_checks(&mut self) -> Result<(), String> {
        let reqs: Vec<(TypedExpr, i64, i64)> = self
            .contracts
            .iter()
            .filter_map(|c| match c {
                TypedContract::Requires(e, s) => Some((e.clone(), s.line as i64, s.col as i64)),
                _ => None,
            })
            .collect();
        for (req, line, col) in reqs {
            let cval = self
                .lower_expr(&req)?
                .ok_or_else(|| "requires contract produced no value".to_string())?;
            self.release_temps();
            self.emit_contract_guard(cval, 0, line, col);
        }
        Ok(())
    }

    fn emit_ensures_checks(&mut self, ret_val: Value, ret_ty: &Ty) -> Result<(), String> {
        let ensures: Vec<(TypedExpr, i64, i64)> = self
            .contracts
            .iter()
            .filter_map(|c| match c {
                TypedContract::Ensures(e, s) => Some((e.clone(), s.line as i64, s.col as i64)),
                _ => None,
            })
            .collect();
        if ensures.is_empty() {
            return Ok(());
        }
        if let Some(ct) = cl_type(ret_ty) {
            let res_var = Variable::from_u32(self.next_var);
            self.next_var += 1;
            self.builder.declare_var(res_var, ct);
            self.builder.def_var(res_var, ret_val);
            let prev = self.vars.insert("result".to_string(), (res_var, ret_ty.clone()));
            for (ens, line, col) in ensures {
                let cval = self
                    .lower_expr(&ens)?
                    .ok_or_else(|| "ensures contract produced no value".to_string())?;
                self.release_temps();
                self.emit_contract_guard(cval, 1, line, col);
            }
            if let Some(old) = prev {
                self.vars.insert("result".to_string(), old);
            } else {
                self.vars.remove("result");
            }
        }
        Ok(())
    }

    fn lower_stmts(&mut self, stmts: &[TypedStmt]) -> Result<bool, String> {
        for s in stmts {
            if self.lower_stmt(s)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn lower_stmt(&mut self, stmt: &TypedStmt) -> Result<bool, String> {
        if self.debug_mode {
            let span = match stmt {
                TypedStmt::Let { span, .. }
                | TypedStmt::Assign { span, .. }
                | TypedStmt::FieldAssign { span, .. }
                | TypedStmt::IndexAssign { span, .. }
                | TypedStmt::Break(_, span)
                | TypedStmt::Continue(_, span)
                | TypedStmt::Return { span, .. }
                | TypedStmt::If { span, .. }
                | TypedStmt::While { span, .. }
                | TypedStmt::Match { span, .. }
                | TypedStmt::ExprStmt { span, .. } => *span,
            };
            let ln = self.builder.ins().iconst(types::I64, span.line as i64);
            let cl = self.builder.ins().iconst(types::I64, span.col as i64);
            self.call_runtime("__mayon_dbg_step", &[ln, cl]);
        }
        match stmt {
            TypedStmt::Let {
                name, ty, value, ..
            } => {
                let val = self.lower_expr(value)?;
                if let Some(ct) = cl_type(ty) {
                    if let Some(v) = val {
                        if is_heap_ty(ty) && !self.take_temp(v) {
                            self.retain_val(v, ty);
                        }
                    }
                    self.release_temps();
                    let var = if let Some((existing, existing_ty)) = self.vars.get(name).cloned() {
                        if is_heap_ty(&existing_ty) {
                            let old_handle = self.builder.use_var(existing);
                            self.release_val(old_handle, &existing_ty);
                        }
                        existing
                    } else {
                        let v = Variable::from_u32(self.next_var);
                        self.next_var += 1;
                        self.builder.declare_var(v, ct);
                        self.vars.insert(name.clone(), (v, ty.clone()));
                        if is_heap_ty(ty) {
                            if let Some(scope) = self.owned_scopes.last_mut() {
                                scope.push((v, ty.clone()));
                            }
                        }
                        v
                    };
                    if let Some(v) = val {
                        self.builder.def_var(var, v);
                        if self.debug_mode {
                            self.emit_dbg_set_local(name, ty, v)?;
                        }
                    }
                } else {
                    self.release_temps();
                }
                Ok(false)
            }
            TypedStmt::Assign { target, value, .. } => {
                let val = self.lower_expr(value)?;
                if let (Some((var, var_ty)), Some(v)) = (self.vars.get(target).cloned(), val) {
                    if is_heap_ty(&var_ty) && !self.take_temp(v) {
                        self.retain_val(v, &var_ty);
                    }
                    self.release_temps();
                    if is_heap_ty(&var_ty) {
                        let old_handle = self.builder.use_var(var);
                        self.release_val(old_handle, &var_ty);
                    }
                    self.builder.def_var(var, v);
                    if self.debug_mode {
                        self.emit_dbg_set_local(target, &var_ty, v)?;
                    }
                } else {
                    self.release_temps();
                }
                Ok(false)
            }
            TypedStmt::Return { value, .. } => {
                if let Some(exit_bb) = self.inline_return_bb {
                    let expr = value
                        .as_ref()
                        .ok_or_else(|| "void return in inlined fn".to_string())?;
                    let v = self
                        .lower_expr(expr)?
                        .ok_or_else(|| "void expression in inlined return".to_string())?;
                    self.builder.ins().jump(exit_bb, &[v]);
                    return Ok(true);
                }
                if let Some(expr) = value {
                    let v = self
                        .lower_expr(expr)?
                        .ok_or_else(|| "void expression in return".to_string())?;
                    if is_heap_ty(&expr.ty) && !self.take_temp(v) {
                        self.retain_val(v, &expr.ty);
                    }
                    self.release_temps();
                    self.emit_ensures_checks(v, &expr.ty)?;
                    self.release_all_scopes();
                    if self.debug_mode {
                        self.call_runtime("__mayon_dbg_exit", &[]);
                    }
                    self.builder.ins().return_(&[v]);
                } else if self.ret_type == Ty::Void {
                    self.release_temps();
                    self.release_all_scopes();
                    if self.debug_mode {
                        self.call_runtime("__mayon_dbg_exit", &[]);
                    }
                    self.builder.ins().return_(&[]);
                } else {
                    return Err("missing return value".to_string());
                }
                Ok(true)
            }
            TypedStmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                let cval = self
                    .lower_expr(cond)?
                    .ok_or_else(|| "missing condition value".to_string())?;
                self.release_temps();

                let then_bb = self.builder.create_block();
                let else_bb = self.builder.create_block();
                let merge_bb = self.builder.create_block();

                self.builder.ins().brif(cval, then_bb, &[], else_bb, &[]);

                self.builder.switch_to_block(then_bb);
                self.builder.seal_block(then_bb);
                let saved_then_vars = self.vars.clone();
                self.owned_scopes.push(Vec::new());
                let then_term = self.lower_stmts(then_body)?;
                self.vars = saved_then_vars;
                if !then_term {
                    self.release_top_scope();
                    self.builder.ins().jump(merge_bb, &[]);
                } else {
                    self.owned_scopes.pop();
                }

                self.builder.switch_to_block(else_bb);
                self.builder.seal_block(else_bb);
                let saved_else_vars = self.vars.clone();
                self.owned_scopes.push(Vec::new());
                let else_term = self.lower_stmts(else_body)?;
                self.vars = saved_else_vars;
                if !else_term {
                    self.release_top_scope();
                    self.builder.ins().jump(merge_bb, &[]);
                } else {
                    self.owned_scopes.pop();
                }

                self.builder.switch_to_block(merge_bb);
                self.builder.seal_block(merge_bb);
                Ok(then_term && else_term)
            }
            TypedStmt::While { label, cond, body, .. } => {
                let mut prev_hoisted: Vec<(String, Option<(Value, Value)>)> = Vec::new();
                if self.allow_inline_list {
                    let hoist_names = collect_hoistable_lists(cond, body, &self.vars);
                    let flags = MemFlags::trusted();
                    for name in hoist_names {
                        if !self.hoisted_lists.contains_key(&name) {
                            let (var, _) = self.vars[&name];
                            let handle = self.builder.use_var(var);
                            let data_ptr = self.builder.ins().load(types::I64, flags, handle, 0);
                            let len = self.builder.ins().load(types::I64, flags, handle, 8);
                            let old = self.hoisted_lists.insert(name.clone(), (data_ptr, len));
                            prev_hoisted.push((name, old));
                        }
                    }
                }

                let version_info = if self.allow_inline_list && self.unchecked_loop_lists.is_empty()
                {
                    analyze_innermost_loop_bounds(cond, body, &self.hoisted_lists, &self.vars)
                } else {
                    None
                };

                if let Some((idx_var, upper_var, step_var_opt, checks)) = version_info {
                    let idx_init = self.builder.use_var(self.vars[&idx_var].0);
                    let upper_val = self.builder.use_var(self.vars[&upper_var].0);
                    let last_idx = self.builder.ins().iadd_imm(upper_val, -1);

                    let mut guard_ok =
                        self.builder
                            .ins()
                            .icmp(IntCC::SignedLessThan, idx_init, upper_val);
                    if let Some(sv) = step_var_opt {
                        let s_val = self.builder.use_var(self.vars[&sv].0);
                        let zero = self.builder.ins().iconst(types::I64, 0);
                        let step_pos =
                            self.builder
                                .ins()
                                .icmp(IntCC::SignedGreaterThan, s_val, zero);
                        guard_ok = self.builder.ins().band(guard_ok, step_pos);
                    }

                    let mut fast_lists: Vec<String> = Vec::new();
                    for (list_name, affine) in &checks {
                        let (_, len) = self.hoisted_lists[list_name];
                        let (min_i, max_i) = match affine {
                            AffineIndex::Direct => (idx_init, last_idx),
                            AffineIndex::AddVar(base) => {
                                let b = self.builder.use_var(self.vars[base].0);
                                (
                                    self.builder.ins().iadd(b, idx_init),
                                    self.builder.ins().iadd(b, last_idx),
                                )
                            }
                            AffineIndex::SubVar(base) => {
                                let b = self.builder.use_var(self.vars[base].0);
                                (
                                    self.builder.ins().isub(idx_init, b),
                                    self.builder.ins().isub(last_idx, b),
                                )
                            }
                        };
                        let order_ok = self.builder.ins().icmp(
                            IntCC::SignedLessThanOrEqual,
                            min_i,
                            max_i,
                        );
                        let min_ok = self
                            .builder
                            .ins()
                            .icmp(IntCC::UnsignedLessThan, min_i, len);
                        let max_ok = self
                            .builder
                            .ins()
                            .icmp(IntCC::UnsignedLessThan, max_i, len);
                        let pair_ok = self.builder.ins().band(order_ok, min_ok);
                        let all_ok = self.builder.ins().band(pair_ok, max_ok);
                        guard_ok = self.builder.ins().band(guard_ok, all_ok);
                        fast_lists.push(list_name.clone());
                    }

                    let fast_entry_bb = self.builder.create_block();
                    let slow_entry_bb = self.builder.create_block();
                    let after_bb = self.builder.create_block();
                    self.builder
                        .ins()
                        .brif(guard_ok, fast_entry_bb, &[], slow_entry_bb, &[]);

                    self.builder.switch_to_block(fast_entry_bb);
                    self.builder.seal_block(fast_entry_bb);
                    for lname in fast_lists {
                        self.unchecked_loop_lists.insert(lname);
                    }
                    self.lower_while_body(label.as_deref(), cond, body)?;
                    self.unchecked_loop_lists.clear();
                    self.builder.ins().jump(after_bb, &[]);

                    self.builder.switch_to_block(slow_entry_bb);
                    self.builder.seal_block(slow_entry_bb);
                    self.lower_while_body(label.as_deref(), cond, body)?;
                    self.builder.ins().jump(after_bb, &[]);

                    self.builder.switch_to_block(after_bb);
                    self.builder.seal_block(after_bb);
                } else {
                    self.lower_while_body(label.as_deref(), cond, body)?;
                }

                for (name, old) in prev_hoisted {
                    if let Some(v) = old {
                        self.hoisted_lists.insert(name, v);
                    } else {
                        self.hoisted_lists.remove(&name);
                    }
                }
                Ok(false)
            }
            TypedStmt::Break(label, _) => {
                let (_, _, exit_bb, scope_depth) = if let Some(lbl) = label {
                    self.loop_stack
                        .iter()
                        .rfind(|(l, _, _, _)| l.as_deref() == Some(lbl.as_str()))
                        .ok_or_else(|| format!("unknown loop label '{}' in codegen", lbl))?
                        .clone()
                } else {
                    self.loop_stack
                        .last()
                        .ok_or_else(|| "`break` outside of loop in codegen".to_string())?
                        .clone()
                };
                self.release_temps();
                self.release_scopes_down_to(scope_depth);
                self.builder.ins().jump(exit_bb, &[]);
                Ok(true)
            }
            TypedStmt::Continue(label, _) => {
                let (_, header_bb, _, scope_depth) = if let Some(lbl) = label {
                    self.loop_stack
                        .iter()
                        .rfind(|(l, _, _, _)| l.as_deref() == Some(lbl.as_str()))
                        .ok_or_else(|| format!("unknown loop label '{}' in codegen", lbl))?
                        .clone()
                } else {
                    self.loop_stack
                        .last()
                        .ok_or_else(|| "`continue` outside of loop in codegen".to_string())?
                        .clone()
                };
                self.release_temps();
                self.release_scopes_down_to(scope_depth);
                self.builder.ins().jump(header_bb, &[]);
                Ok(true)
            }
            TypedStmt::FieldAssign {
                target,
                field_idx,
                value,
                ..
            } => {
                let handle = self.lower_expr(target)?.unwrap();
                let raw = self.lower_expr(value)?.unwrap();
                let val_i64 = self.pack_to_i64(raw, &value.ty);
                if is_heap_ty(&value.ty) && !self.take_temp(raw) {
                    self.retain_val(val_i64, &value.ty);
                }
                self.release_temps();
                if self.allow_inline_list && !is_heap_ty(&value.ty) {
                    let flags = MemFlags::trusted();
                    let data_ptr = self.builder.ins().load(types::I64, flags, handle, 0);
                    self.builder
                        .ins()
                        .store(flags, val_i64, data_ptr, (*field_idx * 8) as i32);
                } else {
                    let idx = self.builder.ins().iconst(types::I64, *field_idx as i64);
                    self.call_runtime("__mayon_struct_set", &[handle, idx, val_i64]);
                }
                Ok(false)
            }
            TypedStmt::IndexAssign {
                target,
                index,
                value,
                bounds_checked,
                ..
            } => {
                let handle = self.lower_expr(target)?.unwrap();
                let idx = self.lower_expr(index)?.unwrap();
                let raw = self.lower_expr(value)?.unwrap();
                if self.allow_inline_list && !is_heap_ty(&value.ty) {
                    self.release_temps();
                    let flags = MemFlags::trusted();
                    let hoisted = match &target.kind {
                        TypedExprKind::Var(name) => self.hoisted_lists.get(name).copied(),
                        _ => None,
                    };
                    let is_unchecked = !*bounds_checked
                        || matches!(&target.kind, TypedExprKind::Var(name) if self.unchecked_loop_lists.contains(name));
                    let data_ptr = if is_unchecked {
                        match hoisted {
                            Some((p, _)) => p,
                            None => self.builder.ins().load(types::I64, flags, handle, 0),
                        }
                    } else {
                        let (dp, len) = match hoisted {
                            Some(pair) => pair,
                            None => (
                                self.builder.ins().load(types::I64, flags, handle, 0),
                                self.builder.ins().load(types::I64, flags, handle, 8),
                            ),
                        };
                        let in_bounds =
                            self.builder
                                .ins()
                                .icmp(IntCC::UnsignedLessThan, idx, len);
                        self.builder
                            .ins()
                            .trapz(in_bounds, TrapCode::unwrap_user(2));
                        dp
                    };
                    let off = self.builder.ins().ishl_imm(idx, 3);
                    let elem_addr = self.builder.ins().iadd(data_ptr, off);
                    if value.ty == Ty::F64 {
                        self.builder.ins().store(flags, raw, elem_addr, 0);
                    } else {
                        let val_i64 = self.pack_to_i64(raw, &value.ty);
                        self.builder.ins().store(flags, val_i64, elem_addr, 0);
                    }
                } else {
                    let val_i64 = self.pack_to_i64(raw, &value.ty);
                    if is_heap_ty(&value.ty) && !self.take_temp(raw) {
                        self.retain_val(val_i64, &value.ty);
                    }
                    self.release_temps();
                    self.call_runtime("__mayon_list_set", &[handle, idx, val_i64]);
                }
                Ok(false)
            }
            TypedStmt::Match {
                scrutinee, arms, ..
            } => {
                fn stmts_assign_var(stmts: &[TypedStmt], name: &str) -> bool {
                    for s in stmts {
                        match s {
                            TypedStmt::Assign { target, .. } if target == name => return true,
                            TypedStmt::If {
                                then_body,
                                else_body,
                                ..
                            } => {
                                if stmts_assign_var(then_body, name)
                                    || stmts_assign_var(else_body, name)
                                {
                                    return true;
                                }
                            }
                            TypedStmt::While { body, .. } => {
                                if stmts_assign_var(body, name) {
                                    return true;
                                }
                            }
                            TypedStmt::Match { arms, .. }
                                if arms.iter().any(|a| stmts_assign_var(&a.body, name)) =>
                            {
                                return true;
                            }
                            _ => {}
                        }
                    }
                    false
                }

                let borrowed_var_scrut = match &scrutinee.kind {
                    TypedExprKind::Var(vname) if is_heap_ty(&scrutinee.ty) => {
                        !arms.iter().any(|a| stmts_assign_var(&a.body, vname))
                    }
                    _ => false,
                };

                let scrut_val = self
                    .lower_expr(scrutinee)?
                    .ok_or_else(|| "missing match scrutinee".to_string())?;
                if is_heap_ty(&scrutinee.ty) && !borrowed_var_scrut && !self.take_temp(scrut_val) {
                    self.retain_val(scrut_val, &scrutinee.ty);
                }
                self.release_temps();

                let tag_val = if matches!(
                    scrutinee.ty,
                    Ty::Enum(_) | Ty::Option(_) | Ty::Result(_, _)
                ) {
                    Some(self.load_struct_slot(scrut_val, 0))
                } else {
                    None
                };

                let merge_bb = self.builder.create_block();
                let mut all_terminated = true;

                for (arm_idx, arm) in arms.iter().enumerate() {
                    let is_last = arm_idx + 1 == arms.len();
                    let arm_bb = self.builder.create_block();
                    let next_bb = if !is_last && !matches!(arm.pattern, TypedPattern::Wildcard) {
                        Some(self.builder.create_block())
                    } else {
                        None
                    };

                    if let Some(next_bb) = next_bb {
                        let cond = match &arm.pattern {
                            TypedPattern::Wildcard => unreachable!(),
                            TypedPattern::Int(v) => self.builder.ins().icmp_imm(IntCC::Equal, scrut_val, *v),
                            TypedPattern::Bool(b) => {
                                let target = if *b { 1i64 } else { 0i64 };
                                self.builder.ins().icmp_imm(IntCC::Equal, scrut_val, target)
                            }
                            TypedPattern::Str(s) => {
                                let mut bytes = s.as_bytes().to_vec();
                                bytes.push(0);
                                let mut data_desc = DataDescription::new();
                                data_desc.define(bytes.into_boxed_slice());
                                let data_id = self
                                    .module
                                    .declare_anonymous_data(false, false)
                                    .map_err(|e| e.to_string())?;
                                self.module
                                    .define_data(data_id, &data_desc)
                                    .map_err(|e| e.to_string())?;
                                let gv = self.module.declare_data_in_func(data_id, self.builder.func);
                                let ptr_ty = self.module.target_config().pointer_type();
                                let lit_ptr = self.builder.ins().global_value(ptr_ty, gv);
                                self.call_runtime("__mayon_str_eq", &[scrut_val, lit_ptr]).unwrap()
                            }
                            TypedPattern::Variant { tag, .. } => {
                                let tv = tag_val.expect("variant match requires enum/Option/Result");
                                self.builder.ins().icmp_imm(IntCC::Equal, tv, *tag as i64)
                            }
                        };
                        self.builder.ins().brif(cond, arm_bb, &[], next_bb, &[]);
                    } else {
                        self.builder.ins().jump(arm_bb, &[]);
                    }

                    self.builder.switch_to_block(arm_bb);
                    self.builder.seal_block(arm_bb);
                    self.owned_scopes.push(Vec::new());

                    let mut saved_vars: Vec<(String, Option<(Variable, Ty)>)> = Vec::new();
                    if let TypedPattern::Variant { bindings, .. } = &arm.pattern {
                        for (i, (bname, bty)) in bindings.iter().enumerate() {
                            if bname == "_" {
                                continue;
                            }
                            let raw_i64 = self.load_struct_slot(scrut_val, i + 1);
                            let val = self.unpack_from_i64(raw_i64, bty);
                            if is_heap_ty(bty) {
                                self.retain_val(val, bty);
                            }
                            if let Some(ct) = cl_type(bty) {
                                let var = Variable::from_u32(self.next_var);
                                self.next_var += 1;
                                self.builder.declare_var(var, ct);
                                self.builder.def_var(var, val);
                                let prev = self.vars.insert(bname.clone(), (var, bty.clone()));
                                saved_vars.push((bname.clone(), prev));
                                if is_heap_ty(bty) {
                                    self.owned_scopes.last_mut().unwrap().push((var, bty.clone()));
                                }
                            }
                        }
                    }

                    let saved_arm_vars = self.vars.clone();
                    let arm_term = self.lower_stmts(&arm.body)?;
                    self.vars = saved_arm_vars;
                    for (bname, prev) in saved_vars.into_iter().rev() {
                        if let Some(p) = prev {
                            self.vars.insert(bname, p);
                        } else {
                            self.vars.remove(&bname);
                        }
                    }

                    if !arm_term {
                        all_terminated = false;
                        self.release_top_scope();
                        self.builder.ins().jump(merge_bb, &[]);
                    } else {
                        self.owned_scopes.pop();
                    }

                    if let Some(next_bb) = next_bb {
                        self.builder.switch_to_block(next_bb);
                        self.builder.seal_block(next_bb);
                    } else {
                        break;
                    }
                }

                self.builder.switch_to_block(merge_bb);
                self.builder.seal_block(merge_bb);
                if all_terminated {
                    self.builder.ins().trap(TrapCode::unwrap_user(1));
                } else if is_heap_ty(&scrutinee.ty) && !borrowed_var_scrut {
                    self.release_val(scrut_val, &scrutinee.ty);
                }
                Ok(all_terminated)
            }
            TypedStmt::ExprStmt { expr, .. } => {
                let _ = self.lower_expr(expr)?;
                self.release_temps();
                Ok(false)
            }
        }
    }

    fn lower_expr(&mut self, expr: &TypedExpr) -> Result<Option<Value>, String> {
        match &expr.kind {
            TypedExprKind::Int(v) => Ok(Some(self.builder.ins().iconst(types::I64, *v))),
            TypedExprKind::Float(v) => Ok(Some(self.builder.ins().f64const(*v))),
            TypedExprKind::Bool(v) => {
                Ok(Some(self.builder.ins().iconst(types::I8, if *v { 1 } else { 0 })))
            }
            TypedExprKind::Str(s) => {
                let mut bytes = s.as_bytes().to_vec();
                bytes.push(0);
                let mut data_desc = DataDescription::new();
                data_desc.define(bytes.into_boxed_slice());
                let data_id = self
                    .module
                    .declare_anonymous_data(false, false)
                    .map_err(|e| e.to_string())?;
                self.module
                    .define_data(data_id, &data_desc)
                    .map_err(|e| e.to_string())?;
                let gv = self.module.declare_data_in_func(data_id, self.builder.func);
                let ptr_ty = self.module.target_config().pointer_type();
                Ok(Some(self.builder.ins().global_value(ptr_ty, gv)))
            }
            TypedExprKind::Var(name) => {
                let &(var, _) = self
                    .vars
                    .get(name)
                    .ok_or_else(|| format!("unknown var '{}' in codegen", name))?;
                Ok(Some(self.builder.use_var(var)))
            }
            TypedExprKind::ListLit(elems) => {
                let list_ptr = self.call_runtime("__mayon_list_new", &[]).unwrap();
                if let Ty::List(elem_ty) = &expr.ty {
                    if let Some(drop_addr) = self.drop_fn_addr_for(elem_ty) {
                        self.call_runtime("__mayon_list_set_elem_drop", &[list_ptr, drop_addr]);
                    }
                }
                for e in elems {
                    let raw = self.lower_expr(e)?.unwrap();
                    self.retain_val(raw, &e.ty);
                    let packed = self.pack_to_i64(raw, &e.ty);
                    self.call_runtime("__mayon_list_push", &[list_ptr, packed]);
                }
                self.temp_allocs.push((list_ptr, expr.ty.clone()));
                Ok(Some(list_ptr))
            }
            TypedExprKind::DictLit(entries) => {
                let dict_ptr = self.call_runtime("dict_new", &[]).unwrap();
                if let Ty::Dict(_, val_ty) = &expr.ty {
                    if let Some(drop_addr) = self.drop_fn_addr_for(val_ty) {
                        self.call_runtime("__mayon_dict_set_val_drop", &[dict_ptr, drop_addr]);
                    }
                }
                for (k_expr, v_expr) in entries {
                    let k = self.lower_expr(k_expr)?.unwrap();
                    let raw_v = self.lower_expr(v_expr)?.unwrap();
                    let packed_v = self.pack_to_i64(raw_v, &v_expr.ty);
                    if is_heap_ty(&v_expr.ty) && !self.take_temp(raw_v) {
                        self.retain_val(packed_v, &v_expr.ty);
                    }
                    self.call_runtime("__mayon_dict_set", &[dict_ptr, k, packed_v]);
                }
                self.temp_allocs.push((dict_ptr, expr.ty.clone()));
                Ok(Some(dict_ptr))
            }
            TypedExprKind::Index {
                target,
                index,
                bounds_checked,
            } => {
                let t = self.lower_expr(target)?.unwrap();
                let idx = self.lower_expr(index)?.unwrap();
                if self.allow_inline_list {
                    let flags = MemFlags::trusted();
                    let hoisted = match &target.kind {
                        TypedExprKind::Var(name) => self.hoisted_lists.get(name).copied(),
                        _ => None,
                    };
                    let is_unchecked = !*bounds_checked
                        || matches!(&target.kind, TypedExprKind::Var(name) if self.unchecked_loop_lists.contains(name));
                    let data_ptr = if !is_unchecked {
                        let (dp, len) = match hoisted {
                            Some(pair) => pair,
                            None => (
                                self.builder.ins().load(types::I64, flags, t, 0),
                                self.builder.ins().load(types::I64, flags, t, 8),
                            ),
                        };
                        let in_bounds =
                            self.builder
                                .ins()
                                .icmp(IntCC::UnsignedLessThan, idx, len);
                        self.builder
                            .ins()
                            .trapz(in_bounds, TrapCode::unwrap_user(2));
                        dp
                    } else {
                        match hoisted {
                            Some((p, _)) => p,
                            None => self.builder.ins().load(types::I64, flags, t, 0),
                        }
                    };
                    let off = self.builder.ins().ishl_imm(idx, 3);
                    let elem_addr = self.builder.ins().iadd(data_ptr, off);
                    if expr.ty == Ty::F64 {
                        Ok(Some(self.builder.ins().load(types::F64, flags, elem_addr, 0)))
                    } else {
                        let raw = self.builder.ins().load(types::I64, flags, elem_addr, 0);
                        Ok(Some(self.unpack_from_i64(raw, &expr.ty)))
                    }
                } else {
                    let fn_name = if *bounds_checked {
                        "__mayon_list_get"
                    } else {
                        "__mayon_list_get_unchecked"
                    };
                    let raw = self.call_runtime(fn_name, &[t, idx]).unwrap();
                    Ok(Some(self.unpack_from_i64(raw, &expr.ty)))
                }
            }
            TypedExprKind::MethodCall {
                target,
                method,
                args,
            } => {
                let t = self.lower_expr(target)?.unwrap();
                match (&target.ty, method.as_str()) {
                    (Ty::List(_), "len") => {
                        if self.allow_inline_list {
                            if let TypedExprKind::Var(name) = &target.kind {
                                if let Some(&(_, len)) = self.hoisted_lists.get(name) {
                                    return Ok(Some(len));
                                }
                            }
                            let len = self
                                .builder
                                .ins()
                                .load(types::I64, MemFlags::trusted(), t, 8);
                            Ok(Some(len))
                        } else {
                            Ok(self.call_runtime("__mayon_list_len", &[t]))
                        }
                    }
                    (Ty::List(_), "push") => {
                        let raw = self.lower_expr(&args[0])?.unwrap();
                        self.retain_val(raw, &args[0].ty);
                        let packed = self.pack_to_i64(raw, &args[0].ty);
                        self.call_runtime("__mayon_list_push", &[t, packed]);
                        Ok(None)
                    }
                    (Ty::Dict(_, _), "len") => Ok(self.call_runtime("__mayon_dict_len", &[t])),
                    (Ty::Dict(_, _), "set") => {
                        let k = self.lower_expr(&args[0])?.unwrap();
                        let raw_v = self.lower_expr(&args[1])?.unwrap();
                        let packed_v = self.pack_to_i64(raw_v, &args[1].ty);
                        if is_heap_ty(&args[1].ty) && !self.take_temp(raw_v) {
                            self.retain_val(packed_v, &args[1].ty);
                        }
                        self.call_runtime("__mayon_dict_set", &[t, k, packed_v]);
                        Ok(None)
                    }
                    (Ty::Dict(_, _), "get") => {
                        let k = self.lower_expr(&args[0])?.unwrap();
                        let raw = self.call_runtime("__mayon_dict_get", &[t, k]).unwrap();
                        Ok(Some(self.unpack_from_i64(raw, &expr.ty)))
                    }
                    (Ty::Dict(_, _), "has") => {
                        let k = self.lower_expr(&args[0])?.unwrap();
                        Ok(self.call_runtime("__mayon_dict_has", &[t, k]))
                    }
                    (Ty::Str, "len") => Ok(self.call_runtime("__mayon_str_len", &[t])),
                    (Ty::Option(_), "is_some") => {
                        let tag = self.load_struct_slot(t, 0);
                        Ok(Some(self.builder.ins().icmp_imm(IntCC::Equal, tag, 1)))
                    }
                    (Ty::Option(_), "is_none") => {
                        let tag = self.load_struct_slot(t, 0);
                        Ok(Some(self.builder.ins().icmp_imm(IntCC::Equal, tag, 0)))
                    }
                    (Ty::Result(_, _), "is_ok") => {
                        let tag = self.load_struct_slot(t, 0);
                        Ok(Some(self.builder.ins().icmp_imm(IntCC::Equal, tag, 0)))
                    }
                    (Ty::Result(_, _), "is_err") => {
                        let tag = self.load_struct_slot(t, 0);
                        Ok(Some(self.builder.ins().icmp_imm(IntCC::Equal, tag, 1)))
                    }
                    (Ty::Option(_), "unwrap_or") | (Ty::Result(_, _), "unwrap_or") => {
                        let ok_tag = if matches!(target.ty, Ty::Option(_)) { 1i64 } else { 0i64 };
                        let tag = self.load_struct_slot(t, 0);
                        let is_ok = self.builder.ins().icmp_imm(IntCC::Equal, tag, ok_tag);

                        let ok_bb = self.builder.create_block();
                        let fallback_bb = self.builder.create_block();
                        let merge_bb = self.builder.create_block();
                        let res_cl_ty = cl_type(&expr.ty).unwrap_or(types::I64);
                        self.builder.append_block_param(merge_bb, res_cl_ty);

                        self.builder.ins().brif(is_ok, ok_bb, &[], fallback_bb, &[]);

                        self.builder.switch_to_block(ok_bb);
                        self.builder.seal_block(ok_bb);
                        let raw = self.load_struct_slot(t, 1);
                        let ok_val = self.unpack_from_i64(raw, &expr.ty);
                        self.builder.ins().jump(merge_bb, &[ok_val]);

                        self.builder.switch_to_block(fallback_bb);
                        self.builder.seal_block(fallback_bb);
                        let def_val = self.lower_expr(&args[0])?.unwrap();
                        self.builder.ins().jump(merge_bb, &[def_val]);

                        self.builder.switch_to_block(merge_bb);
                        self.builder.seal_block(merge_bb);
                        Ok(Some(self.builder.block_params(merge_bb)[0]))
                    }
                    (_, other) => Err(format!("unsupported method '{}' in codegen", other)),
                }
            }
            TypedExprKind::StructInit { args, .. } => {
                let nf = self.builder.ins().iconst(types::I64, args.len() as i64);
                let handle = self.call_runtime("__mayon_struct_new", &[nf]).unwrap();
                for (i, arg) in args.iter().enumerate() {
                    let raw = self.lower_expr(arg)?.unwrap();
                    self.retain_val(raw, &arg.ty);
                    let val_i64 = self.pack_to_i64(raw, &arg.ty);
                    let idx = self.builder.ins().iconst(types::I64, i as i64);
                    if let Some(drop_addr) = self.drop_fn_addr_for(&arg.ty) {
                        self.call_runtime(
                            "__mayon_struct_set_field_drop",
                            &[handle, idx, drop_addr],
                        );
                    }
                    self.call_runtime("__mayon_struct_set", &[handle, idx, val_i64]);
                }
                self.temp_allocs.push((handle, expr.ty.clone()));
                Ok(Some(handle))
            }
            TypedExprKind::EnumInit { tag, args } => {
                let nf = self.builder.ins().iconst(types::I64, (1 + args.len()) as i64);
                let handle = self.call_runtime("__mayon_struct_new", &[nf]).unwrap();
                let slot0 = self.builder.ins().iconst(types::I64, 0);
                let tag_val = self.builder.ins().iconst(types::I64, *tag as i64);
                self.call_runtime("__mayon_struct_set", &[handle, slot0, tag_val]);
                for (i, arg) in args.iter().enumerate() {
                    let raw = self.lower_expr(arg)?.unwrap();
                    self.retain_val(raw, &arg.ty);
                    let val_i64 = self.pack_to_i64(raw, &arg.ty);
                    let idx = self.builder.ins().iconst(types::I64, (i + 1) as i64);
                    if let Some(drop_addr) = self.drop_fn_addr_for(&arg.ty) {
                        self.call_runtime(
                            "__mayon_struct_set_field_drop",
                            &[handle, idx, drop_addr],
                        );
                    }
                    self.call_runtime("__mayon_struct_set", &[handle, idx, val_i64]);
                }
                self.temp_allocs.push((handle, expr.ty.clone()));
                Ok(Some(handle))
            }
            TypedExprKind::Try { expr: inner } => {
                let handle = self.lower_expr(inner)?.unwrap();
                let ok_tag = if matches!(inner.ty, Ty::Option(_)) { 1i64 } else { 0i64 };
                let tag = self.load_struct_slot(handle, 0);
                let is_ok = self.builder.ins().icmp_imm(IntCC::Equal, tag, ok_tag);

                let ok_bb = self.builder.create_block();
                let early_ret_bb = self.builder.create_block();
                self.builder.ins().brif(is_ok, ok_bb, &[], early_ret_bb, &[]);

                self.builder.switch_to_block(early_ret_bb);
                self.builder.seal_block(early_ret_bb);
                if matches!(inner.ty, Ty::Option(_)) {
                    self.retain_val(handle, &inner.ty);
                    let temps = self.temp_allocs.clone();
                    for (tv, tty) in temps.into_iter().rev() {
                        self.release_val(tv, &tty);
                    }
                    self.release_all_scopes();
                    self.builder.ins().return_(&[handle]);
                } else {
                    // For Result[T, E], construct Err(e) with the function's Result return type
                    // (same tag=1 and slot 1 payload layout, just a fresh handle or retained handle).
                    self.retain_val(handle, &inner.ty);
                    let temps = self.temp_allocs.clone();
                    for (tv, tty) in temps.into_iter().rev() {
                        self.release_val(tv, &tty);
                    }
                    self.release_all_scopes();
                    self.builder.ins().return_(&[handle]);
                }

                self.builder.switch_to_block(ok_bb);
                self.builder.seal_block(ok_bb);
                let raw = self.load_struct_slot(handle, 1);
                Ok(Some(self.unpack_from_i64(raw, &expr.ty)))
            }
            TypedExprKind::FieldAccess {
                target, field_idx, ..
            } => {
                let handle = self.lower_expr(target)?.unwrap();
                let raw_i64 = self.load_struct_slot(handle, *field_idx);
                Ok(Some(self.unpack_from_i64(raw_i64, &expr.ty)))
            }
            TypedExprKind::Unary { op, expr: inner } => {
                let v = self.lower_expr(inner)?.unwrap();
                let res = match op {
                    UnaryOp::Neg => match inner.ty {
                        Ty::I64 => self.builder.ins().ineg(v),
                        Ty::F64 => self.builder.ins().fneg(v),
                        _ => return Err("invalid neg type".to_string()),
                    },
                    UnaryOp::Not => self.builder.ins().bxor_imm(v, 1),
                    UnaryOp::BitNot => self.builder.ins().bnot(v),
                };
                Ok(Some(res))
            }
            TypedExprKind::Binary { op, lhs, rhs } => {
                if lhs.ty == Ty::Bool && matches!(op, BinOp::And | BinOp::Or) {
                    let l = self.lower_expr(lhs)?.unwrap();
                    let rhs_bb = self.builder.create_block();
                    let merge_bb = self.builder.create_block();
                    self.builder.append_block_param(merge_bb, types::I8);

                    match op {
                        BinOp::And => {
                            self.builder.ins().brif(
                                l,
                                rhs_bb,
                                &[],
                                merge_bb,
                                &[l],
                            );
                        }
                        BinOp::Or => {
                            self.builder.ins().brif(
                                l,
                                merge_bb,
                                &[l],
                                rhs_bb,
                                &[],
                            );
                        }
                        _ => unreachable!(),
                    }

                    self.builder.switch_to_block(rhs_bb);
                    self.builder.seal_block(rhs_bb);
                    let r = self.lower_expr(rhs)?.unwrap();
                    self.builder.ins().jump(merge_bb, &[r]);

                    self.builder.switch_to_block(merge_bb);
                    self.builder.seal_block(merge_bb);
                    return Ok(Some(self.builder.block_params(merge_bb)[0]));
                }

                let l = self.lower_expr(lhs)?.unwrap();
                let r = self.lower_expr(rhs)?.unwrap();
                let res = match &lhs.ty {
                    Ty::I64 => match op {
                        BinOp::Add => self.builder.ins().iadd(l, r),
                        BinOp::Sub => self.builder.ins().isub(l, r),
                        BinOp::Mul => self.builder.ins().imul(l, r),
                        BinOp::Div | BinOp::Mod => {
                            let is_zero = self.builder.ins().icmp_imm(IntCC::Equal, r, 0);
                            let trap_bb = self.builder.create_block();
                            let ok_bb = self.builder.create_block();
                            self.builder.ins().brif(is_zero, trap_bb, &[], ok_bb, &[]);

                            self.builder.switch_to_block(trap_bb);
                            self.builder.seal_block(trap_bb);
                            let line = self.builder.ins().iconst(types::I64, expr.span.line as i64);
                            let col = self.builder.ins().iconst(types::I64, expr.span.col as i64);
                            self.call_runtime("__mayon_panic_div_zero_at", &[line, col]);
                            self.builder.ins().trap(TrapCode::INTEGER_DIVISION_BY_ZERO);

                            self.builder.switch_to_block(ok_bb);
                            self.builder.seal_block(ok_bb);
                            if matches!(op, BinOp::Div) {
                                self.builder.ins().sdiv(l, r)
                            } else {
                                self.builder.ins().srem(l, r)
                            }
                        }
                        BinOp::Eq => self.builder.ins().icmp(IntCC::Equal, l, r),
                        BinOp::Ne => self.builder.ins().icmp(IntCC::NotEqual, l, r),
                        BinOp::Lt => self.builder.ins().icmp(IntCC::SignedLessThan, l, r),
                        BinOp::Le => self.builder.ins().icmp(IntCC::SignedLessThanOrEqual, l, r),
                        BinOp::Gt => self.builder.ins().icmp(IntCC::SignedGreaterThan, l, r),
                        BinOp::Ge => self.builder.ins().icmp(IntCC::SignedGreaterThanOrEqual, l, r),
                        BinOp::BitAnd => self.builder.ins().band(l, r),
                        BinOp::BitOr => self.builder.ins().bor(l, r),
                        BinOp::BitXor => self.builder.ins().bxor(l, r),
                        BinOp::Shl => self.builder.ins().ishl(l, r),
                        BinOp::Shr => self.builder.ins().sshr(l, r),
                        _ => return Err(format!("unsupported int op {:?}", op)),
                    },
                    Ty::F64 => match op {
                        BinOp::Add => self.builder.ins().fadd(l, r),
                        BinOp::Sub => self.builder.ins().fsub(l, r),
                        BinOp::Mul => self.builder.ins().fmul(l, r),
                        BinOp::Div => self.builder.ins().fdiv(l, r),
                        BinOp::Eq => self.builder.ins().fcmp(FloatCC::Equal, l, r),
                        BinOp::Ne => self.builder.ins().fcmp(FloatCC::NotEqual, l, r),
                        BinOp::Lt => self.builder.ins().fcmp(FloatCC::LessThan, l, r),
                        BinOp::Le => self.builder.ins().fcmp(FloatCC::LessThanOrEqual, l, r),
                        BinOp::Gt => self.builder.ins().fcmp(FloatCC::GreaterThan, l, r),
                        BinOp::Ge => self.builder.ins().fcmp(FloatCC::GreaterThanOrEqual, l, r),
                        _ => return Err(format!("unsupported float op {:?}", op)),
                    },
                    Ty::Bool => match op {
                        BinOp::Eq => self.builder.ins().icmp(IntCC::Equal, l, r),
                        BinOp::Ne => self.builder.ins().icmp(IntCC::NotEqual, l, r),
                        _ => return Err(format!("unsupported bool op {:?}", op)),
                    },
                    Ty::Str => match op {
                        BinOp::Add => {
                            let res = self.call_runtime("__mayon_str_concat", &[l, r]).unwrap();
                            self.temp_allocs.push((res, Ty::Str));
                            res
                        }
                        BinOp::Eq => self.call_runtime("__mayon_str_eq", &[l, r]).unwrap(),
                        BinOp::Ne => {
                            let eq = self.call_runtime("__mayon_str_eq", &[l, r]).unwrap();
                            self.builder.ins().bxor_imm(eq, 1)
                        }
                        _ => return Err(format!("unsupported str op {:?}", op)),
                    },
                    other => return Err(format!("unsupported binary operand type {}", other)),
                };
                Ok(Some(res))
            }
            TypedExprKind::Call { callee, args } => {
                if callee == "sqrt" && args.len() == 1 {
                    let v = self.lower_expr(&args[0])?.unwrap();
                    return Ok(Some(self.builder.ins().sqrt(v)));
                }
                let mapped_callee = match callee.as_str() {
                    "abs" => "mayon_abs",
                    "min" => "mayon_min",
                    "max" => "mayon_max",
                    "sum" => "mayon_sum_list",
                    "iter_range" => "mayon_iter_range",
                    "iter_has_next" => "mayon_iter_has_next",
                    "next" => "mayon_iter_next",
                    other => other,
                };
                if self.inline_depth < 2 && callee != &self.current_fn_name {
                    if let Some(callee_fn) = self.inlinable_fns.get(callee) {
                        let mut arg_vals = Vec::with_capacity(args.len());
                        for a in args {
                            arg_vals.push(self.lower_expr(a)?.unwrap());
                        }
                        let mut callee_vars: HashMap<String, (Variable, Ty)> = HashMap::new();
                        for ((pname, _, pty), val) in callee_fn.params.iter().zip(arg_vals) {
                            let ct = cl_type(pty).unwrap();
                            let v = Variable::from_u32(self.next_var);
                            self.next_var += 1;
                            self.builder.declare_var(v, ct);
                            self.builder.def_var(v, val);
                            callee_vars.insert(pname.clone(), (v, pty.clone()));
                        }
                        let ret_ct = cl_type(&callee_fn.ret_type).unwrap();
                        let exit_bb = self.builder.create_block();
                        self.builder.append_block_param(exit_bb, ret_ct);

                        let saved_vars = std::mem::replace(&mut self.vars, callee_vars);
                        let saved_ret_bb = self.inline_return_bb.replace(exit_bb);
                        let saved_ret_ty = std::mem::replace(&mut self.ret_type, callee_fn.ret_type.clone());
                        let saved_fn_name = std::mem::replace(&mut self.current_fn_name, callee_fn.name.clone());
                        let saved_hoisted = std::mem::take(&mut self.hoisted_lists);
                        let saved_unchecked = std::mem::take(&mut self.unchecked_loop_lists);
                        self.inline_depth += 1;

                        let terminated = self.lower_stmts(&callee_fn.body)?;
                        if !terminated {
                            let zero = match &callee_fn.ret_type {
                                Ty::I64 => self.builder.ins().iconst(types::I64, 0),
                                Ty::F64 => self.builder.ins().f64const(0.0),
                                Ty::Bool => self.builder.ins().iconst(types::I8, 0),
                                _ => unreachable!(),
                            };
                            self.builder.ins().jump(exit_bb, &[zero]);
                        }

                        self.inline_depth -= 1;
                        self.vars = saved_vars;
                        self.inline_return_bb = saved_ret_bb;
                        self.ret_type = saved_ret_ty;
                        self.current_fn_name = saved_fn_name;
                        self.hoisted_lists = saved_hoisted;
                        self.unchecked_loop_lists = saved_unchecked;

                        self.builder.switch_to_block(exit_bb);
                        self.builder.seal_block(exit_bb);
                        return Ok(Some(self.builder.block_params(exit_bb)[0]));
                    }
                }
                let (fid, ret_ty) = self
                    .func_ids
                    .get(mapped_callee)
                    .ok_or_else(|| format!("unknown function '{}' in codegen", callee))?
                    .clone();
                let local_callee = self.module.declare_func_in_func(fid, self.builder.func);
                let mut arg_vals = Vec::with_capacity(args.len());
                for a in args {
                    if let Some(v) = self.lower_expr(a)? {
                        arg_vals.push(v);
                    }
                }
                let call = self.builder.ins().call(local_callee, &arg_vals);
                if ret_ty == Ty::Void {
                    Ok(None)
                } else {
                    let res = self.builder.inst_results(call)[0];
                    if is_heap_ty(&expr.ty) {
                        if let Ty::Dict(_, val_ty) = &expr.ty {
                            if callee == "dict_new" {
                                if let Some(drop_addr) = self.drop_fn_addr_for(val_ty) {
                                    self.call_runtime(
                                        "__mayon_dict_set_val_drop",
                                        &[res, drop_addr],
                                    );
                                }
                            }
                        }
                        self.temp_allocs.push((res, expr.ty.clone()));
                    }
                    Ok(Some(res))
                }
            }
            TypedExprKind::FuncAddr(name) => {
                let (fid, _) = self
                    .func_ids
                    .get(name)
                    .ok_or_else(|| format!("unknown function '{}' for func_addr", name))?
                    .clone();
                let fref = self.module.declare_func_in_func(fid, self.builder.func);
                Ok(Some(self.builder.ins().func_addr(types::I64, fref)))
            }
            TypedExprKind::AsyncCall { callee, args } => {
                let (fid, _) = self
                    .func_ids
                    .get(callee)
                    .ok_or_else(|| format!("unknown async function '{}'", callee))?
                    .clone();
                let fref = self.module.declare_func_in_func(fid, self.builder.func);
                let fn_ptr = self.builder.ins().func_addr(types::I64, fref);
                let arg_val = if args.is_empty() {
                    self.builder.ins().iconst(types::I64, 0)
                } else {
                    let v = self.lower_expr(&args[0])?.unwrap();
                    self.pack_to_i64(v, &args[0].ty)
                };
                let task_handle = self
                    .call_runtime("mayon_task_spawn", &[fn_ptr, arg_val])
                    .unwrap();
                Ok(Some(task_handle))
            }
            TypedExprKind::Await(inner) => {
                let handle = self.lower_expr(inner)?.unwrap();
                let raw = self.call_runtime("mayon_task_await", &[handle]).unwrap();
                if expr.ty == Ty::Void {
                    Ok(None)
                } else {
                    Ok(Some(self.unpack_from_i64(raw, &expr.ty)))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mayon_hir::lower;
    use mayon_lexer::tokenize;
    use mayon_parser::parse;
    use mayon_typeck::check;

    fn run_src(src: &str) -> i64 {
        let tokens = tokenize(src).unwrap();
        let ast = parse(&tokens).unwrap();
        let hir = lower(&ast);
        let typed = check(&hir).unwrap();
        jit_run(&typed).unwrap()
    }

    #[test]
    fn test_jit_fib_10() {
        let src = "\
def fib(n: int) -> int:
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)

def main() -> int:
    return fib(10)
";
        assert_eq!(run_src(src), 55);
    }

    #[test]
    fn test_jit_for_loop_sum() {
        let src = "\
def main() -> int:
    let mut total = 0
    for i in 0..100:
        total += i
    return total
";
        assert_eq!(run_src(src), 4950);
    }

    #[test]
    fn test_jit_list_int_and_print_str() {
        let src = "\
def main() -> int:
    let nums = [10, 20, 30]
    nums.push(40)
    print_str(\"list sum:\")
    let mut total = 0
    for i in 0..nums.len():
        total += nums[i]
    return total
";
        assert_eq!(run_src(src), 100);
    }

    #[test]
    fn test_jit_dict_str_int() {
        let src = "\
def main() -> int:
    let scores = dict_new()
    scores.set(\"alice\", 100)
    scores.set(\"bob\", 50)
    if scores.has(\"alice\"):
        return scores.get(\"alice\") + scores.get(\"bob\")
    return 0
";
        assert_eq!(run_src(src), 150);
    }

    #[test]
    fn test_jit_struct_point() {
        let src = "\
struct Point:
    x: int
    y: int

def main() -> int:
    let p = Point(10, 25)
    return p.x + p.y
";
        assert_eq!(run_src(src), 35);
    }

    #[test]
    fn test_emit_myni_opaque_export() {
        let src = "\
def internal_fee(amount: int) -> int:
    return amount / 100

export def charge(amount: int) -> int:
    requires amount > 0
    return amount + internal_fee(amount)
";
        let tokens = tokenize(src).unwrap();
        let ast = parse(&tokens).unwrap();
        let hir = lower(&ast);
        let typed = check(&hir).unwrap();
        let myni = emit_myni(&typed);
        assert!(myni.contains("export def charge(amount: int) -> int"));
        assert!(myni.contains("requires amount > 0"));
        assert!(!myni.contains("internal_fee"));
    }

    #[test]
    fn test_jit_short_circuit_and_or() {
        let src = "\
def main() -> int:
    let nums = [10, 20]
    let mut ok = 0
    if false and nums[99] == 0:
        ok += 1
    if true or nums[99] == 0:
        ok += 10
    return ok
";
        assert_eq!(run_src(src), 10);
    }

    #[test]
    fn test_jit_ergonomic_rc_aliasing_no_double_free() {
        let src = "\
def main() -> int:
    let a = [1, 2, 3]
    let b = a
    b.push(4)
    return a.len() + b.len()
";
        assert_eq!(run_src(src), 8);
    }

    #[test]
    fn test_emit_mylib_with_strings_and_externals() {
        let myni = "\
export def charge(amount: int) -> int
    requires amount > 0
";
        let exts = mayon_typeck::load_myni(myni).unwrap();
        let src = "\
import payments

def main() -> int:
    print_str(\"charging\")
    return charge(100)
";
        let tokens = tokenize(src).unwrap();
        let ast = parse(&tokens).unwrap();
        let hir = lower(&ast);
        let typed = mayon_typeck::check_with_imports(&hir, &exts).unwrap();
        let mut out_path = std::env::temp_dir();
        out_path.push("mayon_test_emit_mylib_externals.o");
        emit_mylib(&typed, &out_path).unwrap();
        assert!(out_path.exists());
        let _ = fs::remove_file(&out_path);
    }

    #[test]
    fn test_jit_temp_allocations_released() {
        let src = "\
struct Point:
    x: int
    y: int

def main() -> int:
    return Point(1, 2).x + [10, 20].len() + dict_new().len()
";
        assert_eq!(run_src(src), 3);
    }

    #[test]
    fn test_emit_executable_object() {
        let src = "\
def main() -> int:
    return 77
";
        let tokens = tokenize(src).unwrap();
        let ast = parse(&tokens).unwrap();
        let hir = lower(&ast);
        let typed = check(&hir).unwrap();
        let mut out_path = std::env::temp_dir();
        out_path.push("mayon_test_emit_exe.o");
        emit_executable_object(&typed, &out_path).unwrap();
        assert!(out_path.exists());
        let _ = fs::remove_file(&out_path);
    }

    #[test]
    fn test_jit_break_and_continue_in_for_and_while() {
        let src = "\
def main() -> int:
    let mut sum = 0
    for i in 0..10:
        if i == 2:
            continue
        if i == 5:
            break
        sum += i
    let mut w = 0
    while w < 10:
        w += 1
        if w == 3:
            continue
        if w == 5:
            break
        sum += w
    return sum
";
        assert_eq!(run_src(src), 15);
    }

    #[test]
    fn test_jit_field_and_index_assignment() {
        let src = "\
struct Point:
    x: int
    y: int

def main() -> int:
    let mut p = Point(1, 2)
    p.x = 10
    p.y += 8
    let arr = [5, 6, 7]
    arr[0] = 20
    arr[1] += 4
    return p.x + p.y + arr[0] + arr[1]
";
        assert_eq!(run_src(src), 50);
    }

    #[test]
    fn test_jit_struct_impl_methods() {
        let src = "\
struct Counter:
    val: int

impl Counter:
    def inc(self: mut ref Counter, by: int):
        self.val += by
    def get(self: ref Counter) -> int:
        return self.val

def main() -> int:
    let mut c = Counter(10)
    c.inc(5)
    c.inc(7)
    return c.get()
";
        assert_eq!(run_src(src), 22);
    }

    #[test]
    fn test_jit_string_ops() {
        let src = "\
def main() -> int:
    let a = \"hello\"
    let b = \" world\"
    let c = a + b
    let mut score = c.len()
    if c == \"hello world\":
        score += 10
    if a != b:
        score += 5
    return score
";
        assert_eq!(run_src(src), 26);
    }

    #[test]
    fn test_jit_generic_list_of_structs_and_floats() {
        let src = "\
struct Point:
    x: int
    y: int

def main() -> int:
    let pts = [Point(10, 20), Point(30, 40)]
    let fs = [1.5, 2.5]
    if fs[0] + fs[1] == 4.0:
        return pts[0].x + pts[1].y
    return 0
";
        assert_eq!(run_src(src), 50);
    }

    #[test]
    fn test_jit_generic_dict_str_struct() {
        let src = "\
struct User:
    id: int
    active: bool

def main() -> int:
    let users: Dict[str, User] = dict_new()
    users.set(\"alice\", User(42, true))
    if users.has(\"alice\"):
        let u = users.get(\"alice\")
        if u.active:
            return u.id
    return 0
";
        assert_eq!(run_src(src), 42);
    }

    #[test]
    fn test_jit_generic_fn_monomorphization() {
        let src = "\
struct Boxed:
    v: int

def first[T](arr: ref List[T]) -> T:
    return arr[0]

def main() -> int:
    let nums = [11, 22]
    let boxes = [Boxed(33), Boxed(44)]
    return first(nums) + first(boxes).v
";
        assert_eq!(run_src(src), 44);
    }

    #[test]
    fn test_jit_std_fs_env_time() {
        let mut tmp = std::env::temp_dir();
        tmp.push("mayon_std_fs_test.txt");
        let path_str = tmp.to_string_lossy().replace('\\', "/");
        let src = format!(
            "\
def main() -> int:
    let p = \"{}\"
    let wrote = fs_write(p, \"mayon_ok\")
    if not wrote or not fs_exists(p):
        return 1
    let content = fs_read(p)
    let removed = fs_remove(p)
    let t = time_now_ms()
    if content == \"mayon_ok\" and removed and t > 0:
        return 42
    return 2
",
            path_str
        );
        assert_eq!(run_src(&src), 42);
    }

    #[test]
    fn test_jit_runtime_contracts_pass() {
        let src = "\
def add_pos(a: int, b: int) -> int:
    requires a > 0
    requires b > 0
    ensures result > a
    return a + b

def main() -> int:
    let x = 10
    let y = 25
    return add_pos(x, y)
";
        assert_eq!(run_src(src), 35);
    }

    #[test]
    fn test_jit_multithreading_and_channels() {
        let src = "\
def worker_square(x: int) -> int:
    return x * x

def worker_inc(atom: int) -> int:
    for i in 0..500:
        atomic_add(atom, 1)
    return 1

def main() -> int:
    let cores = cpu_count()
    if cores < 1:
        return -1

    let t1 = thread_spawn(worker_square, 6)
    let t2 = thread_spawn(worker_square, 7)
    let sq_sum = thread_join(t1) + thread_join(t2)

    let atom = atomic_new(0)
    let w1 = thread_spawn(worker_inc, atom)
    let w2 = thread_spawn(worker_inc, atom)
    thread_join(w1)
    thread_join(w2)
    let total = atomic_load(atom)
    atomic_free(atom)

    let ch = chan_new()
    chan_send(ch, sq_sum)
    chan_send(ch, total)
    let out = chan_recv(ch) + chan_recv(ch)
    chan_free(ch)
    return out
";
        assert_eq!(run_src(src), 1085);
    }

    #[test]
    fn test_jit_multiprocessing_spawn_wait() {
        let src = "\
def main() -> int:
    let p = proc_spawn(\"echo mayon_mp_jit\")
    if p == 0:
        return -1
    let pid = proc_pid(p)
    let code = proc_wait(p)
    if pid > 0 and code == 0:
        return 100
    return -2
";
        assert_eq!(run_src(src), 100);
    }

    #[test]
    fn test_jit_const_enum_and_match() {
        let src = "\
const BASE: int = 10
const DOUBLE_BASE = BASE * 2

enum Shape:
    Point
    Circle(int)
    Rect(int, int)

def score(s: Shape) -> int:
    match s:
        case Shape.Point:
            return 1
        case Shape.Circle(r):
            return r * 3
        case Shape.Rect(w, h):
            return w * h

def classify(tag: str) -> int:
    match tag:
        case \"ok\":
            return 200
        case _:
            return 404

def main() -> int:
    let a = score(Shape.Point)
    let b = score(Shape.Circle(4))
    let c = score(Shape.Rect(5, 6))
    let d = classify(\"ok\")
    let e = classify(\"miss\")
    return DOUBLE_BASE + a + b + c + d + e
";
        // 20 + 1 + 12 + 30 + 200 + 404 = 667
        assert_eq!(run_src(src), 667);
    }

    #[test]
    fn test_jit_option_result_and_try() {
        let src = "\
def find_even(n: int) -> Option[int]:
    if n % 2 == 0:
        return Some(n)
    return None

def add_evens(a: int, b: int) -> Option[int]:
    let x = find_even(a)?
    let y = find_even(b)?
    return Some(x + y)

def safe_div(a: int, b: int) -> Result[int, str]:
    if b == 0:
        return Err(\"div0\")
    return Ok(a / b)

def div_chain(a: int, b: int) -> Result[int, str]:
    let q = safe_div(a, b)?
    return Ok(q + 5)

def main() -> int:
    let o1 = add_evens(4, 6)
    let o2 = add_evens(4, 5)
    let v1 = o1.unwrap_or(-1)
    let v2 = o2.unwrap_or(99)
    let mut flags = 0
    if o1.is_some() and o2.is_none():
        flags = 10

    let r1 = div_chain(20, 4)
    let r2 = div_chain(20, 0)
    let mut rsum = 0
    match r1:
        case Ok(v):
            rsum += v
        case Err(_):
            rsum += 1000
    if r2.is_err():
        rsum += r2.unwrap_or(7)
    return v1 + v2 + flags + rsum
";
        // 10 + 99 + 10 + (5 + 5) + 7 = 136
        assert_eq!(run_src(src), 136);
    }

    #[test]
    fn test_jit_per_scope_string_reclamation_no_leak() {
        let src = "\
def main() -> int:
    let mut i = 0
    let mut acc = 0
    while i < 5000:
        let s = \"hello \" + \"world\"
        acc += s.len()
        i += 1
    return acc
";
        assert_eq!(run_src(src), 55000);
    }

    #[test]
    fn test_aot_object_emission_with_tier1_and_tier2_symbols() {
        let src = "\
const FACTOR: int = 2

def safe_div(a: int, b: int) -> Result[int, str]:
    requires b >= 0
    if b == 0:
        return Err(\"zero\")
    return Ok(a / b)

def main() -> int:
    let msg = \"ok-\" + \"aot\"
    let r = safe_div(10, FACTOR)
    if r.is_ok() and msg.len() > 0:
        return r.unwrap_or(0)
    return 0
";
        let tokens = tokenize(src).unwrap();
        let ast = parse(&tokens).unwrap();
        let hir = lower(&ast);
        let typed = check(&hir).unwrap();
        let out_path = std::env::temp_dir().join("mayon_tier2_aot_test.o");
        emit_executable_object(&typed, &out_path).unwrap();
        assert!(fs::metadata(&out_path).unwrap().len() > 0);
        let _ = fs::remove_file(&out_path);

        let c_entry_path = std::env::temp_dir().join("mayon_tier3_c_entry_test.o");
        emit_executable_object_with_entry(&typed, &c_entry_path, true).unwrap();
        assert!(fs::metadata(&c_entry_path).unwrap().len() > 0);
        let _ = fs::remove_file(&c_entry_path);
    }

    #[test]
    fn test_jit_json_and_tcp_roundtrip() {
        let src = "\
def main() -> int:
    let obj = json_obj_new()
    json_obj_set_str(obj, \"service\", \"mayon-api\")
    json_obj_set_int(obj, \"workers\", 4)
    json_obj_set_bool(obj, \"ready\", true)
    let raw = json_stringify(obj)
    json_free(obj)

    let valid = json_is_valid(raw)
    let parsed = json_parse(raw)
    let workers = json_get_int(parsed, \"workers\")
    let svc = json_get_str(parsed, \"service\")
    let mut ok = 0
    if valid and json_get_bool(parsed, \"ready\") and svc == \"mayon-api\":
        ok = workers
    json_free(parsed)

    let listener = net_tcp_listen(\"127.0.0.1:0\")
    let port = net_tcp_local_port(listener)
    net_tcp_listener_close(listener)
    if port > 0:
        return ok + 100
    return -1
";
        assert_eq!(run_src(src), 104);
    }

    #[test]
    fn test_jit_stdlib_import_io_and_os() {
        let src = "\
import io
import os

def main() -> int:
    let dir = \"target/mayon_phase1_jit_dir/nested\"
    if not os.makedirs(dir):
        return -1
    let p = os.path_join(dir, \"notes.txt\")
    let f = io.open(p, \"w\")
    if f == 0:
        return -2
    io.write(f, \"line1\\nline2\\n\")
    io.flush(f)
    io.close(f)

    let fr = io.open(p, \"r\")
    let first = io.readline(fr)
    io.seek(fr, 0)
    let lines = io.readlines(fr)
    io.close(fr)

    let mut res = -3
    if first == \"line1\" and lines.len() == 2:
        res = 42
    os.rmtree(\"target/mayon_phase1_jit_dir\")
    return res
";
        assert_eq!(run_src(src), 42);
    }

    #[test]
    fn test_jit_stdlib_os_time_tempfile() {
        let src = "\
import os
import time
import tempfile

def main() -> int:
    let t0 = time.perf_counter()
    let iso = time.utc_iso()
    let ep = time.format_utc(0, \"%Y-%m-%d\")
    let tf = tempfile.write_temp(\"mayon_jit_p2_\", \".txt\", \"hello\")
    let mut ok = 0
    if os.argc() >= 1 and os.path_is_abs(tf) and iso.len() == 20 and ep == \"1970-01-01\":
        ok = 1
    tempfile.cleanup(tf)
    let t1 = time.perf_counter()
    if ok == 1 and t1 >= t0:
        return 77
    return -1
";
        assert_eq!(run_src(src), 77);
    }

    #[test]
    fn test_jit_stdlib_net_udp_and_dns() {
        let src = "\
import net

def main() -> int:
    let ip = net.dns_lookup(\"localhost\")
    let sock = net.udp_bind(\"127.0.0.1:0\")
    let port = net.udp_local_port(sock)
    net.udp_close(sock)
    if ip.len() > 0 and port > 0:
        return 88
    return -1
";
        assert_eq!(run_src(src), 88);
    }

    #[test]
    fn test_jit_debugger_breakpoints_locals_and_backtrace() {
        let src = "\
def helper(x: int) -> int:
    let total = x * 3
    return total + 1

def main() -> int:
    let a = 14
    return helper(a)
";
        let tokens = tokenize(src).unwrap();
        let ast = parse(&tokens).unwrap();
        let hir = lower(&ast);
        let typed = check(&hir).unwrap();

        mayon_rt::dbg_set_script(vec![
            "b 3".to_string(),
            "c".to_string(),
            "p total".to_string(),
            "bt".to_string(),
            "c".to_string(),
        ]);
        let ret = jit_run_debug(&typed, "test_dbg.myn", src).unwrap();
        assert_eq!(ret, 43);
        let out = mayon_rt::dbg_take_output();
        assert!(out.iter().any(|l| l.contains("Breakpoint set at line 3")));
        assert!(out.iter().any(|l| l.contains("total = 42")));
        assert!(out.iter().any(|l| l.contains("helper at line 3")));
        assert!(out.iter().any(|l| l.contains("main at line 7")));
    }

    #[test]
    fn test_jit_sibling_loop_same_var_name_no_double_free() {
        let src = "\
def main() -> int:
    let digits: List[str] = [\"0\", \"1\", \"2\", \"3\", \"4\"]
    let keys: List[str] = []
    for i in 0..5:
        let k = \"k_\" + digits[i]
        keys.push(k)

    let totals: Dict[str, int] = dict_new()
    for i in 0..5:
        let k = keys[i]
        totals.set(k, i + 10)

    let mut sum = 0
    for i in 0..5:
        let k = keys[i]
        if totals.has(k):
            sum += totals.get(k)
    return sum
";
        assert_eq!(run_src(src), 60);
    }

    #[test]
    fn test_jit_bitwise_ops_and_unified_print() {
        let src = "\
const MASK: int = (1 << 4) | 3

def main() -> int:
    let a: int = 12
    let b: int = 10
    let c: int = (a & b) + (a | b) + (a ^ b)
    let d: int = (1 << 5) >> 2
    let e: int = (~0) & 7
    print(c)
    print(1.5)
    print(true)
    print(\"ok\")
    return MASK + c + d + e
";
        // MASK = 19, c = 8 + 14 + 6 = 28, d = 8, e = 7 => 62
        assert_eq!(run_src(src), 62);
    }

    #[test]
    fn test_jit_fstrings_and_dict_literals() {
        let src = "\
def main() -> int:
    let scores: Dict[str, int] = {\"alice\": 10, \"bob\": 25}
    let empty: Dict[str, int] = {}
    let msg: str = f\"alice={scores.get(\\\"alice\\\")}, sum={10 + 25}, {{ok}}\"
    print(msg)
    if msg == \"alice=10, sum=35, {ok}\":
        return scores.get(\"alice\") + scores.get(\"bob\") + empty.len()
    return 0
";
        assert_eq!(run_src(src), 35);
    }
}
