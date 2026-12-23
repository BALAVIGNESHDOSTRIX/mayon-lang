//! Rattle-inspired static contract verifier, proof cache, and bounds-check eliminator (Phase 3).

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::fmt;
use std::hash::{Hash, Hasher};

use mayon_lexer::Span;
use mayon_parser::{BinOp, UnaryOp};
use mayon_typeck::{TypedContract, TypedExpr, TypedExprKind, TypedFn, TypedProgram, TypedStmt};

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

fn fn_hash(f: &TypedFn) -> u64 {
    let mut h = DefaultHasher::new();
    f.name.hash(&mut h);
    f.contracts.len().hash(&mut h);
    f.body.len().hash(&mut h);
    for (pname, _, _) in &f.params {
        pname.hash(&mut h);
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

fn verify_stmts(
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
                if eval_const_int(value).is_some_and(|v| v >= 0) {
                    non_neg_vars.insert(target.clone(), true);
                }
            }
            TypedStmt::Return { value: Some(v), .. } => {
                verify_expr(v, fns, bounded_loop, report)?;
            }
            TypedStmt::Return { value: None, .. } => {}
            TypedStmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                verify_expr(cond, fns, bounded_loop, report)?;
                verify_stmts(then_body, fns, non_neg_vars, bounded_loop, report)?;
                verify_stmts(else_body, fns, non_neg_vars, bounded_loop, report)?;
            }
            TypedStmt::While { cond, body, .. } => {
                verify_expr(cond, fns, bounded_loop, report)?;
                let detected = detect_len_bound(cond, non_neg_vars);
                if let Some((idx_var, list_var)) = detected {
                    let iv = idx_var.to_string();
                    let lv = list_var.to_string();
                    verify_stmts(body, fns, non_neg_vars, Some((&iv, &lv)), report)?;
                } else {
                    verify_stmts(body, fns, non_neg_vars, bounded_loop, report)?;
                }
            }
            TypedStmt::ExprStmt { expr, .. } => {
                verify_expr(expr, fns, bounded_loop, report)?;
            }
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
        } => eval_const_int(expr).map(|v| -v),
        TypedExprKind::Binary { op, lhs, rhs } => {
            let l = eval_const_int(lhs)?;
            let r = eval_const_int(rhs)?;
            match op {
                BinOp::Add => Some(l + r),
                BinOp::Sub => Some(l - r),
                BinOp::Mul => Some(l * r),
                BinOp::Div if r != 0 => Some(l / r),
                BinOp::Mod if r != 0 => Some(l % r),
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
        } => eval_int_with_env(expr, env).map(|v| -v),
        TypedExprKind::Binary { op, lhs, rhs } => {
            let l = eval_int_with_env(lhs, env)?;
            let r = eval_int_with_env(rhs, env)?;
            match op {
                BinOp::Add => Some(l + r),
                BinOp::Sub => Some(l - r),
                BinOp::Mul => Some(l * r),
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
}
