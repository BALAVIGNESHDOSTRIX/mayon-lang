//! Rattle-inspired static contract verifier, proof cache, and bounds-check eliminator (Phase 3).

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::fmt;
use std::hash::{Hash, Hasher};

use mayon_lexer::Span;
use mayon_parser::{BinOp, Ownership, UnaryOp};
use mayon_typeck::{Ty, TypedContract, TypedExpr, TypedExprKind, TypedFn, TypedProgram, TypedStmt};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyError {
    pub message: String,
    pub span: Span,
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "contract error at {}:{}: {}",
            self.span.line, self.span.col, self.message
        )
    }
}

impl std::error::Error for VerifyError {}

#[derive(Debug, Clone, Copy, Default)]
pub struct VerifyReport {
    pub checked_calls: usize,
    pub proved: usize,
    pub bounds_eliminated: usize,
    pub cache_hits: usize,
}

/// Content-addressed cache of verified function hashes (Rattle-inspired).
#[derive(Default)]
pub struct ProofCache {
    verified: HashMap<u64, bool>,
}

impl ProofCache {
    pub fn new() -> Self {
        Self::default()
    }
}

fn hash_ty<H: Hasher>(ty: &Ty, h: &mut H) {
    match ty {
        Ty::I64 => 0u8.hash(h),
        Ty::F64 => 1u8.hash(h),
        Ty::Bool => 2u8.hash(h),
        Ty::Str => 3u8.hash(h),
        Ty::List(inner) => {
            4u8.hash(h);
            hash_ty(inner, h);
        }
        Ty::Dict(k, v) => {
            5u8.hash(h);
            hash_ty(k, h);
            hash_ty(v, h);
        }
        Ty::Struct(id) => {
            6u8.hash(h);
            id.hash(h);
        }
        Ty::Enum(id) => {
            8u8.hash(h);
            id.hash(h);
        }
        Ty::Option(inner) => {
            9u8.hash(h);
            hash_ty(inner, h);
        }
        Ty::Result(ok, err) => {
            10u8.hash(h);
            hash_ty(ok, h);
            hash_ty(err, h);
        }
        Ty::Task(inner) => {
            11u8.hash(h);
            hash_ty(inner, h);
        }
        Ty::Void => 7u8.hash(h),
    }
}

fn hash_ownership<H: Hasher>(own: Ownership, h: &mut H) {
    match own {
        Ownership::Default => 0u8.hash(h),
        Ownership::Own => 1u8.hash(h),
        Ownership::Ref => 2u8.hash(h),
        Ownership::MutRef => 3u8.hash(h),
    }
}

fn hash_binop<H: Hasher>(op: BinOp, h: &mut H) {
    (op as u8).hash(h);
}

fn hash_unaryop<H: Hasher>(op: UnaryOp, h: &mut H) {
    (op as u8).hash(h);
}

