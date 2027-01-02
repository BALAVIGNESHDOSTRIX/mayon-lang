//! Abstract Syntax Tree definitions for Mayon.

use mayon_lexer::Span;

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Import { module: String, span: Span },
    Const(ConstDef),
    Function(FnDef),
    Struct(StructDef),
    Enum(EnumDef),
    Impl {
        target: String,
        methods: Vec<FnDef>,
        span: Span,
    },
    ExternFn {
        name: String,
        params: Vec<Param>,
        ret_type: Option<TypeExpr>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstDef {
    pub exported: bool,
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumVariantDef {
    pub name: String,
    pub fields: Vec<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<EnumVariantDef>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ownership {
    Default,
    Own,
    Ref,
    MutRef,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Contract {
    Requires(Expr, Span),
    Ensures(Expr, Span),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnDef {
    pub exported: bool,
    pub is_async: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub params: Vec<Param>,
    pub ret_type: Option<TypeExpr>,
    pub contracts: Vec<Contract>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub ownership: Ownership,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructDef {
    pub name: String,
    pub fields: Vec<(String, TypeExpr)>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeExpr {
    pub name: String,
    pub args: Vec<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Eq,
    PlusEq,
    MinusEq,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pattern {
    Wildcard(Span),
    Int(i64, Span),
    Bool(bool, Span),
    Str(String, Span),
    Variant {
        enum_name: Option<String>,
        variant: String,
        bindings: Vec<String>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Let {
        name: String,
        mutable: bool,
        ty: Option<TypeExpr>,
        value: Expr,
        span: Span,
    },
    Assign {
        target: String,
        op: AssignOp,
        value: Expr,
        span: Span,
    },
    FieldAssign {
        target: Expr,
        field: String,
        op: AssignOp,
        value: Expr,
        span: Span,
    },
    IndexAssign {
        target: Expr,
        index: Expr,
        op: AssignOp,
        value: Expr,
        span: Span,
    },
    Break(Option<String>, Span),
    Continue(Option<String>, Span),
    Return {
        value: Option<Expr>,
        span: Span,
    },
    If {
        cond: Expr,
        then_body: Vec<Stmt>,
        elifs: Vec<(Expr, Vec<Stmt>)>,
        else_body: Option<Vec<Stmt>>,
        span: Span,
    },
    While {
        label: Option<String>,
        cond: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    ForRange {
        label: Option<String>,
        var: String,
        start: Expr,
        end: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    Match {
        scrutinee: Expr,
        arms: Vec<MatchArm>,
        span: Span,
    },
    ExprStmt {
        expr: Expr,
        span: Span,
    },
    Pass(Span),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Int(i64, Span),
    Float(f64, Span),
    Bool(bool, Span),
    Str(String, Span),
    NoneLit(Span),
    Var(String, Span),
    ListLit(Vec<Expr>, Span),
    DictLit(Vec<(Expr, Expr)>, Span),
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
        span: Span,
    },
    MethodCall {
        target: Box<Expr>,
        method: String,
        args: Vec<Expr>,
        span: Span,
    },
    FieldAccess {
        target: Box<Expr>,
        field: String,
        span: Span,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
        span: Span,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
        span: Span,
    },
    Call {
        callee: String,
        args: Vec<Expr>,
        span: Span,
    },
    Try {
        expr: Box<Expr>,
        span: Span,
    },
    Await {
        expr: Box<Expr>,
        span: Span,
    },
}

impl Expr {
    pub fn span(&self) -> Span {
        match self {
            Expr::Int(_, s)
            | Expr::Float(_, s)
            | Expr::Bool(_, s)
            | Expr::Str(_, s)
            | Expr::NoneLit(s)
            | Expr::Var(_, s)
            | Expr::ListLit(_, s)
            | Expr::DictLit(_, s) => *s,
            Expr::Index { span, .. }
            | Expr::MethodCall { span, .. }
            | Expr::FieldAccess { span, .. }
            | Expr::Unary { span, .. }
            | Expr::Binary { span, .. }
            | Expr::Call { span, .. }
            | Expr::Try { span, .. }
            | Expr::Await { span, .. } => *span,
        }
    }
}
