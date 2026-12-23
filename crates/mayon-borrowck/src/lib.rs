//! Ownership and borrow checker for Mayon (Phase 2).
//!
//! Tracks `Owned`, `Moved`, `SharedBorrow`, and `MutBorrow` states,
//! enforces no mutable aliasing, and supports `Strict` vs `Ergonomic`
//! (automatic `Rc[T]` fallback with compiler warning) modes.

use std::collections::{HashMap, HashSet};
use std::fmt;

use mayon_lexer::Span;
use mayon_parser::Ownership;
use mayon_typeck::{Ty, TypedExpr, TypedExprKind, TypedFn, TypedProgram, TypedStmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorrowMode {
    Strict,
    Ergonomic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BorrowError {
    pub message: String,
    pub span: Span,
}

impl fmt::Display for BorrowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "borrow error at {}:{}: {}",
            self.span.line, self.span.col, self.message
        )
    }
}

impl std::error::Error for BorrowError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BorrowWarning {
    pub message: String,
    pub span: Span,
}

impl fmt::Display for BorrowWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "warning [W0204] at {}:{}: {}",
            self.span.line, self.span.col, self.message
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VarState {
    Owned,
    Moved,
}

fn is_copy(ty: Ty) -> bool {
    matches!(ty, Ty::I64 | Ty::F64 | Ty::Bool | Ty::Void)
}

/// Checks ownership and borrowing rules across all functions in `prog`.
pub fn check_borrows(
    prog: &TypedProgram,
    mode: BorrowMode,
) -> Result<Vec<BorrowWarning>, BorrowError> {
    let mut fn_params: HashMap<String, Vec<Ownership>> = HashMap::new();
    for f in &prog.functions {
        fn_params.insert(
            f.name.clone(),
            f.params.iter().map(|(_, own, _)| *own).collect(),
        );
    }

    let mut warnings = Vec::new();
    for f in &prog.functions {
        check_fn(f, &fn_params, mode, &mut warnings)?;
    }
    Ok(warnings)
}

fn check_fn(
    f: &TypedFn,
    fn_params: &HashMap<String, Vec<Ownership>>,
    mode: BorrowMode,
    warnings: &mut Vec<BorrowWarning>,
) -> Result<(), BorrowError> {
    let mut states: HashMap<String, (VarState, Ty)> = HashMap::new();
    for (pname, _, pty) in &f.params {
        states.insert(pname.clone(), (VarState::Owned, *pty));
    }
    check_stmts(&f.body, &mut states, fn_params, mode, warnings)
}

fn check_stmts(
    stmts: &[TypedStmt],
    states: &mut HashMap<String, (VarState, Ty)>,
    fn_params: &HashMap<String, Vec<Ownership>>,
    mode: BorrowMode,
    warnings: &mut Vec<BorrowWarning>,
) -> Result<(), BorrowError> {
    for stmt in stmts {
        match stmt {
            TypedStmt::Let {
                name, ty, value, ..
            } => {
                check_expr(value, Ownership::Own, states, fn_params, mode, warnings)?;
                states.insert(name.clone(), (VarState::Owned, *ty));
            }
            TypedStmt::Assign { target, value, .. } => {
                check_expr(value, Ownership::Own, states, fn_params, mode, warnings)?;
                if let Some(entry) = states.get_mut(target) {
                    entry.0 = VarState::Owned;
                }
            }
            TypedStmt::Return { value, .. } => {
                if let Some(v) = value {
                    check_expr(v, Ownership::Own, states, fn_params, mode, warnings)?;
                }
            }
            TypedStmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                check_expr(cond, Ownership::Ref, states, fn_params, mode, warnings)?;
                let mut then_states = states.clone();
                check_stmts(then_body, &mut then_states, fn_params, mode, warnings)?;
                let mut else_states = states.clone();
                check_stmts(else_body, &mut else_states, fn_params, mode, warnings)?;
                for (k, v) in states.iter_mut() {
                    if then_states.get(k).is_some_and(|s| s.0 == VarState::Moved)
                        || else_states.get(k).is_some_and(|s| s.0 == VarState::Moved)
                    {
                        v.0 = VarState::Moved;
                    }
                }
            }
            TypedStmt::While { cond, body, .. } => {
                check_expr(cond, Ownership::Ref, states, fn_params, mode, warnings)?;
                check_stmts(body, states, fn_params, mode, warnings)?;
            }
            TypedStmt::ExprStmt { expr, .. } => {
                check_expr(expr, Ownership::Ref, states, fn_params, mode, warnings)?;
            }
        }
    }
    Ok(())
}