fn hash_expr<H: Hasher>(expr: &TypedExpr, h: &mut H) {
    hash_ty(&expr.ty, h);
    match &expr.kind {
        TypedExprKind::Int(v) => {
            0u8.hash(h);
            v.hash(h);
        }
        TypedExprKind::Float(v) => {
            1u8.hash(h);
            v.to_bits().hash(h);
        }
        TypedExprKind::Bool(v) => {
            2u8.hash(h);
            v.hash(h);
        }
        TypedExprKind::Str(s) => {
            3u8.hash(h);
            s.hash(h);
        }
        TypedExprKind::Var(v) => {
            4u8.hash(h);
            v.hash(h);
        }
        TypedExprKind::ListLit(elems) => {
            5u8.hash(h);
            elems.len().hash(h);
            for e in elems {
                hash_expr(e, h);
            }
        }
        TypedExprKind::DictLit(entries) => {
            18u8.hash(h);
            entries.len().hash(h);
            for (k, v) in entries {
                hash_expr(k, h);
                hash_expr(v, h);
            }
        }
        TypedExprKind::Index { target, index, .. } => {
            6u8.hash(h);
            hash_expr(target, h);
            hash_expr(index, h);
        }
        TypedExprKind::MethodCall {
            target,
            method,
            args,
        } => {
            7u8.hash(h);
            hash_expr(target, h);
            method.hash(h);
            args.len().hash(h);
            for a in args {
                hash_expr(a, h);
            }
        }
        TypedExprKind::StructInit { struct_id, args } => {
            8u8.hash(h);
            struct_id.hash(h);
            args.len().hash(h);
            for a in args {
                hash_expr(a, h);
            }
        }
        TypedExprKind::EnumInit { tag, args } => {
            14u8.hash(h);
            tag.hash(h);
            args.len().hash(h);
            for a in args {
                hash_expr(a, h);
            }
        }
        TypedExprKind::Try { expr } | TypedExprKind::Await(expr) => {
            15u8.hash(h);
            hash_expr(expr, h);
        }
        TypedExprKind::AsyncCall { callee, args } => {
            16u8.hash(h);
            callee.hash(h);
            args.len().hash(h);
            for a in args {
                hash_expr(a, h);
            }
        }
        TypedExprKind::FieldAccess {
            target,
            struct_id,
            field_idx,
        } => {
            9u8.hash(h);
            hash_expr(target, h);
            struct_id.hash(h);
            field_idx.hash(h);
        }
        TypedExprKind::Unary { op, expr } => {
            10u8.hash(h);
            hash_unaryop(*op, h);
            hash_expr(expr, h);
        }
        TypedExprKind::Binary { op, lhs, rhs } => {
            11u8.hash(h);
            hash_binop(*op, h);
            hash_expr(lhs, h);
            hash_expr(rhs, h);
        }
        TypedExprKind::Call { callee, args } => {
            12u8.hash(h);
            callee.hash(h);
            args.len().hash(h);
            for a in args {
                hash_expr(a, h);
            }
        }
        TypedExprKind::FuncAddr(name) => {
            13u8.hash(h);
            name.hash(h);
        }
    }
}

fn hash_stmt<H: Hasher>(stmt: &TypedStmt, h: &mut H) {
    match stmt {
        TypedStmt::Let {
            name, ty, value, ..
        } => {
            0u8.hash(h);
            name.hash(h);
            hash_ty(ty, h);
            hash_expr(value, h);
        }
        TypedStmt::Assign { target, value, .. } => {
            1u8.hash(h);
            target.hash(h);
            hash_expr(value, h);
        }
        TypedStmt::Return { value, .. } => {
            2u8.hash(h);
            value.is_some().hash(h);
            if let Some(v) = value {
                hash_expr(v, h);
            }
        }
        TypedStmt::If {
            cond,
            then_body,
            else_body,
            ..
        } => {
            3u8.hash(h);
            hash_expr(cond, h);
            then_body.len().hash(h);
            for s in then_body {
                hash_stmt(s, h);
            }
            else_body.len().hash(h);
            for s in else_body {
                hash_stmt(s, h);
            }
        }
        TypedStmt::While { cond, body, .. } => {
            4u8.hash(h);
            hash_expr(cond, h);
            body.len().hash(h);
            for s in body {
                hash_stmt(s, h);
            }
        }
        TypedStmt::ExprStmt { expr, .. } => {
            5u8.hash(h);
            hash_expr(expr, h);
        }
        TypedStmt::FieldAssign {
            target,
            struct_id,
            field_idx,
            value,
            ..
        } => {
            6u8.hash(h);
            hash_expr(target, h);
            struct_id.hash(h);
            field_idx.hash(h);
            hash_expr(value, h);
        }
        TypedStmt::IndexAssign {
            target,
            index,
            value,
            ..
        } => {
            7u8.hash(h);
            hash_expr(target, h);
            hash_expr(index, h);
            hash_expr(value, h);
        }
        TypedStmt::Break(label, _) => {
            8u8.hash(h);
            label.hash(h);
        }
        TypedStmt::Continue(label, _) => {
            9u8.hash(h);
            label.hash(h);
        }
        TypedStmt::Match {
            scrutinee, arms, ..
        } => {
            10u8.hash(h);
            hash_expr(scrutinee, h);
            arms.len().hash(h);
            for arm in arms {
                arm.body.len().hash(h);
                for s in &arm.body {
                    hash_stmt(s, h);
                }
            }
        }
    }
}

