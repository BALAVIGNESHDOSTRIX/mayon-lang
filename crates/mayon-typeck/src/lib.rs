//! Static type checker, `.myni` interface loader, and inference for Mayon HIR.

use std::collections::HashMap;
use std::fmt;

use mayon_hir::{lower, HirContract, HirExpr, HirFn, HirProgram, HirStmt};
use mayon_lexer::{tokenize, Span};
use mayon_parser::{parse, BinOp, Ownership, TypeExpr, UnaryOp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    I64,
    F64,
    Bool,
    Str,
    ListInt,
    Void,
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::I64 => write!(f, "int"),
            Ty::F64 => write!(f, "float"),
            Ty::Bool => write!(f, "bool"),
            Ty::Str => write!(f, "str"),
            Ty::ListInt => write!(f, "List[int]"),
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
pub struct TypedProgram {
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
    pub name: String,
    pub params: Vec<(String, Ownership, Ty)>,
    pub ret_type: Ty,
    pub contracts: Vec<TypedContract>,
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
        cond: TypedExpr,
        body: Vec<TypedStmt>,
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
}

#[derive(Clone)]
struct FnSig {
    params: Vec<Ty>,
    ret: Ty,
}

#[derive(Clone, Copy)]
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

    for ext in externals {
        fns.insert(
            ext.name.clone(),
            FnSig {
                params: ext.params.iter().map(|(_, _, t)| *t).collect(),
                ret: ext.ret_type,
            },
        );
    }

    for f in &hir.functions {
        let mut params = Vec::with_capacity(f.params.len());
        for (_, _, te, _) in &f.params {
            params.push(resolve_type(te)?);
        }
        let ret = match &f.ret_type {
            Some(te) => resolve_type(te)?,
            None => Ty::Void,
        };
        fns.insert(f.name.clone(), FnSig { params, ret });
    }

    let mut typed_fns = Vec::with_capacity(hir.functions.len());
    for f in &hir.functions {
        typed_fns.push(check_fn(f, &fns)?);
    }

    Ok(TypedProgram {
        functions: typed_fns,
        externals: externals.to_vec(),
    })
}

fn resolve_type(te: &TypeExpr) -> Result<Ty, TypeError> {
    match te.name.as_str() {
        "int" | "i64" => Ok(Ty::I64),
        "float" | "f64" => Ok(Ty::F64),
        "bool" => Ok(Ty::Bool),
        "str" => Ok(Ty::Str),
        "List" if te.args.len() == 1 && matches!(te.args[0].name.as_str(), "int" | "i64") => {
            Ok(Ty::ListInt)
        }
        other => Err(TypeError {
            message: format!("unknown type '{}'", other),
            span: te.span,
        }),
    }
}

fn check_fn(f: &HirFn, fns: &HashMap<String, FnSig>) -> Result<TypedFn, TypeError> {
    let sig = &fns[&f.name];
    let mut scopes: Vec<HashMap<String, VarInfo>> = vec![HashMap::new()];
    let mut typed_params = Vec::with_capacity(f.params.len());

    for ((pname, pown, _, _), &pty) in f.params.iter().zip(sig.params.iter()) {
        scopes[0].insert(
            pname.clone(),
            VarInfo {
                ty: pty,
                mutable: matches!(pown, Ownership::MutRef),
            },
        );
        typed_params.push((pname.clone(), *pown, pty));
    }

    let mut typed_contracts = Vec::with_capacity(f.contracts.len());
    for c in &f.contracts {
        match c {
            HirContract::Requires(e, span) => {
                let te = check_expr(e, &scopes, fns)?;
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
                            ty: sig.ret,
                            mutable: false,
                        },
                    );
                }
                let te = check_expr(e, &scopes, fns);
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

    let body = check_block(&f.body, sig.ret, &mut scopes, fns)?;

    Ok(TypedFn {
        exported: f.exported,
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
        if let Some(&info) = scope.get(name) {
            return Some(info);
        }
    }
    None
}

fn check_block(
    stmts: &[HirStmt],
    expected_ret: Ty,
    scopes: &mut Vec<HashMap<String, VarInfo>>,
    fns: &HashMap<String, FnSig>,
) -> Result<Vec<TypedStmt>, TypeError> {
    scopes.push(HashMap::new());
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        out.push(check_stmt(s, expected_ret, scopes, fns)?);
    }
    scopes.pop();
    Ok(out)
}