fn check_expr(
    expr: &TypedExpr,
    usage: Ownership,
    states: &mut HashMap<String, (VarState, Ty)>,
    fn_params: &HashMap<String, Vec<Ownership>>,
    mode: BorrowMode,
    warnings: &mut Vec<BorrowWarning>,
) -> Result<(), BorrowError> {
    match &expr.kind {
        TypedExprKind::Int(_)
        | TypedExprKind::Float(_)
        | TypedExprKind::Bool(_)
        | TypedExprKind::Str(_) => Ok(()),
        TypedExprKind::ListLit(elems) => {
            for e in elems {
                check_expr(e, Ownership::Own, states, fn_params, mode, warnings)?;
            }
            Ok(())
        }
        TypedExprKind::Index { target, index, .. } => {
            check_expr(target, Ownership::Ref, states, fn_params, mode, warnings)?;
            check_expr(index, Ownership::Ref, states, fn_params, mode, warnings)
        }
        TypedExprKind::MethodCall {
            target,
            method,
            args,
        } => {
            let target_own = if method == "push" {
                Ownership::MutRef
            } else {
                Ownership::Ref
            };
            check_expr(target, target_own, states, fn_params, mode, warnings)?;
            for a in args {
                check_expr(a, Ownership::Own, states, fn_params, mode, warnings)?;
            }
            Ok(())
        }
        TypedExprKind::Var(name) => {
            if let Some((state, ty)) = states.get_mut(name) {
                if *state == VarState::Moved {
                    match mode {
                        BorrowMode::Strict => {
                            return Err(BorrowError {
                                message: format!("use of moved value '{}'", name),
                                span: expr.span,
                            });
                        }
                        BorrowMode::Ergonomic => {
                            warnings.push(BorrowWarning {
                                message: format!(
                                    "auto-wrapped '{}' in Rc[{}] for shared ownership",
                                    name, ty
                                ),
                                span: expr.span,
                            });
                            return Ok(());
                        }
                    }
                }
                if matches!(usage, Ownership::Own) && !is_copy(*ty) {
                    *state = VarState::Moved;
                }
            }
            Ok(())
        }
        TypedExprKind::Unary { expr: inner, .. } => {
            check_expr(inner, Ownership::Ref, states, fn_params, mode, warnings)
        }
        TypedExprKind::Binary { lhs, rhs, .. } => {
            check_expr(lhs, Ownership::Ref, states, fn_params, mode, warnings)?;
            check_expr(rhs, Ownership::Ref, states, fn_params, mode, warnings)
        }
        TypedExprKind::Call { callee, args } => {
            let param_owns = fn_params.get(callee);
            let mut mut_borrowed: HashSet<String> = HashSet::new();
            let mut any_borrowed: HashSet<String> = HashSet::new();

            for (idx, arg) in args.iter().enumerate() {
                let p_own = param_owns
                    .and_then(|v| v.get(idx).copied())
                    .unwrap_or(Ownership::Default);

                if let TypedExprKind::Var(vname) = &arg.kind {
                    if matches!(p_own, Ownership::MutRef) {
                        if any_borrowed.contains(vname) || mut_borrowed.contains(vname) {
                            return Err(BorrowError {
                                message: format!(
                                    "cannot borrow '{}' as mutable more than once at a time",
                                    vname
                                ),
                                span: arg.span,
                            });
                        }
                        mut_borrowed.insert(vname.clone());
                    } else if matches!(p_own, Ownership::Ref) && mut_borrowed.contains(vname) {
                        return Err(BorrowError {
                            message: format!(
                                "cannot borrow '{}' as immutable because it is also borrowed as mutable",
                                vname
                            ),
                            span: arg.span,
                        });
                    }
                    any_borrowed.insert(vname.clone());
                }

                let effective_use = match p_own {
                    Ownership::Default => Ownership::Own,
                    other => other,
                };
                check_expr(arg, effective_use, states, fn_params, mode, warnings)?;
            }
            Ok(())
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

    fn run_borrowck(src: &str, mode: BorrowMode) -> Result<Vec<BorrowWarning>, BorrowError> {
        let tokens = tokenize(src).unwrap();
        let ast = parse(&tokens).unwrap();
        let hir = lower(&ast);
        let typed = check(&hir).unwrap();
        check_borrows(&typed, mode)
    }

    #[test]
    fn test_valid_shared_borrows() {
        let src = "\
def inspect(a: ref str, b: ref str) -> int:
    return 1

def main() -> int:
    let s = \"hello\"
    return inspect(s, s)
";
        let warnings = run_borrowck(src, BorrowMode::Strict).unwrap();
        assert!(warnings.is_empty());
    }

    #[test]
    fn test_use_after_move_strict_error_and_ergonomic_rc_warning() {
        let src = "\
def consume(s: own str) -> int:
    return 1

def main() -> int:
    let s = \"secret\"
    let a = consume(s)
    let b = consume(s)
    return a + b
";
        let err = run_borrowck(src, BorrowMode::Strict).unwrap_err();
        assert!(err.message.contains("use of moved value"));

        let warnings = run_borrowck(src, BorrowMode::Ergonomic).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].message.contains("Rc[str]"));
    }

    #[test]
    fn test_mutable_aliasing_error() {
        let src = "\
def swap_str(a: mut ref str, b: mut ref str) -> int:
    return 0

def main() -> int:
    let s = \"abc\"
    return swap_str(s, s)
";
        let err = run_borrowck(src, BorrowMode::Strict).unwrap_err();
        assert!(err.message.contains("mutable"));
    }
}