fn fn_hash(f: &TypedFn) -> u64 {
    let mut h = DefaultHasher::new();
    f.name.hash(&mut h);
    f.exported.hash(&mut h);
    hash_ty(&f.ret_type, &mut h);
    f.params.len().hash(&mut h);
    for (pname, pown, pty) in &f.params {
        pname.hash(&mut h);
        hash_ownership(*pown, &mut h);
        hash_ty(pty, &mut h);
    }
    f.contracts.len().hash(&mut h);
    for c in &f.contracts {
        match c {
            TypedContract::Requires(e, _) => {
                0u8.hash(&mut h);
                hash_expr(e, &mut h);
            }
            TypedContract::Ensures(e, _) => {
                1u8.hash(&mut h);
                hash_expr(e, &mut h);
            }
        }
    }
    f.body.len().hash(&mut h);
    for s in &f.body {
        hash_stmt(s, &mut h);
    }
    h.finish()
}

struct ContractTarget {
    params: Vec<(String, mayon_parser::Ownership, mayon_typeck::Ty)>,
    contracts: Vec<TypedContract>,
}

/// Verifies `requires` contracts without mutating AST/IR.
pub fn verify(program: &TypedProgram, cache: &mut ProofCache) -> Result<VerifyReport, VerifyError> {
    let mut cloned = program.clone();
    verify_and_optimize(&mut cloned, cache)
}

/// Verifies `requires` contracts (internal + imported `.myni`) and eliminates
/// provably safe array/list bounds checks inside `0..arr.len()` loops.
pub fn verify_and_optimize(
    program: &mut TypedProgram,
    cache: &mut ProofCache,
) -> Result<VerifyReport, VerifyError> {
    let mut fn_contracts: HashMap<String, ContractTarget> = HashMap::new();
    for ext in &program.externals {
        fn_contracts.insert(
            ext.name.clone(),
            ContractTarget {
                params: ext.params.clone(),
                contracts: ext.contracts.clone(),
            },
        );
    }
    for f in &program.functions {
        fn_contracts.insert(
            f.name.clone(),
            ContractTarget {
                params: f.params.clone(),
                contracts: f.contracts.clone(),
            },
        );
    }

    let mut report = VerifyReport::default();
    let mut non_neg_vars: HashMap<String, bool> = HashMap::new();

    for f in &mut program.functions {
        let key = fn_hash(f);
        if cache.verified.get(&key) == Some(&true) {
            report.cache_hits += 1;
        }
        non_neg_vars.clear();
        verify_stmts(
            &f.name,
            &f.contracts,
            &mut f.body,
            &fn_contracts,
            &mut non_neg_vars,
            None,
            &mut report,
        )?;
        cache.verified.insert(key, true);
    }
    Ok(report)
}

fn is_non_neg_increment(value: &TypedExpr, var_name: &str) -> bool {
    if let TypedExprKind::Binary {
        op: BinOp::Add,
        lhs,
        rhs,
    } = &value.kind
    {
        let (var_side, const_side) = match (&lhs.kind, &rhs.kind) {
            (TypedExprKind::Var(v), _) if v == var_name => (true, rhs.as_ref()),
            (_, TypedExprKind::Var(v)) if v == var_name => (true, lhs.as_ref()),
            _ => (false, rhs.as_ref()),
        };
        if var_side {
            if let Some(k) = eval_const_int(const_side) {
                return k >= 0;
            }
        }
    }
    false
}

fn is_safe_bounded_loop(body: &[TypedStmt], idx_var: &str, list_var: &str) -> bool {
    body.iter()
        .all(|stmt| stmt_safe_for_bounds(stmt, idx_var, list_var))
}