fn check_stmt(
    stmt: &HirStmt,
    expected_ret: Ty,
    scopes: &mut Vec<HashMap<String, VarInfo>>,
    fns: &HashMap<String, FnSig>,
) -> Result<TypedStmt, TypeError> {
    match stmt {
        HirStmt::Let {
            name,
            mutable,
            ty,
            value,
            span,
        } => {
            let val = check_expr(value, scopes, fns)?;
            let final_ty = if let Some(te) = ty {
                let ann = resolve_type(te)?;
                if ann != val.ty {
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
                val.ty
            };
            scopes.last_mut().unwrap().insert(
                name.clone(),
                VarInfo {
                    ty: final_ty,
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
            let val = check_expr(value, scopes, fns)?;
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
        HirStmt::Return { value, span } => {
            let typed_val = match value {
                Some(e) => {
                    let te = check_expr(e, scopes, fns)?;
                    if te.ty != expected_ret {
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
                    if expected_ret != Ty::Void {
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
            let tcond = check_expr(cond, scopes, fns)?;
            if tcond.ty != Ty::Bool {
                return Err(TypeError {
                    message: format!("if condition must be bool, found {}", tcond.ty),
                    span: tcond.span,
                });
            }
            let tthen = check_block(then_body, expected_ret, scopes, fns)?;
            let telse = check_block(else_body, expected_ret, scopes, fns)?;
            Ok(TypedStmt::If {
                cond: tcond,
                then_body: tthen,
                else_body: telse,
                span: *span,
            })
        }
        HirStmt::While { cond, body, span } => {
            let tcond = check_expr(cond, scopes, fns)?;
            if tcond.ty != Ty::Bool {
                return Err(TypeError {
                    message: format!("while condition must be bool, found {}", tcond.ty),
                    span: tcond.span,
                });
            }
            let tbody = check_block(body, expected_ret, scopes, fns)?;
            Ok(TypedStmt::While {
                cond: tcond,
                body: tbody,
                span: *span,
            })
        }
        HirStmt::ExprStmt { expr, span } => {
            let texpr = check_expr(expr, scopes, fns)?;
            Ok(TypedStmt::ExprStmt {
                expr: texpr,
                span: *span,
            })
        }
    }
}

fn check_expr(
    expr: &HirExpr,
    scopes: &[HashMap<String, VarInfo>],
    fns: &HashMap<String, FnSig>,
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
        HirExpr::Var(name, s) => {
            let info = lookup_var(scopes, name).ok_or_else(|| TypeError {
                message: format!("undefined variable '{}'", name),
                span: *s,
            })?;
            Ok(TypedExpr {
                kind: TypedExprKind::Var(name.clone()),
                ty: info.ty,
                span: *s,
            })
        }
        HirExpr::ListLit(elems, s) => {
            let mut telems = Vec::with_capacity(elems.len());
            for e in elems {
                let te = check_expr(e, scopes, fns)?;
                if te.ty != Ty::I64 {
                    return Err(TypeError {
                        message: format!("List[int] element must be int, found {}", te.ty),
                        span: te.span,
                    });
                }
                telems.push(te);
            }
            Ok(TypedExpr {
                kind: TypedExprKind::ListLit(telems),
                ty: Ty::ListInt,
                span: *s,
            })
        }
        HirExpr::Index {
            target,
            index,
            span,
        } => {
            let ttarget = check_expr(target, scopes, fns)?;
            if ttarget.ty != Ty::ListInt {
                return Err(TypeError {
                    message: format!("cannot index into type {}", ttarget.ty),
                    span: *span,
                });
            }
            let tidx = check_expr(index, scopes, fns)?;
            if tidx.ty != Ty::I64 {
                return Err(TypeError {
                    message: format!("list index must be int, found {}", tidx.ty),
                    span: tidx.span,
                });
            }
            Ok(TypedExpr {
                kind: TypedExprKind::Index {
                    target: Box::new(ttarget),
                    index: Box::new(tidx),
                    bounds_checked: true,
                },
                ty: Ty::I64,
                span: *span,
            })
        }
        HirExpr::MethodCall {
            target,
            method,
            args,
            span,
        } => {
            let ttarget = check_expr(target, scopes, fns)?;
            match (ttarget.ty, method.as_str()) {
                (Ty::ListInt, "len") if args.is_empty() => Ok(TypedExpr {
                    kind: TypedExprKind::MethodCall {
                        target: Box::new(ttarget),
                        method: method.clone(),
                        args: vec![],
                    },
                    ty: Ty::I64,
                    span: *span,
                }),
                (Ty::ListInt, "push") if args.len() == 1 => {
                    let targ = check_expr(&args[0], scopes, fns)?;
                    if targ.ty != Ty::I64 {
                        return Err(TypeError {
                            message: format!("push() expects int, found {}", targ.ty),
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
        HirExpr::Unary { op, expr, span } => {
            let inner = check_expr(expr, scopes, fns)?;
            let ty = match op {
                UnaryOp::Neg => {
                    if matches!(inner.ty, Ty::I64 | Ty::F64) {
                        inner.ty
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
            let tlhs = check_expr(lhs, scopes, fns)?;
            let trhs = check_expr(rhs, scopes, fns)?;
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
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                    if !matches!(tlhs.ty, Ty::I64 | Ty::F64) {
                        return Err(TypeError {
                            message: format!("arithmetic requires numeric type, found {}", tlhs.ty),
                            span: *span,
                        });
                    }
                    tlhs.ty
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
        HirExpr::Call { callee, args, span } => {
            let sig = fns.get(callee).ok_or_else(|| TypeError {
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
            for (arg, &expected_ty) in args.iter().zip(sig.params.iter()) {
                let targ = check_expr(arg, scopes, fns)?;
                if targ.ty != expected_ty {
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
}
