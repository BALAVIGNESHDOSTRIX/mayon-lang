//! Cranelift JIT and `.mylib` / `.myni` opaque package codegen for Mayon.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, AbiParam, InstBuilder, Type, Value};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use mayon_parser::{BinOp, Ownership, UnaryOp};
use mayon_typeck::{Ty, TypedContract, TypedExpr, TypedExprKind, TypedFn, TypedProgram, TypedStmt};

extern "C" fn mayon_print_int(v: i64) {
    println!("{}", v);
}

extern "C" fn mayon_print_str(handle: i64) {
    if handle != 0 {
        let s = unsafe { &*(handle as *const String) };
        println!("{}", s);
    }
}

extern "C" fn mayon_list_new() -> i64 {
    let boxed: Box<Vec<i64>> = Box::new(Vec::new());
    Box::into_raw(boxed) as i64
}

extern "C" fn mayon_list_push(handle: i64, val: i64) {
    let v = unsafe { &mut *(handle as *mut Vec<i64>) };
    v.push(val);
}

extern "C" fn mayon_list_len(handle: i64) -> i64 {
    let v = unsafe { &*(handle as *const Vec<i64>) };
    v.len() as i64
}

extern "C" fn mayon_list_get(handle: i64, idx: i64) -> i64 {
    let v = unsafe { &*(handle as *const Vec<i64>) };
    if idx < 0 || (idx as usize) >= v.len() {
        panic!("index out of bounds: {} (len {})", idx, v.len());
    }
    v[idx as usize]
}

extern "C" fn mayon_list_get_unchecked(handle: i64, idx: i64) -> i64 {
    let v = unsafe { &*(handle as *const Vec<i64>) };
    unsafe { *v.get_unchecked(idx as usize) }
}

extern "C" fn mayon_list_free(handle: i64) {
    if handle != 0 {
        unsafe {
            drop(Box::from_raw(handle as *mut Vec<i64>));
        }
    }
}