fn stmt_safe_for_bounds(stmt: &TypedStmt, idx_var: &str, list_var: &str) -> bool {
    match stmt {
        TypedStmt::Let { value, .. } => expr_safe_for_bounds(value, list_var),
        TypedStmt::Assign { target, value, .. } => {
            if target == list_var {
                return false;
            }
            if target == idx_var && !is_non_neg_increment(value, idx_var) {
                return false;
            }
            expr_safe_for_bounds(value, list_var)
        }
        TypedStmt::Return { value, .. } => value
            .as_ref()
            .is_none_or(|v| expr_safe_for_bounds(v, list_var)),
        TypedStmt::If {
            cond,
            then_body,
            else_body,
            ..
        } => {
            expr_safe_for_bounds(cond, list_var)
                && is_safe_bounded_loop(then_body, idx_var, list_var)
                && is_safe_bounded_loop(else_body, idx_var, list_var)
        }
        TypedStmt::While { cond, body, .. } => {
            expr_safe_for_bounds(cond, list_var) && is_safe_bounded_loop(body, idx_var, list_var)
        }
        TypedStmt::ExprStmt { expr, .. } => expr_safe_for_bounds(expr, list_var),
        TypedStmt::FieldAssign { target, value, .. } => {
            expr_safe_for_bounds(target, list_var) && expr_safe_for_bounds(value, list_var)
        }
        TypedStmt::IndexAssign {
            target,
            index,
            value,
            ..
        } => {
            expr_safe_for_bounds(target, list_var)
                && expr_safe_for_bounds(index, list_var)
                && expr_safe_for_bounds(value, list_var)
        }
        TypedStmt::Match {
            scrutinee, arms, ..
        } => {
            expr_safe_for_bounds(scrutinee, list_var)
                && arms
                    .iter()
                    .all(|a| is_safe_bounded_loop(&a.body, idx_var, list_var))
        }
        TypedStmt::Break(_, _) | TypedStmt::Continue(_, _) => true,
    }
}

fn expr_safe_for_bounds(expr: &TypedExpr, list_var: &str) -> bool {
    match &expr.kind {
        TypedExprKind::ListLit(elems) => elems.iter().all(|e| expr_safe_for_bounds(e, list_var)),
        TypedExprKind::DictLit(entries) => entries
            .iter()
            .all(|(k, v)| expr_safe_for_bounds(k, list_var) && expr_safe_for_bounds(v, list_var)),
        TypedExprKind::Index { target, index, .. } => {
            expr_safe_for_bounds(target, list_var) && expr_safe_for_bounds(index, list_var)
        }
        TypedExprKind::MethodCall {
            target,
            method,
            args,
        } => {
            if let TypedExprKind::Var(tname) = &target.kind {
                if tname == list_var && method != "len" && method != "push" {
                    return false;
                }
            }
            expr_safe_for_bounds(target, list_var)
                && args.iter().all(|a| expr_safe_for_bounds(a, list_var))
        }
        TypedExprKind::StructInit { args, .. } | TypedExprKind::EnumInit { args, .. } => {
            args.iter().all(|a| expr_safe_for_bounds(a, list_var))
        }
        TypedExprKind::Try { expr: inner } | TypedExprKind::Await(inner) => {
            expr_safe_for_bounds(inner, list_var)
        }
        TypedExprKind::AsyncCall { args, .. } => {
            args.iter().all(|a| expr_safe_for_bounds(a, list_var))
        }
        TypedExprKind::FieldAccess { target, .. } => expr_safe_for_bounds(target, list_var),
        TypedExprKind::Unary { expr: inner, .. } => expr_safe_for_bounds(inner, list_var),
        TypedExprKind::Binary { lhs, rhs, .. } => {
            expr_safe_for_bounds(lhs, list_var) && expr_safe_for_bounds(rhs, list_var)
        }
        TypedExprKind::Call { args, .. } => {
            for a in args {
                if let TypedExprKind::Var(v) = &a.kind {
                    if v == list_var {
                        return false;
                    }
                }
                if !expr_safe_for_bounds(a, list_var) {
                    return false;
                }
            }
            true
        }
        _ => true,
    }
}

