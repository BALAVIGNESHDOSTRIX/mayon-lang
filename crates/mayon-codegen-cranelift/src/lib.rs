//! Cranelift JIT and `.mylib` / `.myni` opaque package codegen for Mayon.

use std::collections::HashMap;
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
use mayon_typeck::{Ty, TypedContract, TypedExpr, TypedExprKind, TypedFn, TypedProgram, TypedStmt};

fn cl_type(ty: &Ty) -> Option<Type> {
    match ty {
        Ty::I64 | Ty::Str | Ty::List(_) | Ty::Dict(_, _) | Ty::Struct(_) => Some(types::I64),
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
        TypedExprKind::FieldAccess {
            target, field_idx, ..
        } => {
            format!("{}.#{}", format_expr(target), field_idx)
        }
        TypedExprKind::Unary { op, expr } => {
            let s = match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "not ",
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
    }
}

fn declare_runtime_imports<M: Module>(
    module: &mut M,
    func_ids: &mut HashMap<String, (FuncId, Ty)>,
) -> Result<(), String> {
    let specs: [(&str, &[Type], Option<Type>, Ty); 42] = [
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
        ("__mayon_panic_contract", &[types::I64], None, Ty::Void),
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
        ("__mayon_str_free", &[types::I64], None, Ty::Void),
        ("__mayon_rt_cleanup", &[], None, Ty::Void),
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
    emit_object_internal(program, out_path, None)
}

/// Compiles a [`TypedProgram`] into a native object file with `main` exported as `__mayon_main`.
pub fn emit_executable_object(program: &TypedProgram, out_path: &Path) -> Result<(), String> {
    emit_object_internal(program, out_path, Some("__mayon_main"))
}

fn emit_object_internal(
    program: &TypedProgram,
    out_path: &Path,
    export_main_as: Option<&str>,
) -> Result<(), String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("opt_level", "speed")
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

    let mut builder_ctx = FunctionBuilderContext::new();
    for f in &program.functions {
        compile_fn(f, &mut module, &mut builder_ctx, &func_ids)?;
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

/// Compiles a [`TypedProgram`] with Cranelift JIT (optimized) and executes `main() -> int`.
pub fn jit_run(program: &TypedProgram) -> Result<i64, String> {
    jit_run_with_opt(program, true)
}

/// Compiles a [`TypedProgram`] with Cranelift JIT (`release = true` uses speed opt_level) and runs `main()`.
pub fn jit_run_with_opt(program: &TypedProgram, release: bool) -> Result<i64, String> {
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
        "__mayon_panic_contract",
        mayon_rt::__mayon_panic_contract as *const u8,
    );
    jit_builder.symbol("__mayon_str_len", mayon_rt::__mayon_str_len as *const u8);
    jit_builder.symbol("__mayon_str_eq", mayon_rt::__mayon_str_eq as *const u8);
    jit_builder.symbol(
        "__mayon_str_concat",
        mayon_rt::__mayon_str_concat as *const u8,
    );
    jit_builder.symbol("__mayon_str_free", mayon_rt::__mayon_str_free as *const u8);
    jit_builder.symbol(
        "__mayon_rt_cleanup",
        mayon_rt::__mayon_rt_cleanup as *const u8,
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

    let mut builder_ctx = FunctionBuilderContext::new();
    for f in &program.functions {
        compile_fn(f, &mut module, &mut builder_ctx, &func_ids)?;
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
    Ok(main_fn())
}

fn is_heap_ty(ty: &Ty) -> bool {
    matches!(ty, Ty::List(_) | Ty::Dict(_, _) | Ty::Struct(_))
}

fn compile_fn<M: Module>(
    f: &TypedFn,
    module: &mut M,
    builder_ctx: &mut FunctionBuilderContext,
    func_ids: &HashMap<String, (FuncId, Ty)>,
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
        };
        lowerer.emit_requires_checks()?;
        let terminated = lowerer.lower_stmts(&f.body)?;
        if !terminated {
            lowerer.release_top_scope();
            if f.ret_type == Ty::Void {
                lowerer.builder.ins().return_(&[]);
            } else {
                let zero = match &f.ret_type {
                    Ty::I64 | Ty::Str | Ty::List(_) | Ty::Dict(_, _) | Ty::Struct(_) => {
                        lowerer.builder.ins().iconst(types::I64, 0)
                    }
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
    loop_stack: Vec<(Block, Block, usize)>,
    contracts: &'b [TypedContract],
    next_var: u32,
    ret_type: Ty,
}

impl<'a, 'b, M: Module> FnLowerer<'a, 'b, M> {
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
            Ty::List(_) => Some("__mayon_list_free"),
            Ty::Struct(_) => Some("__mayon_struct_free"),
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
            Ty::List(_) => {
                self.call_runtime("__mayon_list_retain", &[val]);
            }
            Ty::Dict(_, _) => {
                self.call_runtime("__mayon_dict_retain", &[val]);
            }
            Ty::Struct(_) => {
                self.call_runtime("__mayon_struct_retain", &[val]);
            }
            _ => {}
        }
    }

    fn release_val(&mut self, val: Value, ty: &Ty) {
        match ty {
            Ty::List(_) => {
                self.call_runtime("__mayon_list_free", &[val]);
            }
            Ty::Dict(_, _) => {
                self.call_runtime("__mayon_dict_free", &[val]);
            }
            Ty::Struct(_) => {
                self.call_runtime("__mayon_struct_free", &[val]);
            }
            _ => {}
        }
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

    fn take_temp(&mut self, val: Value) {
        if let Some(pos) = self.temp_allocs.iter().rposition(|(v, _)| *v == val) {
            self.temp_allocs.remove(pos);
        }
    }

    fn release_temps(&mut self) {
        let temps: Vec<(Value, Ty)> = std::mem::take(&mut self.temp_allocs);
        for (val, ty) in temps.into_iter().rev() {
            self.release_val(val, &ty);
        }
    }

    fn emit_contract_guard(&mut self, cond_val: Value, kind: i64) {
        let ok_bb = self.builder.create_block();
        let fail_bb = self.builder.create_block();
        self.builder.ins().brif(cond_val, ok_bb, &[], fail_bb, &[]);

        self.builder.switch_to_block(fail_bb);
        self.builder.seal_block(fail_bb);
        let k = self.builder.ins().iconst(types::I64, kind);
        self.call_runtime("__mayon_panic_contract", &[k]);
        self.builder.ins().trap(TrapCode::INTEGER_DIVISION_BY_ZERO);

        self.builder.switch_to_block(ok_bb);
        self.builder.seal_block(ok_bb);
    }

    fn emit_requires_checks(&mut self) -> Result<(), String> {
        let reqs: Vec<TypedExpr> = self
            .contracts
            .iter()
            .filter_map(|c| match c {
                TypedContract::Requires(e, _) => Some(e.clone()),
                _ => None,
            })
            .collect();
        for req in reqs {
            let cval = self
                .lower_expr(&req)?
                .ok_or_else(|| "requires contract produced no value".to_string())?;
            self.release_temps();
            self.emit_contract_guard(cval, 0);
        }
        Ok(())
    }

    fn emit_ensures_checks(&mut self, ret_val: Value, ret_ty: &Ty) -> Result<(), String> {
        let ensures: Vec<TypedExpr> = self
            .contracts
            .iter()
            .filter_map(|c| match c {
                TypedContract::Ensures(e, _) => Some(e.clone()),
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
            for ens in ensures {
                let cval = self
                    .lower_expr(&ens)?
                    .ok_or_else(|| "ensures contract produced no value".to_string())?;
                self.release_temps();
                self.emit_contract_guard(cval, 1);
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
        match stmt {
            TypedStmt::Let {
                name, ty, value, ..
            } => {
                let val = self.lower_expr(value)?;
                if let Some(ct) = cl_type(ty) {
                    if let Some(v) = val {
                        if is_heap_ty(ty) {
                            if matches!(value.kind, TypedExprKind::Var(_)) {
                                self.retain_val(v, ty);
                            } else {
                                self.take_temp(v);
                            }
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
                    }
                } else {
                    self.release_temps();
                }
                Ok(false)
            }
            TypedStmt::Assign { target, value, .. } => {
                let val = self.lower_expr(value)?;
                if let (Some((var, var_ty)), Some(v)) = (self.vars.get(target).cloned(), val) {
                    if is_heap_ty(&var_ty) {
                        if matches!(value.kind, TypedExprKind::Var(_)) {
                            self.retain_val(v, &var_ty);
                        } else {
                            self.take_temp(v);
                        }
                    }
                    self.release_temps();
                    if is_heap_ty(&var_ty) {
                        let old_handle = self.builder.use_var(var);
                        self.release_val(old_handle, &var_ty);
                    }
                    self.builder.def_var(var, v);
                } else {
                    self.release_temps();
                }
                Ok(false)
            }
            TypedStmt::Return { value, .. } => {
                if let Some(expr) = value {
                    let v = self
                        .lower_expr(expr)?
                        .ok_or_else(|| "void expression in return".to_string())?;
                    if is_heap_ty(&expr.ty) {
                        if matches!(expr.kind, TypedExprKind::Var(_)) {
                            self.retain_val(v, &expr.ty);
                        } else {
                            self.take_temp(v);
                        }
                    }
                    self.release_temps();
                    self.emit_ensures_checks(v, &expr.ty)?;
                    self.release_all_scopes();
                    self.builder.ins().return_(&[v]);
                } else if self.ret_type == Ty::Void {
                    self.release_temps();
                    self.release_all_scopes();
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
                self.owned_scopes.push(Vec::new());
                let then_term = self.lower_stmts(then_body)?;
                if !then_term {
                    self.release_top_scope();
                    self.builder.ins().jump(merge_bb, &[]);
                } else {
                    self.owned_scopes.pop();
                }

                self.builder.switch_to_block(else_bb);
                self.builder.seal_block(else_bb);
                self.owned_scopes.push(Vec::new());
                let else_term = self.lower_stmts(else_body)?;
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
            TypedStmt::While { cond, body, .. } => {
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
                self.loop_stack
                    .push((header_bb, exit_bb, self.owned_scopes.len()));
                self.owned_scopes.push(Vec::new());
                let body_term = self.lower_stmts(body)?;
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
                Ok(false)
            }
            TypedStmt::Break(_) => {
                let &(_, exit_bb, scope_depth) = self
                    .loop_stack
                    .last()
                    .ok_or_else(|| "`break` outside of loop in codegen".to_string())?;
                self.release_temps();
                self.release_scopes_down_to(scope_depth);
                self.builder.ins().jump(exit_bb, &[]);
                Ok(true)
            }
            TypedStmt::Continue(_) => {
                let &(header_bb, _, scope_depth) = self
                    .loop_stack
                    .last()
                    .ok_or_else(|| "`continue` outside of loop in codegen".to_string())?;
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
                if is_heap_ty(&value.ty) {
                    if matches!(value.kind, TypedExprKind::Var(_)) {
                        self.retain_val(val_i64, &value.ty);
                    } else {
                        self.take_temp(raw);
                    }
                }
                self.release_temps();
                let idx = self.builder.ins().iconst(types::I64, *field_idx as i64);
                self.call_runtime("__mayon_struct_set", &[handle, idx, val_i64]);
                Ok(false)
            }
            TypedStmt::IndexAssign {
                target,
                index,
                value,
                ..
            } => {
                let handle = self.lower_expr(target)?.unwrap();
                let idx = self.lower_expr(index)?.unwrap();
                let raw = self.lower_expr(value)?.unwrap();
                let val_i64 = self.pack_to_i64(raw, &value.ty);
                self.release_temps();
                self.call_runtime("__mayon_list_set", &[handle, idx, val_i64]);
                Ok(false)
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
            TypedExprKind::Index {
                target,
                index,
                bounds_checked,
            } => {
                let t = self.lower_expr(target)?.unwrap();
                let idx = self.lower_expr(index)?.unwrap();
                let fn_name = if *bounds_checked {
                    "__mayon_list_get"
                } else {
                    "__mayon_list_get_unchecked"
                };
                let raw = self.call_runtime(fn_name, &[t, idx]).unwrap();
                Ok(Some(self.unpack_from_i64(raw, &expr.ty)))
            }
            TypedExprKind::MethodCall {
                target,
                method,
                args,
            } => {
                let t = self.lower_expr(target)?.unwrap();
                match (&target.ty, method.as_str()) {
                    (Ty::List(_), "len") => Ok(self.call_runtime("__mayon_list_len", &[t])),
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
            TypedExprKind::FieldAccess {
                target, field_idx, ..
            } => {
                let handle = self.lower_expr(target)?.unwrap();
                let idx = self.builder.ins().iconst(types::I64, *field_idx as i64);
                let raw_i64 = self.call_runtime("__mayon_struct_get", &[handle, idx]).unwrap();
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
                            self.call_runtime("__mayon_panic_div_zero", &[]);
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
                        BinOp::Add => self.call_runtime("__mayon_str_concat", &[l, r]).unwrap(),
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
                let (fid, ret_ty) = self
                    .func_ids
                    .get(callee)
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
                        self.temp_allocs.push((res, expr.ty.clone()));
                    }
                    Ok(Some(res))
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
}