fn cl_type(ty: Ty) -> Option<Type> {
    match ty {
        Ty::I64 | Ty::Str | Ty::ListInt => Some(types::I64),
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
    let specs: [(&str, &[Type], Option<Type>, Ty); 7] = [
        ("print_int", &[types::I64], None, Ty::Void),
        ("print_str", &[types::I64], None, Ty::Void),
        ("__mayon_list_new", &[], Some(types::I64), Ty::ListInt),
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

    let mut free_sig = module.make_signature();
    free_sig.params.push(AbiParam::new(types::I64));
    let free_id = module
        .declare_function("__mayon_list_free", Linkage::Import, &free_sig)
        .map_err(|e| e.to_string())?;
    func_ids.insert("__mayon_list_free".to_string(), (free_id, Ty::Void));

    Ok(())
}

/// Compiles a [`TypedProgram`] into a native `.mylib` object archive on disk.
pub fn emit_mylib(program: &TypedProgram, out_path: &Path) -> Result<(), String> {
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

    for f in &program.functions {
        let mut sig = module.make_signature();
        for (_, _, pty) in &f.params {
            if let Some(ct) = cl_type(*pty) {
                sig.params.push(AbiParam::new(ct));
            }
        }
        if let Some(ct) = cl_type(f.ret_type) {
            sig.returns.push(AbiParam::new(ct));
        }
        let linkage = if f.exported {
            Linkage::Export
        } else {
            Linkage::Local
        };
        let id = module
            .declare_function(&f.name, linkage, &sig)
            .map_err(|e| e.to_string())?;
        func_ids.insert(f.name.clone(), (id, f.ret_type));
    }

    let mut builder_ctx = FunctionBuilderContext::new();
    let mut str_pool = Vec::new();
    for f in &program.functions {
        compile_fn(f, &mut module, &mut builder_ctx, &func_ids, &mut str_pool)?;
    }

    let product = module.finish();
    let bytes = product.emit().map_err(|e| e.to_string())?;
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(out_path, bytes).map_err(|e| e.to_string())
}

/// Compiles a [`TypedProgram`] with Cranelift JIT (optimized) and executes `main() -> int`.
pub fn jit_run(program: &TypedProgram) -> Result<i64, String> {
    jit_run_with_opt(program, true)
}

/// Compiles a [`TypedProgram`] with Cranelift JIT (`release = true` uses speed opt_level) and runs `main()`.
pub fn jit_run_with_opt(program: &TypedProgram, release: bool) -> Result<i64, String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("opt_level", if release { "speed" } else { "none" })
        .map_err(|e| e.to_string())?;
    let isa_builder = cranelift_native::builder().map_err(|e| e.to_string())?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| e.to_string())?;

    let mut jit_builder = JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
    jit_builder.symbol("print_int", mayon_print_int as *const u8);
    jit_builder.symbol("print_str", mayon_print_str as *const u8);
    jit_builder.symbol("__mayon_list_new", mayon_list_new as *const u8);
    jit_builder.symbol("__mayon_list_push", mayon_list_push as *const u8);
    jit_builder.symbol("__mayon_list_len", mayon_list_len as *const u8);
    jit_builder.symbol("__mayon_list_get", mayon_list_get as *const u8);
    jit_builder.symbol(
        "__mayon_list_get_unchecked",
        mayon_list_get_unchecked as *const u8,
    );
    jit_builder.symbol("__mayon_list_free", mayon_list_free as *const u8);

    let mut module = JITModule::new(jit_builder);
    let mut func_ids: HashMap<String, (FuncId, Ty)> = HashMap::new();

    declare_runtime_imports(&mut module, &mut func_ids)?;

    for f in &program.functions {
        let mut sig = module.make_signature();
        for (_, _, pty) in &f.params {
            if let Some(ct) = cl_type(*pty) {
                sig.params.push(AbiParam::new(ct));
            }
        }
        if let Some(ct) = cl_type(f.ret_type) {
            sig.returns.push(AbiParam::new(ct));
        }
        let id = module
            .declare_function(&f.name, Linkage::Export, &sig)
            .map_err(|e| e.to_string())?;
        func_ids.insert(f.name.clone(), (id, f.ret_type));
    }

    let mut builder_ctx = FunctionBuilderContext::new();
    let mut str_pool: Vec<Box<String>> = Vec::new();
    for f in &program.functions {
        compile_fn(f, &mut module, &mut builder_ctx, &func_ids, &mut str_pool)?;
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

fn compile_fn<M: Module>(
    f: &TypedFn,
    module: &mut M,
    builder_ctx: &mut FunctionBuilderContext,
    func_ids: &HashMap<String, (FuncId, Ty)>,
    str_pool: &mut Vec<Box<String>>,
) -> Result<(), String> {
    let mut ctx = module.make_context();
    for (_, _, pty) in &f.params {
        if let Some(ct) = cl_type(*pty) {
            ctx.func.signature.params.push(AbiParam::new(ct));
        }
    }
    if let Some(ct) = cl_type(f.ret_type) {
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
            if let Some(ct) = cl_type(*pty) {
                let var = Variable::from_u32(next_var);
                next_var += 1;
                builder.declare_var(var, ct);
                let val = builder.block_params(entry)[idx];
                builder.def_var(var, val);
                vars.insert(pname.clone(), (var, *pty));
            }
        }

        let mut lowerer = FnLowerer {
            builder,
            module,
            func_ids,
            vars,
            owned_lists: Vec::new(),
            next_var,
            ret_type: f.ret_type,
            str_pool,
        };
        let terminated = lowerer.lower_stmts(&f.body)?;
        if !terminated {
            lowerer.drop_owned_lists(None);
            if f.ret_type == Ty::Void {
                lowerer.builder.ins().return_(&[]);
            } else {
                let zero = match f.ret_type {
                    Ty::I64 | Ty::Str | Ty::ListInt => lowerer.builder.ins().iconst(types::I64, 0),
                    Ty::F64 => lowerer.builder.ins().f64const(0.0),
                    Ty::Bool => lowerer.builder.ins().iconst(types::I8, 0),
                    Ty::Void => unreachable!(),
                };
                lowerer.builder.ins().return_(&[zero]);
            }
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

struct FnLowerer<'a, 'b, 'c, M: Module> {
    builder: FunctionBuilder<'a>,
    module: &'b mut M,
    func_ids: &'b HashMap<String, (FuncId, Ty)>,
    vars: HashMap<String, (Variable, Ty)>,
    owned_lists: Vec<(String, Variable)>,
    next_var: u32,
    ret_type: Ty,
    str_pool: &'c mut Vec<Box<String>>,
}

impl<'a, 'b, 'c, M: Module> FnLowerer<'a, 'b, 'c, M> {
    fn call_runtime(&mut self, name: &str, args: &[Value]) -> Option<Value> {
        let &(fid, ret_ty) = self.func_ids.get(name).expect("runtime fn declared");
        let callee = self.module.declare_func_in_func(fid, self.builder.func);
        let call = self.builder.ins().call(callee, args);
        if ret_ty == Ty::Void {
            None
        } else {
            Some(self.builder.inst_results(call)[0])
        }
    }

    fn drop_owned_lists(&mut self, skip_var: Option<&str>) {
        let to_drop: Vec<(String, Variable)> = self.owned_lists.clone();
        for (name, var) in to_drop {
            if skip_var == Some(name.as_str()) {
                continue;
            }
            let handle = self.builder.use_var(var);
            self.call_runtime("__mayon_list_free", &[handle]);
        }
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
                if let Some(ct) = cl_type(*ty) {
                    let var = if let Some(&(existing, _)) = self.vars.get(name) {
                        existing
                    } else {
                        let v = Variable::from_u32(self.next_var);
                        self.next_var += 1;
                        self.builder.declare_var(v, ct);
                        self.vars.insert(name.clone(), (v, *ty));
                        if *ty == Ty::ListInt {
                            self.owned_lists.push((name.clone(), v));
                        }
                        v
                    };
                    if let Some(v) = val {
                        self.builder.def_var(var, v);
                    }
                }
                Ok(false)
            }
            TypedStmt::Assign { target, value, .. } => {
                let val = self.lower_expr(value)?;
                if let (Some(&(var, _)), Some(v)) = (self.vars.get(target), val) {
                    self.builder.def_var(var, v);
                }
                Ok(false)
            }
            TypedStmt::Return { value, .. } => {
                if let Some(expr) = value {
                    let v = self
                        .lower_expr(expr)?
                        .ok_or_else(|| "void expression in return".to_string())?;
                    let skip = match &expr.kind {
                        TypedExprKind::Var(n) => Some(n.as_str()),
                        _ => None,
                    };
                    self.drop_owned_lists(skip);
                    self.builder.ins().return_(&[v]);
                } else if self.ret_type == Ty::Void {
                    self.drop_owned_lists(None);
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

                let then_bb = self.builder.create_block();
                let else_bb = self.builder.create_block();
                let merge_bb = self.builder.create_block();

                self.builder.ins().brif(cval, then_bb, &[], else_bb, &[]);

                self.builder.switch_to_block(then_bb);
                self.builder.seal_block(then_bb);
                let then_term = self.lower_stmts(then_body)?;
                if !then_term {
                    self.builder.ins().jump(merge_bb, &[]);
                }

                self.builder.switch_to_block(else_bb);
                self.builder.seal_block(else_bb);
                let else_term = self.lower_stmts(else_body)?;
                if !else_term {
                    self.builder.ins().jump(merge_bb, &[]);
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
                self.builder.ins().brif(cval, body_bb, &[], exit_bb, &[]);

                self.builder.switch_to_block(body_bb);
                self.builder.seal_block(body_bb);
                let body_term = self.lower_stmts(body)?;
                if !body_term {
                    self.builder.ins().jump(header_bb, &[]);
                }

                self.builder.seal_block(header_bb);
                self.builder.switch_to_block(exit_bb);
                self.builder.seal_block(exit_bb);
                Ok(false)
            }
            TypedStmt::ExprStmt { expr, .. } => {
                let _ = self.lower_expr(expr)?;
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
                let boxed = Box::new(s.clone());
                let ptr = (&*boxed as *const String) as i64;
                self.str_pool.push(boxed);
                Ok(Some(self.builder.ins().iconst(types::I64, ptr)))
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
                for e in elems {
                    let v = self.lower_expr(e)?.unwrap();
                    self.call_runtime("__mayon_list_push", &[list_ptr, v]);
                }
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
                Ok(self.call_runtime(fn_name, &[t, idx]))
            }
            TypedExprKind::MethodCall {
                target,
                method,
                args,
            } => {
                let t = self.lower_expr(target)?.unwrap();
                match method.as_str() {
                    "len" => Ok(self.call_runtime("__mayon_list_len", &[t])),
                    "push" => {
                        let a = self.lower_expr(&args[0])?.unwrap();
                        self.call_runtime("__mayon_list_push", &[t, a]);
                        Ok(None)
                    }
                    other => Err(format!("unsupported method '{}' in codegen", other)),
                }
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
                let l = self.lower_expr(lhs)?.unwrap();
                let r = self.lower_expr(rhs)?.unwrap();
                let res = match lhs.ty {
                    Ty::I64 => match op {
                        BinOp::Add => self.builder.ins().iadd(l, r),
                        BinOp::Sub => self.builder.ins().isub(l, r),
                        BinOp::Mul => self.builder.ins().imul(l, r),
                        BinOp::Div => self.builder.ins().sdiv(l, r),
                        BinOp::Mod => self.builder.ins().srem(l, r),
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
                        BinOp::And => self.builder.ins().band(l, r),
                        BinOp::Or => self.builder.ins().bor(l, r),
                        _ => return Err(format!("unsupported bool op {:?}", op)),
                    },
                    other => return Err(format!("unsupported binary operand type {}", other)),
                };
                Ok(Some(res))
            }
            TypedExprKind::Call { callee, args } => {
                let &(fid, ret_ty) = self
                    .func_ids
                    .get(callee)
                    .ok_or_else(|| format!("unknown function '{}' in codegen", callee))?;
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
                    Ok(Some(self.builder.inst_results(call)[0]))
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
}