fn verify_stmts(
    fn_name: &str,
    fn_contracts_self: &[TypedContract],
    stmts: &mut [TypedStmt],
    fns: &HashMap<String, ContractTarget>,
    non_neg_vars: &mut HashMap<String, bool>,
    bounded_loop: Option<(&str, &str)>,
    report: &mut VerifyReport,
) -> Result<(), VerifyError> {
    for s in stmts {
        match s {
            TypedStmt::Let { name, value, .. } => {
                verify_expr(value, fns, bounded_loop, report)?;
                if eval_const_int(value).is_some_and(|v| v >= 0) {
                    non_neg_vars.insert(name.clone(), true);
                } else {
                    non_neg_vars.insert(name.clone(), false);
                }
            }
            TypedStmt::Assign { target, value, .. } => {
                verify_expr(value, fns, bounded_loop, report)?;
                if eval_const_int(value).is_some_and(|v| v >= 0)
                    || (non_neg_vars.get(target).copied() == Some(true)
                        && is_non_neg_increment(value, target))
                {
                    non_neg_vars.insert(target.clone(), true);
                } else {
                    non_neg_vars.insert(target.clone(), false);
                }
            }
            TypedStmt::Return { value: Some(v), span } => {
                verify_expr(v, fns, bounded_loop, report)?;
                if let Some(ret_val) = eval_const_int(v) {
                    let mut env = HashMap::new();
                    env.insert("result".to_string(), ret_val);
                    for c in fn_contracts_self {
                        if let TypedContract::Ensures(ens_expr, _) = c {
                            report.checked_calls += 1;
                            if let Some(ok) = eval_const_bool(ens_expr, &env) {
                                if !ok {
                                    return Err(VerifyError {
                                        message: format!(
                                            "post-condition violated in '{}'",
                                            fn_name
                                        ),
                                        span: *span,
                                    });
                                }
                                report.proved += 1;
                            }
                        }
                    }
                }
            }
            TypedStmt::Return { value: None, .. } => {}
            TypedStmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                verify_expr(cond, fns, bounded_loop, report)?;
                verify_stmts(
                    fn_name,
                    fn_contracts_self,
                    then_body,
                    fns,
                    non_neg_vars,
                    bounded_loop,
                    report,
                )?;
                verify_stmts(
                    fn_name,
                    fn_contracts_self,
                    else_body,
                    fns,
                    non_neg_vars,
                    bounded_loop,
                    report,
                )?;
            }
            TypedStmt::While { cond, body, .. } => {
                verify_expr(cond, fns, bounded_loop, report)?;
                let detected = detect_len_bound(cond, non_neg_vars);
                if let Some((idx_var, list_var)) = detected {
                    let iv = idx_var.to_string();
                    let lv = list_var.to_string();
                    if is_safe_bounded_loop(body, &iv, &lv) {
                        verify_stmts(
                            fn_name,
                            fn_contracts_self,
                            body,
                            fns,
                            non_neg_vars,
                            Some((&iv, &lv)),
                            report,
                        )?;
                    } else {
                        verify_stmts(
                            fn_name,
                            fn_contracts_self,
                            body,
                            fns,
                            non_neg_vars,
                            bounded_loop,
                            report,
                        )?;
                    }
                } else {
                    verify_stmts(
                        fn_name,
                        fn_contracts_self,
                        body,
                        fns,
                        non_neg_vars,
                        bounded_loop,
                        report,
                    )?;
                }
            }
            TypedStmt::ExprStmt { expr, .. } => {
                verify_expr(expr, fns, bounded_loop, report)?;
            }
            TypedStmt::FieldAssign { target, value, .. } => {
                verify_expr(target, fns, bounded_loop, report)?;
                verify_expr(value, fns, bounded_loop, report)?;
            }
            TypedStmt::IndexAssign {
                target,
                index,
                value,
                bounds_checked,
                ..
            } => {
                verify_expr(target, fns, bounded_loop, report)?;
                verify_expr(index, fns, bounded_loop, report)?;
                verify_expr(value, fns, bounded_loop, report)?;
                if let Some((iv, lv)) = bounded_loop {
                    if let (TypedExprKind::Var(tname), TypedExprKind::Var(iname)) =
                        (&target.kind, &index.kind)
                    {
                        if tname == lv && iname == iv && *bounds_checked {
                            *bounds_checked = false;
                            report.bounds_eliminated += 1;
                        }
                    }
                }
            }
            TypedStmt::Match {
                scrutinee, arms, ..
            } => {
                verify_expr(scrutinee, fns, bounded_loop, report)?;
                for arm in arms {
                    verify_stmts(
                        fn_name,
                        fn_contracts_self,
                        &mut arm.body,
                        fns,
                        non_neg_vars,
                        bounded_loop,
                        report,
                    )?;
                }
            }
            TypedStmt::Break(_, _) | TypedStmt::Continue(_, _) => {}
        }
    }
    Ok(())
}

