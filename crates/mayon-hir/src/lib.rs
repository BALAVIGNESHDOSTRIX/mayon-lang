//! High-level IR (HIR) lowering for Mayon.
//!
//! Desugars `for i in start..end`, `+=`/`-=`, and `elif` chains into
//! explicit `Let`, `While`, `If`, and `Assign` nodes.

use mayon_lexer::Span;
use mayon_parser::{
    AssignOp, BinOp, ConstDef, Contract, EnumDef, Expr, FnDef, Item, Ownership, Pattern, Program,
    Stmt, StructDef, TypeExpr, UnaryOp,
};

#[derive(Debug, Clone, PartialEq)]
pub struct HirConst {
    pub exported: bool,
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub value: HirExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HirEnumVariant {
    pub name: String,
    pub fields: Vec<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HirEnum {
    pub name: String,
    pub variants: Vec<HirEnumVariant>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HirMatchArm {
    pub pattern: Pattern,
    pub body: Vec<HirStmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HirStruct {
    pub name: String,
    pub fields: Vec<(String, TypeExpr)>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HirExternFn {
    pub name: String,
    pub params: Vec<(String, Ownership, TypeExpr, Span)>,
    pub ret_type: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HirProgram {
    pub imports: Vec<String>,
    pub consts: Vec<HirConst>,
    pub structs: Vec<HirStruct>,
    pub enums: Vec<HirEnum>,
    pub extern_fns: Vec<HirExternFn>,
    pub functions: Vec<HirFn>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HirContract {
    Requires(HirExpr, Span),
    Ensures(HirExpr, Span),
}

#[derive(Debug, Clone, PartialEq)]
pub struct HirFn {
    pub exported: bool,
    pub is_async: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub params: Vec<(String, Ownership, TypeExpr, Span)>,
    pub ret_type: Option<TypeExpr>,
    pub contracts: Vec<HirContract>,
    pub body: Vec<HirStmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HirStmt {
    Let {
        name: String,
        mutable: bool,
        ty: Option<TypeExpr>,
        value: HirExpr,
        span: Span,
    },
    Assign {
        target: String,
        value: HirExpr,
        span: Span,
    },
    FieldAssign {
        target: HirExpr,
        field: String,
        value: HirExpr,
        span: Span,
    },
    IndexAssign {
        target: HirExpr,
        index: HirExpr,
        value: HirExpr,
        span: Span,
    },
    Break(Option<String>, Span),
    Continue(Option<String>, Span),
    Return {
        value: Option<HirExpr>,
        span: Span,
    },
    If {
        cond: HirExpr,
        then_body: Vec<HirStmt>,
        else_body: Vec<HirStmt>,
        span: Span,
    },
    While {
        label: Option<String>,
        cond: HirExpr,
        body: Vec<HirStmt>,
        span: Span,
    },
    Match {
        scrutinee: HirExpr,
        arms: Vec<HirMatchArm>,
        span: Span,
    },
    ExprStmt {
        expr: HirExpr,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum HirExpr {
    Int(i64, Span),
    Float(f64, Span),
    Bool(bool, Span),
    Str(String, Span),
    NoneLit(Span),
    Var(String, Span),
    ListLit(Vec<HirExpr>, Span),
    DictLit(Vec<(HirExpr, HirExpr)>, Span),
    Index {
        target: Box<HirExpr>,
        index: Box<HirExpr>,
        span: Span,
    },
    MethodCall {
        target: Box<HirExpr>,
        method: String,
        args: Vec<HirExpr>,
        span: Span,
    },
    FieldAccess {
        target: Box<HirExpr>,
        field: String,
        span: Span,
    },
    Unary {
        op: UnaryOp,
        expr: Box<HirExpr>,
        span: Span,
    },
    Binary {
        op: BinOp,
        lhs: Box<HirExpr>,
        rhs: Box<HirExpr>,
        span: Span,
    },
    Call {
        callee: String,
        args: Vec<HirExpr>,
        span: Span,
    },
    Try {
        expr: Box<HirExpr>,
        span: Span,
    },
    Await {
        expr: Box<HirExpr>,
        span: Span,
    },
}

/// Lowers an AST [`Program`] into a desugared [`HirProgram`].
pub fn lower(program: &Program) -> HirProgram {
    let mut imports = Vec::new();
    let mut consts = Vec::new();
    let mut structs = Vec::new();
    let mut enums = Vec::new();
    let mut extern_fns = Vec::new();
    let mut functions = Vec::new();
    for item in &program.items {
        match item {
            Item::Import { module, .. } => imports.push(module.clone()),
            Item::Const(c) => consts.push(lower_const(c)),
            Item::Struct(s) => structs.push(lower_struct(s)),
            Item::Enum(e) => enums.push(lower_enum(e)),
            Item::Function(f) => functions.push(lower_fn(f)),
            Item::ExternFn {
                name,
                params,
                ret_type,
                span,
            } => {
                extern_fns.push(HirExternFn {
                    name: name.clone(),
                    params: params
                        .iter()
                        .map(|p| (p.name.clone(), p.ownership, p.ty.clone(), p.span))
                        .collect(),
                    ret_type: ret_type.clone(),
                    span: *span,
                });
            }
            Item::Impl {
                target, methods, ..
            } => {
                for m in methods {
                    let mut hf = lower_fn(m);
                    hf.name = format!("{}__{}", target, m.name);
                    functions.push(hf);
                }
            }
        }
    }
    HirProgram {
        imports,
        consts,
        structs,
        enums,
        extern_fns,
        functions,
    }
}

fn lower_const(c: &ConstDef) -> HirConst {
    HirConst {
        exported: c.exported,
        name: c.name.clone(),
        ty: c.ty.clone(),
        value: lower_expr(&c.value),
        span: c.span,
    }
}

fn lower_enum(e: &EnumDef) -> HirEnum {
    HirEnum {
        name: e.name.clone(),
        variants: e
            .variants
            .iter()
            .map(|v| HirEnumVariant {
                name: v.name.clone(),
                fields: v.fields.clone(),
                span: v.span,
            })
            .collect(),
        span: e.span,
    }
}

fn lower_struct(s: &StructDef) -> HirStruct {
    HirStruct {
        name: s.name.clone(),
        fields: s.fields.clone(),
        span: s.span,
    }
}

fn lower_fn(f: &FnDef) -> HirFn {
    HirFn {
        exported: f.exported,
        is_async: f.is_async,
        name: f.name.clone(),
        type_params: f.type_params.clone(),
        params: f
            .params
            .iter()
            .map(|p| (p.name.clone(), p.ownership, p.ty.clone(), p.span))
            .collect(),
        ret_type: f.ret_type.clone(),
        contracts: f
            .contracts
            .iter()
            .map(|c| match c {
                Contract::Requires(e, s) => HirContract::Requires(lower_expr(e), *s),
                Contract::Ensures(e, s) => HirContract::Ensures(lower_expr(e), *s),
            })
            .collect(),
        body: lower_block(&f.body),
        span: f.span,
    }
}

fn lower_block(stmts: &[Stmt]) -> Vec<HirStmt> {
    let mut out = Vec::new();
    for stmt in stmts {
        lower_stmt(stmt, &mut out);
    }
    out
}

fn lower_stmt(stmt: &Stmt, out: &mut Vec<HirStmt>) {
    match stmt {
        Stmt::Pass(_) => {}
        Stmt::Let {
            name,
            mutable,
            ty,
            value,
            span,
        } => {
            out.push(HirStmt::Let {
                name: name.clone(),
                mutable: *mutable,
                ty: ty.clone(),
                value: lower_expr(value),
                span: *span,
            });
        }
        Stmt::Assign {
            target,
            op,
            value,
            span,
        } => {
            let rhs = lower_expr(value);
            let final_val = match op {
                AssignOp::Eq => rhs,
                AssignOp::PlusEq => HirExpr::Binary {
                    op: BinOp::Add,
                    lhs: Box::new(HirExpr::Var(target.clone(), *span)),
                    rhs: Box::new(rhs),
                    span: *span,
                },
                AssignOp::MinusEq => HirExpr::Binary {
                    op: BinOp::Sub,
                    lhs: Box::new(HirExpr::Var(target.clone(), *span)),
                    rhs: Box::new(rhs),
                    span: *span,
                },
            };
            out.push(HirStmt::Assign {
                target: target.clone(),
                value: final_val,
                span: *span,
            });
        }
        Stmt::FieldAssign {
            target,
            field,
            op,
            value,
            span,
        } => {
            let ht = lower_expr(target);
            let rhs = lower_expr(value);
            let final_val = match op {
                AssignOp::Eq => rhs,
                AssignOp::PlusEq => HirExpr::Binary {
                    op: BinOp::Add,
                    lhs: Box::new(HirExpr::FieldAccess {
                        target: Box::new(ht.clone()),
                        field: field.clone(),
                        span: *span,
                    }),
                    rhs: Box::new(rhs),
                    span: *span,
                },
                AssignOp::MinusEq => HirExpr::Binary {
                    op: BinOp::Sub,
                    lhs: Box::new(HirExpr::FieldAccess {
                        target: Box::new(ht.clone()),
                        field: field.clone(),
                        span: *span,
                    }),
                    rhs: Box::new(rhs),
                    span: *span,
                },
            };
            out.push(HirStmt::FieldAssign {
                target: ht,
                field: field.clone(),
                value: final_val,
                span: *span,
            });
        }
        Stmt::IndexAssign {
            target,
            index,
            op,
            value,
            span,
        } => {
            let ht = lower_expr(target);
            let hi = lower_expr(index);
            let rhs = lower_expr(value);
            let final_val = match op {
                AssignOp::Eq => rhs,
                AssignOp::PlusEq => HirExpr::Binary {
                    op: BinOp::Add,
                    lhs: Box::new(HirExpr::Index {
                        target: Box::new(ht.clone()),
                        index: Box::new(hi.clone()),
                        span: *span,
                    }),
                    rhs: Box::new(rhs),
                    span: *span,
                },
                AssignOp::MinusEq => HirExpr::Binary {
                    op: BinOp::Sub,
                    lhs: Box::new(HirExpr::Index {
                        target: Box::new(ht.clone()),
                        index: Box::new(hi.clone()),
                        span: *span,
                    }),
                    rhs: Box::new(rhs),
                    span: *span,
                },
            };
            out.push(HirStmt::IndexAssign {
                target: ht,
                index: hi,
                value: final_val,
                span: *span,
            });
        }
        Stmt::Break(label, span) => out.push(HirStmt::Break(label.clone(), *span)),
        Stmt::Continue(label, span) => out.push(HirStmt::Continue(label.clone(), *span)),
        Stmt::Return { value, span } => {
            out.push(HirStmt::Return {
                value: value.as_ref().map(lower_expr),
                span: *span,
            });
        }
        Stmt::If {
            cond,
            then_body,
            elifs,
            else_body,
            span,
        } => {
            let mut cur_else = else_body.as_deref().map(lower_block).unwrap_or_default();
            for (econd, ebody) in elifs.iter().rev() {
                cur_else = vec![HirStmt::If {
                    cond: lower_expr(econd),
                    then_body: lower_block(ebody),
                    else_body: cur_else,
                    span: *span,
                }];
            }
            out.push(HirStmt::If {
                cond: lower_expr(cond),
                then_body: lower_block(then_body),
                else_body: cur_else,
                span: *span,
            });
        }
        Stmt::While {
            label,
            cond,
            body,
            span,
        } => {
            out.push(HirStmt::While {
                label: label.clone(),
                cond: lower_expr(cond),
                body: lower_block(body),
                span: *span,
            });
        }
        Stmt::ForRange {
            label,
            var,
            start,
            end,
            body,
            span,
        } => {
            out.push(HirStmt::Let {
                name: var.clone(),
                mutable: true,
                ty: None,
                value: lower_expr(start),
                span: *span,
            });
            let mut loop_body = lower_block(body);
            replace_for_continue(&mut loop_body, var, label.as_deref(), *span, false);
            loop_body.push(HirStmt::Assign {
                target: var.clone(),
                value: HirExpr::Binary {
                    op: BinOp::Add,
                    lhs: Box::new(HirExpr::Var(var.clone(), *span)),
                    rhs: Box::new(HirExpr::Int(1, *span)),
                    span: *span,
                },
                span: *span,
            });
            out.push(HirStmt::While {
                label: label.clone(),
                cond: HirExpr::Binary {
                    op: BinOp::Lt,
                    lhs: Box::new(HirExpr::Var(var.clone(), *span)),
                    rhs: Box::new(lower_expr(end)),
                    span: *span,
                },
                body: loop_body,
                span: *span,
            });
        }
        Stmt::Match {
            scrutinee,
            arms,
            span,
        } => {
            out.push(HirStmt::Match {
                scrutinee: lower_expr(scrutinee),
                arms: arms
                    .iter()
                    .map(|a| HirMatchArm {
                        pattern: a.pattern.clone(),
                        body: lower_block(&a.body),
                        span: a.span,
                    })
                    .collect(),
                span: *span,
            });
        }
        Stmt::ExprStmt { expr, span } => {
            out.push(HirStmt::ExprStmt {
                expr: lower_expr(expr),
                span: *span,
            });
        }
    }
}

fn lower_expr(expr: &Expr) -> HirExpr {
    match expr {
        Expr::Int(v, s) => HirExpr::Int(*v, *s),
        Expr::Float(v, s) => HirExpr::Float(*v, *s),
        Expr::Bool(v, s) => HirExpr::Bool(*v, *s),
        Expr::Str(v, s) => HirExpr::Str(v.clone(), *s),
        Expr::NoneLit(s) => HirExpr::NoneLit(*s),
        Expr::Var(v, s) => HirExpr::Var(v.clone(), *s),
        Expr::ListLit(elems, s) => HirExpr::ListLit(elems.iter().map(lower_expr).collect(), *s),
        Expr::DictLit(entries, s) => HirExpr::DictLit(
            entries
                .iter()
                .map(|(k, v)| (lower_expr(k), lower_expr(v)))
                .collect(),
            *s,
        ),
        Expr::Index {
            target,
            index,
            span,
        } => HirExpr::Index {
            target: Box::new(lower_expr(target)),
            index: Box::new(lower_expr(index)),
            span: *span,
        },
        Expr::MethodCall {
            target,
            method,
            args,
            span,
        } => HirExpr::MethodCall {
            target: Box::new(lower_expr(target)),
            method: method.clone(),
            args: args.iter().map(lower_expr).collect(),
            span: *span,
        },
        Expr::FieldAccess {
            target,
            field,
            span,
        } => HirExpr::FieldAccess {
            target: Box::new(lower_expr(target)),
            field: field.clone(),
            span: *span,
        },
        Expr::Unary { op, expr, span } => HirExpr::Unary {
            op: *op,
            expr: Box::new(lower_expr(expr)),
            span: *span,
        },
        Expr::Binary { op, lhs, rhs, span } => HirExpr::Binary {
            op: *op,
            lhs: Box::new(lower_expr(lhs)),
            rhs: Box::new(lower_expr(rhs)),
            span: *span,
        },
        Expr::Call { callee, args, span } => HirExpr::Call {
            callee: callee.clone(),
            args: args.iter().map(lower_expr).collect(),
            span: *span,
        },
        Expr::Try { expr, span } => HirExpr::Try {
            expr: Box::new(lower_expr(expr)),
            span: *span,
        },
        Expr::Await { expr, span } => HirExpr::Await {
            expr: Box::new(lower_expr(expr)),
            span: *span,
        },
    }
}

fn replace_for_continue(
    stmts: &mut Vec<HirStmt>,
    var: &str,
    for_label: Option<&str>,
    span: Span,
    in_nested_loop: bool,
) {
    let mut i = 0;
    while i < stmts.len() {
        match &mut stmts[i] {
            HirStmt::Continue(lbl, _) => {
                let matches = match (lbl.as_deref(), for_label) {
                    (None, _) => !in_nested_loop,
                    (Some(l), Some(fl)) => l == fl,
                    (Some(_), None) => false,
                };
                if matches {
                    let inc = HirStmt::Assign {
                        target: var.to_string(),
                        value: HirExpr::Binary {
                            op: BinOp::Add,
                            lhs: Box::new(HirExpr::Var(var.to_string(), span)),
                            rhs: Box::new(HirExpr::Int(1, span)),
                            span,
                        },
                        span,
                    };
                    stmts.insert(i, inc);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            HirStmt::If {
                then_body,
                else_body,
                ..
            } => {
                replace_for_continue(then_body, var, for_label, span, in_nested_loop);
                replace_for_continue(else_body, var, for_label, span, in_nested_loop);
                i += 1;
            }
            HirStmt::Match { arms, .. } => {
                for arm in arms {
                    replace_for_continue(&mut arm.body, var, for_label, span, in_nested_loop);
                }
                i += 1;
            }
            HirStmt::While { body, .. } => {
                if for_label.is_some() {
                    replace_for_continue(body, var, for_label, span, true);
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mayon_lexer::tokenize;
    use mayon_parser::parse;

    #[test]
    fn test_hir_desugars_for_elif_and_compound_assign() {
        let src = "\
import math

def test(n: int) -> int:
    let mut acc = 0
    if n < 0:
        return -1
    elif n == 0:
        return 0
    else:
        for i in 0..n:
            if i == 2:
                continue
            acc += i
    return acc
";
        let tokens = tokenize(src).unwrap();
        let ast = parse(&tokens).unwrap();
        let hir = lower(&ast);

        assert_eq!(hir.imports, vec!["math".to_string()]);
        assert_eq!(hir.functions.len(), 1);
        let body = &hir.functions[0].body;
        assert!(matches!(body[1], HirStmt::If { .. }));
        if let HirStmt::If { else_body, .. } = &body[1] {
            // elif desugars into nested If inside else_body
            assert!(matches!(else_body[0], HirStmt::If { .. }));
            if let HirStmt::If {
                else_body: loop_branch,
                ..
            } = &else_body[0]
            {
                // for-range desugars into Let + While
                assert!(matches!(loop_branch[0], HirStmt::Let { .. }));
                assert!(matches!(loop_branch[1], HirStmt::While { .. }));
            }
        }
    }
}