/// Detects `i < arr.len()` where `i` was initialized `>= 0`.
fn detect_len_bound<'a>(
    cond: &'a TypedExpr,
    non_neg_vars: &HashMap<String, bool>,
) -> Option<(&'a str, &'a str)> {
    if let TypedExprKind::Binary {
        op: BinOp::Lt,
        lhs,
        rhs,
    } = &cond.kind
    {
        if let TypedExprKind::Var(idx_var) = &lhs.kind {
            if non_neg_vars.get(idx_var).copied() == Some(true) {
                if let TypedExprKind::MethodCall {
                    target,
                    method,
                    args,
                } = &rhs.kind
                {
                    if method == "len" && args.is_empty() {
                        if let TypedExprKind::Var(list_var) = &target.kind {
                            return Some((idx_var.as_str(), list_var.as_str()));
                        }
                    }
                }
            }
        }
    }
    None
}

fn verify_expr(
    expr: &mut TypedExpr,
    fns: &HashMap<String, ContractTarget>,
    bounded_loop: Option<(&str, &str)>,
    report: &mut VerifyReport,
) -> Result<(), VerifyError> {
    let span = expr.span;
    match &mut expr.kind {
        TypedExprKind::ListLit(elems) => {
            for e in elems {
                verify_expr(e, fns, bounded_loop, report)?;
            }
            Ok(())
        }
        TypedExprKind::DictLit(entries) => {
            for (k, v) in entries {
                verify_expr(k, fns, bounded_loop, report)?;
                verify_expr(v, fns, bounded_loop, report)?;
            }
            Ok(())
        }
        TypedExprKind::Index {
            target,
            index,
            bounds_checked,
        } => {
            verify_expr(target, fns, bounded_loop, report)?;
            verify_expr(index, fns, bounded_loop, report)?;
            if let Some((idx_var, list_var)) = bounded_loop {
                if let (TypedExprKind::Var(tname), TypedExprKind::Var(iname)) =
                    (&target.kind, &index.kind)
                {
                    if tname == list_var && iname == idx_var {
                        *bounds_checked = false;
                        report.bounds_eliminated += 1;
                    }
                }
            }
            Ok(())
        }
        TypedExprKind::MethodCall { target, args, .. } => {
            verify_expr(target, fns, bounded_loop, report)?;
            for a in args {
                verify_expr(a, fns, bounded_loop, report)?;
            }
            Ok(())
        }
        TypedExprKind::StructInit { args, .. } | TypedExprKind::EnumInit { args, .. } => {
            for a in args {
                verify_expr(a, fns, bounded_loop, report)?;
            }
            Ok(())
        }
        TypedExprKind::Try { expr: inner } | TypedExprKind::Await(inner) => {
            verify_expr(inner, fns, bounded_loop, report)
        }
        TypedExprKind::AsyncCall { args, .. } => {
            for a in args.iter_mut() {
                verify_expr(a, fns, bounded_loop, report)?;
            }
            Ok(())
        }
        TypedExprKind::FieldAccess { target, .. } => {
            verify_expr(target, fns, bounded_loop, report)
        }
        TypedExprKind::Unary { expr: inner, .. } => verify_expr(inner, fns, bounded_loop, report),
        TypedExprKind::Binary { lhs, rhs, .. } => {
            verify_expr(lhs, fns, bounded_loop, report)?;
            verify_expr(rhs, fns, bounded_loop, report)
        }
        TypedExprKind::Call { callee, args } => {
            for a in args.iter_mut() {
                verify_expr(a, fns, bounded_loop, report)?;
            }
            if let Some(target_fn) = fns.get(callee) {
                let mut env: HashMap<String, i64> = HashMap::new();
                for ((pname, _, _), arg) in target_fn.params.iter().zip(args.iter()) {
                    if let Some(v) = eval_const_int(arg) {
                        env.insert(pname.clone(), v);
                    }
                }
                for c in &target_fn.contracts {
                    if let TypedContract::Requires(req, _) = c {
                        report.checked_calls += 1;
                        if let Some(ok) = eval_const_bool(req, &env) {
                            if !ok {
                                return Err(VerifyError {
                                    message: format!(
                                        "pre-condition violated in call to '{}'",
                                        callee
                                    ),
                                    span,
                                });
                            }
                            report.proved += 1;
                        }
                    }
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn eval_const_int(e: &TypedExpr) -> Option<i64> {
    match &e.kind {
        TypedExprKind::Int(v) => Some(*v),
        TypedExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => eval_const_int(expr).and_then(|v| v.checked_neg()),
        TypedExprKind::Unary {
            op: UnaryOp::BitNot,
            expr,
        } => eval_const_int(expr).map(|v| !v),
        TypedExprKind::Binary { op, lhs, rhs } => {
            let l = eval_const_int(lhs)?;
            let r = eval_const_int(rhs)?;
            match op {
                BinOp::Add => l.checked_add(r),
                BinOp::Sub => l.checked_sub(r),
                BinOp::Mul => l.checked_mul(r),
                BinOp::Div if r != 0 => l.checked_div(r),
                BinOp::Mod if r != 0 => l.checked_rem(r),
                BinOp::BitAnd => Some(l & r),
                BinOp::BitOr => Some(l | r),
                BinOp::BitXor => Some(l ^ r),
                BinOp::Shl => Some(l.wrapping_shl(r as u32)),
                BinOp::Shr => Some(l.wrapping_shr(r as u32)),
                _ => None,
            }
        }
        _ => None,
    }
}

fn eval_const_bool(e: &TypedExpr, env: &HashMap<String, i64>) -> Option<bool> {
    match &e.kind {
        TypedExprKind::Bool(b) => Some(*b),
        TypedExprKind::Unary {
            op: UnaryOp::Not,
            expr,
        } => eval_const_bool(expr, env).map(|b| !b),
        TypedExprKind::Binary { op, lhs, rhs } => match op {
            BinOp::And => Some(eval_const_bool(lhs, env)? && eval_const_bool(rhs, env)?),
            BinOp::Or => Some(eval_const_bool(lhs, env)? || eval_const_bool(rhs, env)?),
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let l = eval_int_with_env(lhs, env)?;
                let r = eval_int_with_env(rhs, env)?;
                Some(match op {
                    BinOp::Eq => l == r,
                    BinOp::Ne => l != r,
                    BinOp::Lt => l < r,
                    BinOp::Le => l <= r,
                    BinOp::Gt => l > r,
                    BinOp::Ge => l >= r,
                    _ => unreachable!(),
                })
            }
            _ => None,
        },
        _ => None,
    }
}

fn eval_int_with_env(e: &TypedExpr, env: &HashMap<String, i64>) -> Option<i64> {
    match &e.kind {
        TypedExprKind::Int(v) => Some(*v),
        TypedExprKind::Var(name) => env.get(name).copied(),
        TypedExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => eval_int_with_env(expr, env).and_then(|v| v.checked_neg()),
        TypedExprKind::Binary { op, lhs, rhs } => {
            let l = eval_int_with_env(lhs, env)?;
            let r = eval_int_with_env(rhs, env)?;
            match op {
                BinOp::Add => l.checked_add(r),
                BinOp::Sub => l.checked_sub(r),
                BinOp::Mul => l.checked_mul(r),
                _ => None,
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mayon_hir::lower;
    use mayon_lexer::tokenize;
    use mayon_parser::parse;
    use mayon_typeck::check;

    fn verify_src(src: &str, cache: &mut ProofCache) -> Result<VerifyReport, VerifyError> {
        let tokens = tokenize(src).unwrap();
        let ast = parse(&tokens).unwrap();
        let hir = lower(&ast);
        let mut typed = check(&hir).unwrap();
        verify_and_optimize(&mut typed, cache)
    }

    #[test]
    fn test_proved_contract_and_cache_hit() {
        let src = "\
export def charge(amount: int) -> int:
    requires amount > 0
    return amount

def main() -> int:
    return charge(100)
";
        let mut cache = ProofCache::new();
        let rep1 = verify_src(src, &mut cache).unwrap();
        assert_eq!(rep1.proved, 1);
        assert_eq!(rep1.cache_hits, 0);

        let rep2 = verify_src(src, &mut cache).unwrap();
        assert_eq!(rep2.cache_hits, 2);
    }

    #[test]
    fn test_violated_contract_rejected() {
        let src = "\
export def charge(amount: int) -> int:
    requires amount > 0
    return amount

def main() -> int:
    return charge(0)
";
        let mut cache = ProofCache::new();
        let err = verify_src(src, &mut cache).unwrap_err();
        assert!(err.message.contains("pre-condition violated"));
    }

    #[test]
    fn test_bounds_check_elimination_in_loop() {
        let src = "\
def sum_list(arr: ref List[int]) -> int:
    let mut total = 0
    for i in 0..arr.len():
        total += arr[i]
    return total
";
        let mut cache = ProofCache::new();
        let rep = verify_src(src, &mut cache).unwrap();
        assert_eq!(rep.bounds_eliminated, 1);
    }

    #[test]
    fn test_ensures_proved_and_violated() {
        let good_src = "\
def always_pos() -> int:
    ensures result > 0
    return 42
";
        let mut cache = ProofCache::new();
        let rep = verify_src(good_src, &mut cache).unwrap();
        assert_eq!(rep.proved, 1);

        let bad_src = "\
def always_pos() -> int:
    ensures result > 0
    return -5
";
        let err = verify_src(bad_src, &mut cache).unwrap_err();
        assert!(err.message.contains("post-condition violated"));
    }

    #[test]
    fn test_proof_cache_detects_body_change() {
        let src1 = "\
def f() -> int:
    return 1
";
        let src2 = "\
def f() -> int:
    return 2
";
        let mut cache = ProofCache::new();
        let rep1 = verify_src(src1, &mut cache).unwrap();
        assert_eq!(rep1.cache_hits, 0);

        let rep2 = verify_src(src2, &mut cache).unwrap();
        assert_eq!(rep2.cache_hits, 0);

        let rep3 = verify_src(src2, &mut cache).unwrap();
        assert_eq!(rep3.cache_hits, 1);
    }

    #[test]
    fn test_bounds_check_not_eliminated_when_index_decremented() {
        let src = "\
def unsafe_loop(arr: ref List[int]) -> int:
    let mut i = 0
    let mut total = 0
    while i < arr.len():
        i -= 1
        total += arr[i]
    return total
";
        let mut cache = ProofCache::new();
        let rep = verify_src(src, &mut cache).unwrap();
        assert_eq!(rep.bounds_eliminated, 0);
    }
}
