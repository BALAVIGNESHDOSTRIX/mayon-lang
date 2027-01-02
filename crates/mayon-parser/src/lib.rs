//! Recursive-descent + Pratt parser for Mayon.

pub mod ast;

use std::fmt;
pub use ast::*;
use mayon_lexer::{Span, Token, TokenKind};

/// Error returned when parsing fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub span: Span,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "parse error at {}:{}: {}",
            self.span.line, self.span.col, self.message
        )
    }
}

impl std::error::Error for ParseError {}

/// Parses a slice of [`Token`]s into a [`Program`] AST.
pub fn parse(tokens: &[Token]) -> Result<Program, ParseError> {
    Parser::new(tokens).parse_program()
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(tokens: &'a [Token]) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("tokens non-empty"))
    }

    fn peek_kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    fn advance(&mut self) -> &Token {
        let tok = &self.tokens[self.pos];
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn expect(&mut self, expected: &TokenKind, msg: &str) -> Result<Span, ParseError> {
        if self.peek_kind() == expected {
            Ok(self.advance().span)
        } else {
            Err(ParseError {
                message: format!("{}, found {:?}", msg, self.peek_kind()),
                span: self.peek().span,
            })
        }
    }

    fn expect_ident(&mut self, msg: &str) -> Result<(String, Span), ParseError> {
        let tok = self.peek().clone();
        if let TokenKind::Ident(name) = tok.kind {
            self.advance();
            Ok((name, tok.span))
        } else {
            Err(ParseError {
                message: format!("{}, found {:?}", msg, tok.kind),
                span: tok.span,
            })
        }
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek_kind(), TokenKind::Newline) {
            self.advance();
        }
    }

    fn parse_program(&mut self) -> Result<Program, ParseError> {
        let mut items = Vec::new();
        self.skip_newlines();
        while !matches!(self.peek_kind(), TokenKind::Eof) {
            if matches!(self.peek_kind(), TokenKind::Import) {
                let start = self.advance().span;
                let (module, _) = self.expect_ident("expected module name after `import`")?;
                self.expect_stmt_end()?;
                items.push(Item::Import { module, span: start });
                self.skip_newlines();
                continue;
            }
            let exported = if matches!(self.peek_kind(), TokenKind::Export) {
                self.advance();
                true
            } else {
                false
            };
            match self.peek_kind() {
                TokenKind::Const => items.push(Item::Const(self.parse_const_def(exported)?)),
                TokenKind::Async => {
                    self.advance();
                    items.push(Item::Function(self.parse_fn_def(exported, true)?));
                }
                TokenKind::Def => items.push(Item::Function(self.parse_fn_def(exported, false)?)),
                TokenKind::Struct => items.push(Item::Struct(self.parse_struct_def()?)),
                TokenKind::Enum => items.push(Item::Enum(self.parse_enum_def()?)),
                TokenKind::Impl if !exported => items.push(self.parse_impl_block()?),
                TokenKind::Extern if !exported => items.push(self.parse_extern_fn()?),
                other => {
                    return Err(ParseError {
                        message: format!(
                            "expected top-level `const`, `def`, `struct`, `enum`, `impl`, or `extern`, found {:?}",
                            other
                        ),
                        span: self.peek().span,
                    });
                }
            }
            self.skip_newlines();
        }
        Ok(Program { items })
    }

    fn parse_fn_def(&mut self, exported: bool, is_async: bool) -> Result<FnDef, ParseError> {
        let start = self.expect(&TokenKind::Def, "expected `def`")?;
        let (name, _) = self.expect_ident("expected function name")?;
        let mut type_params = Vec::new();
        if matches!(self.peek_kind(), TokenKind::LBracket) {
            self.advance();
            if !matches!(self.peek_kind(), TokenKind::RBracket) {
                loop {
                    let (tp, _) = self.expect_ident("expected type parameter name")?;
                    type_params.push(tp);
                    if matches!(self.peek_kind(), TokenKind::Comma) {
                        self.advance();
                        if matches!(self.peek_kind(), TokenKind::RBracket) {
                            break;
                        }
                    } else {
                        break;
                    }
                }
            }
            self.expect(&TokenKind::RBracket, "expected `]` after type parameters")?;
        }
        self.expect(&TokenKind::LParen, "expected `(`")?;

        let mut params = Vec::new();
        if !matches!(self.peek_kind(), TokenKind::RParen) {
            loop {
                let (pname, pspan) = self.expect_ident("expected parameter name")?;
                self.expect(&TokenKind::Colon, "expected `:` after parameter name")?;
                let ownership = match self.peek_kind() {
                    TokenKind::Own => {
                        self.advance();
                        Ownership::Own
                    }
                    TokenKind::Ref => {
                        self.advance();
                        Ownership::Ref
                    }
                    TokenKind::Mut => {
                        self.advance();
                        self.expect(&TokenKind::Ref, "expected `ref` after `mut`")?;
                        Ownership::MutRef
                    }
                    _ => Ownership::Default,
                };
                let ty = self.parse_type_expr()?;
                params.push(Param {
                    name: pname,
                    ownership,
                    ty,
                    span: pspan,
                });
                if matches!(self.peek_kind(), TokenKind::Comma) {
                    self.advance();
                    if matches!(self.peek_kind(), TokenKind::RParen) {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen, "expected `)`")?;

        let ret_type = if matches!(self.peek_kind(), TokenKind::Arrow) {
            self.advance();
            Some(self.parse_type_expr()?)
        } else {
            None
        };

        self.expect(&TokenKind::Colon, "expected `:` before function body")?;
        let (contracts, body) = self.parse_fn_block()?;

        Ok(FnDef {
            exported,
            is_async,
            name,
            type_params,
            params,
            ret_type,
            contracts,
            body,
            span: start,
        })
    }

    fn parse_fn_block(&mut self) -> Result<(Vec<Contract>, Vec<Stmt>), ParseError> {
        self.expect(&TokenKind::Newline, "expected newline before block")?;
        self.expect(&TokenKind::Indent, "expected indented block")?;
        let mut contracts = Vec::new();
        let mut stmts = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            self.skip_newlines();
            if matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
                break;
            }
            if stmts.is_empty()
                && matches!(self.peek_kind(), TokenKind::Requires | TokenKind::Ensures)
            {
                let span = self.peek().span;
                let is_req = matches!(self.advance().kind, TokenKind::Requires);
                let expr = self.parse_expr(0)?;
                self.expect_stmt_end()?;
                if is_req {
                    contracts.push(Contract::Requires(expr, span));
                } else {
                    contracts.push(Contract::Ensures(expr, span));
                }
            } else {
                stmts.push(self.parse_stmt()?);
            }
        }
        self.expect(&TokenKind::Dedent, "expected dedent at end of block")?;
        Ok((contracts, stmts))
    }

    fn parse_struct_def(&mut self) -> Result<StructDef, ParseError> {
        let start = self.expect(&TokenKind::Struct, "expected `struct`")?;
        let (name, _) = self.expect_ident("expected struct name")?;
        self.expect(&TokenKind::Colon, "expected `:` before struct fields")?;
        self.expect(&TokenKind::Newline, "expected newline after `:`")?;
        self.expect(&TokenKind::Indent, "expected indented struct body")?;

        let mut fields = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            self.skip_newlines();
            if matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
                break;
            }
            let (fname, _) = self.expect_ident("expected field name")?;
            self.expect(&TokenKind::Colon, "expected `:` after field name")?;
            let ty = self.parse_type_expr()?;
            fields.push((fname, ty));
            if matches!(self.peek_kind(), TokenKind::Newline) {
                self.advance();
            }
        }
        self.expect(&TokenKind::Dedent, "expected dedent after struct body")?;

        Ok(StructDef {
            name,
            fields,
            span: start,
        })
    }

    fn parse_const_def(&mut self, exported: bool) -> Result<ConstDef, ParseError> {
        let start = self.expect(&TokenKind::Const, "expected `const`")?;
        let (name, _) = self.expect_ident("expected constant name")?;
        let ty = if matches!(self.peek_kind(), TokenKind::Colon) {
            self.advance();
            Some(self.parse_type_expr()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "expected `=` in constant definition")?;
        let value = self.parse_expr(0)?;
        self.expect_stmt_end()?;
        Ok(ConstDef {
            exported,
            name,
            ty,
            value,
            span: start,
        })
    }

    fn parse_enum_def(&mut self) -> Result<EnumDef, ParseError> {
        let start = self.expect(&TokenKind::Enum, "expected `enum`")?;
        let (name, _) = self.expect_ident("expected enum name")?;
        self.expect(&TokenKind::Colon, "expected `:` before enum variants")?;
        self.expect(&TokenKind::Newline, "expected newline after `:`")?;
        self.expect(&TokenKind::Indent, "expected indented enum body")?;

        let mut variants = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            self.skip_newlines();
            if matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
                break;
            }
            let (vname, vspan) = self.expect_ident("expected enum variant name")?;
            let mut fields = Vec::new();
            if matches!(self.peek_kind(), TokenKind::LParen) {
                self.advance();
                if !matches!(self.peek_kind(), TokenKind::RParen) {
                    loop {
                        fields.push(self.parse_type_expr()?);
                        if matches!(self.peek_kind(), TokenKind::Comma) {
                            self.advance();
                            if matches!(self.peek_kind(), TokenKind::RParen) {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RParen, "expected `)` after variant fields")?;
            }
            self.expect_stmt_end()?;
            variants.push(EnumVariantDef {
                name: vname,
                fields,
                span: vspan,
            });
        }
        self.expect(&TokenKind::Dedent, "expected dedent after enum body")?;

        Ok(EnumDef {
            name,
            variants,
            span: start,
        })
    }

    fn parse_impl_block(&mut self) -> Result<Item, ParseError> {
        let start = self.expect(&TokenKind::Impl, "expected `impl`")?;
        let (target, _) = self.expect_ident("expected struct name after `impl`")?;
        self.expect(&TokenKind::Colon, "expected `:` after impl target")?;
        self.expect(&TokenKind::Newline, "expected newline after `:`")?;
        self.expect(&TokenKind::Indent, "expected indented impl body")?;

        let mut methods = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            self.skip_newlines();
            if matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
                break;
            }
            methods.push(self.parse_fn_def(false, false)?);
        }
        self.expect(&TokenKind::Dedent, "expected dedent after impl body")?;
        Ok(Item::Impl {
            target,
            methods,
            span: start,
        })
    }

    fn parse_extern_fn(&mut self) -> Result<Item, ParseError> {
        let start = self.expect(&TokenKind::Extern, "expected `extern`")?;
        self.expect(&TokenKind::Def, "expected `def` after `extern`")?;
        let (name, _) = self.expect_ident("expected extern function name")?;
        self.expect(&TokenKind::LParen, "expected `(`")?;

        let mut params = Vec::new();
        if !matches!(self.peek_kind(), TokenKind::RParen) {
            loop {
                let (pname, pspan) = self.expect_ident("expected parameter name")?;
                self.expect(&TokenKind::Colon, "expected `:` after parameter name")?;
                let ownership = match self.peek_kind() {
                    TokenKind::Own => {
                        self.advance();
                        Ownership::Own
                    }
                    TokenKind::Ref => {
                        self.advance();
                        Ownership::Ref
                    }
                    TokenKind::Mut => {
                        self.advance();
                        self.expect(&TokenKind::Ref, "expected `ref` after `mut`")?;
                        Ownership::MutRef
                    }
                    _ => Ownership::Default,
                };
                let ty = self.parse_type_expr()?;
                params.push(Param {
                    name: pname,
                    ownership,
                    ty,
                    span: pspan,
                });
                if matches!(self.peek_kind(), TokenKind::Comma) {
                    self.advance();
                    if matches!(self.peek_kind(), TokenKind::RParen) {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen, "expected `)`")?;

        let ret_type = if matches!(self.peek_kind(), TokenKind::Arrow) {
            self.advance();
            Some(self.parse_type_expr()?)
        } else {
            None
        };
        self.expect_stmt_end()?;

        Ok(Item::ExternFn {
            name,
            params,
            ret_type,
            span: start,
        })
    }

    fn parse_type_expr(&mut self) -> Result<TypeExpr, ParseError> {
        let (name, span) = if matches!(self.peek_kind(), TokenKind::None) {
            let s = self.advance().span;
            ("None".to_string(), s)
        } else {
            self.expect_ident("expected type name")?
        };
        let mut args = Vec::new();
        if matches!(self.peek_kind(), TokenKind::LBracket) {
            self.advance();
            if !matches!(self.peek_kind(), TokenKind::RBracket) {
                loop {
                    args.push(self.parse_type_expr()?);
                    if matches!(self.peek_kind(), TokenKind::Comma) {
                        self.advance();
                    } else {
                        break;
                    }
                }
            }
            self.expect(&TokenKind::RBracket, "expected `]`")?;
        }
        Ok(TypeExpr { name, args, span })
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, ParseError> {
        self.expect(&TokenKind::Newline, "expected newline before block")?;
        self.expect(&TokenKind::Indent, "expected indented block")?;
        let mut stmts = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            self.skip_newlines();
            if matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
                break;
            }
            stmts.push(self.parse_stmt()?);
        }
        self.expect(&TokenKind::Dedent, "expected dedent at end of block")?;
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ParseError> {
        let span = self.peek().span;
        match self.peek_kind() {
            TokenKind::Let => self.parse_let(),
            TokenKind::Return => self.parse_return(),
            TokenKind::If => self.parse_if(),
            TokenKind::While => self.parse_while(None),
            TokenKind::For => self.parse_for_range(None),
            TokenKind::Match => self.parse_match_stmt(),
            TokenKind::Ident(lbl)
                if matches!(
                    self.tokens.get(self.pos + 1).map(|t| &t.kind),
                    Some(TokenKind::Colon)
                ) && matches!(
                    self.tokens.get(self.pos + 2).map(|t| &t.kind),
                    Some(TokenKind::For) | Some(TokenKind::While)
                ) =>
            {
                let label = Some(lbl.clone());
                self.advance(); // Ident
                self.advance(); // Colon
                match self.peek_kind() {
                    TokenKind::While => self.parse_while(label),
                    TokenKind::For => self.parse_for_range(label),
                    _ => unreachable!(),
                }
            }
            TokenKind::Break => {
                self.advance();
                let label = if let TokenKind::Ident(lbl) = self.peek_kind() {
                    let s = lbl.clone();
                    self.advance();
                    Some(s)
                } else {
                    None
                };
                self.expect_stmt_end()?;
                Ok(Stmt::Break(label, span))
            }
            TokenKind::Continue => {
                self.advance();
                let label = if let TokenKind::Ident(lbl) = self.peek_kind() {
                    let s = lbl.clone();
                    self.advance();
                    Some(s)
                } else {
                    None
                };
                self.expect_stmt_end()?;
                Ok(Stmt::Continue(label, span))
            }
            TokenKind::Pass => {
                self.advance();
                self.expect_stmt_end()?;
                Ok(Stmt::Pass(span))
            }
            _ => {
                let lhs = self.parse_expr(0)?;
                if matches!(
                    self.peek_kind(),
                    TokenKind::Eq | TokenKind::PlusEq | TokenKind::MinusEq
                ) {
                    let op = match self.advance().kind {
                        TokenKind::Eq => AssignOp::Eq,
                        TokenKind::PlusEq => AssignOp::PlusEq,
                        TokenKind::MinusEq => AssignOp::MinusEq,
                        _ => unreachable!(),
                    };
                    let value = self.parse_expr(0)?;
                    self.expect_stmt_end()?;
                    match lhs {
                        Expr::Var(target, _) => Ok(Stmt::Assign {
                            target,
                            op,
                            value,
                            span,
                        }),
                        Expr::FieldAccess { target, field, .. } => Ok(Stmt::FieldAssign {
                            target: *target,
                            field,
                            op,
                            value,
                            span,
                        }),
                        Expr::Index { target, index, .. } => Ok(Stmt::IndexAssign {
                            target: *target,
                            index: *index,
                            op,
                            value,
                            span,
                        }),
                        _ => Err(ParseError {
                            message: "invalid assignment target".to_string(),
                            span,
                        }),
                    }
                } else {
                    self.expect_stmt_end()?;
                    Ok(Stmt::ExprStmt { expr: lhs, span })
                }
            }
        }
    }

    fn expect_stmt_end(&mut self) -> Result<(), ParseError> {
        if matches!(
            self.peek_kind(),
            TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
        ) {
            if matches!(self.peek_kind(), TokenKind::Newline) {
                self.advance();
            }
            Ok(())
        } else {
            Err(ParseError {
                message: format!("expected end of line, found {:?}", self.peek_kind()),
                span: self.peek().span,
            })
        }
    }

    fn parse_let(&mut self) -> Result<Stmt, ParseError> {
        let span = self.expect(&TokenKind::Let, "expected `let`")?;
        let mutable = if matches!(self.peek_kind(), TokenKind::Mut) {
            self.advance();
            true
        } else {
            false
        };
        let (name, _) = self.expect_ident("expected variable name")?;
        let ty = if matches!(self.peek_kind(), TokenKind::Colon) {
            self.advance();
            Some(self.parse_type_expr()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "expected `=` in let binding")?;
        let value = self.parse_expr(0)?;
        self.expect_stmt_end()?;
        Ok(Stmt::Let {
            name,
            mutable,
            ty,
            value,
            span,
        })
    }

    fn parse_match_stmt(&mut self) -> Result<Stmt, ParseError> {
        let span = self.expect(&TokenKind::Match, "expected `match`")?;
        let scrutinee = self.parse_expr(0)?;
        self.expect(&TokenKind::Colon, "expected `:` after match expression")?;
        self.expect(&TokenKind::Newline, "expected newline after `:`")?;
        self.expect(&TokenKind::Indent, "expected indented match arms")?;

        let mut arms = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            self.skip_newlines();
            if matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
                break;
            }
            let arm_span = self.expect(&TokenKind::Case, "expected `case` in match block")?;
            let pattern = self.parse_pattern()?;
            self.expect(&TokenKind::Colon, "expected `:` after case pattern")?;
            let body = self.parse_block()?;
            arms.push(MatchArm {
                pattern,
                body,
                span: arm_span,
            });
        }
        self.expect(&TokenKind::Dedent, "expected dedent at end of match block")?;

        Ok(Stmt::Match {
            scrutinee,
            arms,
            span,
        })
    }

    fn parse_pattern(&mut self) -> Result<Pattern, ParseError> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::None => {
                self.advance();
                Ok(Pattern::Variant {
                    enum_name: None,
                    variant: "None".to_string(),
                    bindings: Vec::new(),
                    span: tok.span,
                })
            }
            TokenKind::True => {
                self.advance();
                Ok(Pattern::Bool(true, tok.span))
            }
            TokenKind::False => {
                self.advance();
                Ok(Pattern::Bool(false, tok.span))
            }
            TokenKind::IntLit(v) => {
                self.advance();
                Ok(Pattern::Int(v, tok.span))
            }
            TokenKind::Minus => {
                self.advance();
                let next = self.peek().clone();
                if let TokenKind::IntLit(v) = next.kind {
                    self.advance();
                    Ok(Pattern::Int(-v, tok.span))
                } else {
                    Err(ParseError {
                        message: format!("expected integer literal after `-` in pattern, found {:?}", next.kind),
                        span: next.span,
                    })
                }
            }
            TokenKind::StrLit(s) => {
                self.advance();
                Ok(Pattern::Str(s, tok.span))
            }
            TokenKind::Ident(name) => {
                self.advance();
                if name == "_" {
                    return Ok(Pattern::Wildcard(tok.span));
                }
                let (enum_name, variant) = if matches!(self.peek_kind(), TokenKind::Dot) {
                    self.advance();
                    let (vname, _) = self.expect_ident("expected variant name after `.`")?;
                    (Some(name), vname)
                } else {
                    (None, name)
                };
                let mut bindings = Vec::new();
                if matches!(self.peek_kind(), TokenKind::LParen) {
                    self.advance();
                    if !matches!(self.peek_kind(), TokenKind::RParen) {
                        loop {
                            let (bname, _) = self.expect_ident("expected binding name or `_`")?;
                            bindings.push(bname);
                            if matches!(self.peek_kind(), TokenKind::Comma) {
                                self.advance();
                                if matches!(self.peek_kind(), TokenKind::RParen) {
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect(&TokenKind::RParen, "expected `)` after variant bindings")?;
                }
                Ok(Pattern::Variant {
                    enum_name,
                    variant,
                    bindings,
                    span: tok.span,
                })
            }
            other => Err(ParseError {
                message: format!("unexpected token in pattern: {:?}", other),
                span: tok.span,
            }),
        }
    }

    fn parse_return(&mut self) -> Result<Stmt, ParseError> {
        let span = self.expect(&TokenKind::Return, "expected `return`")?;
        let value = if matches!(
            self.peek_kind(),
            TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
        ) {
            None
        } else {
            Some(self.parse_expr(0)?)
        };
        self.expect_stmt_end()?;
        Ok(Stmt::Return { value, span })
    }

    fn parse_if(&mut self) -> Result<Stmt, ParseError> {
        let span = self.expect(&TokenKind::If, "expected `if`")?;
        let cond = self.parse_expr(0)?;
        self.expect(&TokenKind::Colon, "expected `:` after if condition")?;
        let then_body = self.parse_block()?;

        let mut elifs = Vec::new();
        while matches!(self.peek_kind(), TokenKind::Elif) {
            self.advance();
            let econd = self.parse_expr(0)?;
            self.expect(&TokenKind::Colon, "expected `:` after elif condition")?;
            let ebody = self.parse_block()?;
            elifs.push((econd, ebody));
        }

        let else_body = if matches!(self.peek_kind(), TokenKind::Else) {
            self.advance();
            self.expect(&TokenKind::Colon, "expected `:` after else")?;
            Some(self.parse_block()?)
        } else {
            None
        };

        Ok(Stmt::If {
            cond,
            then_body,
            elifs,
            else_body,
            span,
        })
    }

    fn parse_while(&mut self, label: Option<String>) -> Result<Stmt, ParseError> {
        let span = self.expect(&TokenKind::While, "expected `while`")?;
        let cond = self.parse_expr(0)?;
        self.expect(&TokenKind::Colon, "expected `:` after while condition")?;
        let body = self.parse_block()?;
        Ok(Stmt::While {
            label,
            cond,
            body,
            span,
        })
    }

    fn parse_for_range(&mut self, label: Option<String>) -> Result<Stmt, ParseError> {
        let span = self.expect(&TokenKind::For, "expected `for`")?;
        let (var, _) = self.expect_ident("expected loop variable")?;

        if matches!(self.peek_kind(), TokenKind::Comma) {
            self.advance();
            let (val_var, val_span) = self.expect_ident("expected value variable after `,`")?;
            self.expect(&TokenKind::In, "expected `in`")?;
            let iter_expr = self.parse_expr(0)?;
            let collection = match iter_expr {
                Expr::Call {
                    callee,
                    mut args,
                    ..
                } if callee == "enumerate" && args.len() == 1 => args.pop().unwrap(),
                _ => {
                    return Err(ParseError {
                        message: "expected `enumerate(<collection>)` for two-variable `for` loop"
                            .to_string(),
                        span,
                    })
                }
            };
            self.expect(&TokenKind::Colon, "expected `:` after enumerate")?;
            let mut body = self.parse_block()?;
            let bind_val = Stmt::Let {
                name: val_var,
                mutable: false,
                ty: None,
                value: Expr::Index {
                    target: Box::new(collection.clone()),
                    index: Box::new(Expr::Var(var.clone(), val_span)),
                    span: val_span,
                },
                span: val_span,
            };
            body.insert(0, bind_val);
            let start = Expr::Int(0, span);
            let end = Expr::MethodCall {
                target: Box::new(collection),
                method: "len".to_string(),
                args: Vec::new(),
                span,
            };
            return Ok(Stmt::ForRange {
                label,
                var,
                start,
                end,
                body,
                span,
            });
        }

        self.expect(&TokenKind::In, "expected `in`")?;
        let first_expr = self.parse_expr(0)?;
        let (start, end) = if matches!(self.peek_kind(), TokenKind::DotDot) {
            self.advance();
            let end = self.parse_expr(0)?;
            (first_expr, end)
        } else {
            match first_expr {
                Expr::Call {
                    callee,
                    mut args,
                    ..
                } if callee == "range" && args.len() == 1 => {
                    (Expr::Int(0, span), args.pop().unwrap())
                }
                Expr::Call {
                    callee,
                    mut args,
                    ..
                } if callee == "range" && args.len() == 2 => {
                    let end = args.pop().unwrap();
                    let start = args.pop().unwrap();
                    (start, end)
                }
                collection => {
                    self.expect(&TokenKind::Colon, "expected `:` after for-each collection")?;
                    let mut body = self.parse_block()?;
                    let idx_var = format!("__mayon_idx_{}", span.start);
                    let bind_val = Stmt::Let {
                        name: var,
                        mutable: false,
                        ty: None,
                        value: Expr::Index {
                            target: Box::new(collection.clone()),
                            index: Box::new(Expr::Var(idx_var.clone(), span)),
                            span,
                        },
                        span,
                    };
                    body.insert(0, bind_val);
                    return Ok(Stmt::ForRange {
                        label,
                        var: idx_var,
                        start: Expr::Int(0, span),
                        end: Expr::MethodCall {
                            target: Box::new(collection),
                            method: "len".to_string(),
                            args: Vec::new(),
                            span,
                        },
                        body,
                        span,
                    });
                }
            }
        };

        self.expect(&TokenKind::Colon, "expected `:` after for range")?;
        let body = self.parse_block()?;
        Ok(Stmt::ForRange {
            label,
            var,
            start,
            end,
            body,
            span,
        })
    }

    fn parse_expr(&mut self, min_bp: u8) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_prefix()?;

        loop {
            let (op, l_bp, r_bp) = match self.peek_kind() {
                TokenKind::Or => (BinOp::Or, 1, 2),
                TokenKind::And => (BinOp::And, 3, 4),
                TokenKind::EqEq => (BinOp::Eq, 5, 6),
                TokenKind::BangEq => (BinOp::Ne, 5, 6),
                TokenKind::Lt => (BinOp::Lt, 7, 8),
                TokenKind::LtEq => (BinOp::Le, 7, 8),
                TokenKind::Gt => (BinOp::Gt, 7, 8),
                TokenKind::GtEq => (BinOp::Ge, 7, 8),
                TokenKind::Pipe => (BinOp::BitOr, 9, 10),
                TokenKind::Caret => (BinOp::BitXor, 11, 12),
                TokenKind::Amp => (BinOp::BitAnd, 13, 14),
                TokenKind::Shl => (BinOp::Shl, 15, 16),
                TokenKind::Shr => (BinOp::Shr, 15, 16),
                TokenKind::Plus => (BinOp::Add, 17, 18),
                TokenKind::Minus => (BinOp::Sub, 17, 18),
                TokenKind::Star => (BinOp::Mul, 19, 20),
                TokenKind::Slash => (BinOp::Div, 19, 20),
                TokenKind::Percent => (BinOp::Mod, 19, 20),
                _ => break,
            };

            if l_bp < min_bp {
                break;
            }
            self.advance();
            let rhs = self.parse_expr(r_bp)?;
            let span = lhs.span();
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                span,
            };
        }

        Ok(lhs)
    }

    fn parse_prefix(&mut self) -> Result<Expr, ParseError> {
        let mut expr = self.parse_primary()?;
        loop {
            match self.peek_kind() {
                TokenKind::LBracket => {
                    let span = self.advance().span;
                    let index = self.parse_expr(0)?;
                    self.expect(&TokenKind::RBracket, "expected `]`")?;
                    expr = Expr::Index {
                        target: Box::new(expr),
                        index: Box::new(index),
                        span,
                    };
                }
                TokenKind::Dot => {
                    let span = self.advance().span;
                    let (member, _) = self.expect_ident("expected field or method name after `.`")?;
                    if matches!(self.peek_kind(), TokenKind::LParen) {
                        self.advance();
                        let mut args = Vec::new();
                        if !matches!(self.peek_kind(), TokenKind::RParen) {
                            loop {
                                args.push(self.parse_expr(0)?);
                                if matches!(self.peek_kind(), TokenKind::Comma) {
                                    self.advance();
                                } else {
                                    break;
                                }
                            }
                        }
                        self.expect(&TokenKind::RParen, "expected `)` in method call")?;
                        expr = Expr::MethodCall {
                            target: Box::new(expr),
                            method: member,
                            args,
                            span,
                        };
                    } else {
                        expr = Expr::FieldAccess {
                            target: Box::new(expr),
                            field: member,
                            span,
                        };
                    }
                }
                TokenKind::Question => {
                    let span = self.advance().span;
                    expr = Expr::Try {
                        expr: Box::new(expr),
                        span,
                    };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, ParseError> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::IntLit(v) => {
                self.advance();
                Ok(Expr::Int(v, tok.span))
            }
            TokenKind::FloatLit(v) => {
                self.advance();
                Ok(Expr::Float(v, tok.span))
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr::Bool(true, tok.span))
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr::Bool(false, tok.span))
            }
            TokenKind::StrLit(s) => {
                self.advance();
                Ok(Expr::Str(s, tok.span))
            }
            TokenKind::FStrLit(template) => {
                self.advance();
                parse_fstring_expr(&template, tok.span)
            }
            TokenKind::None => {
                self.advance();
                Ok(Expr::NoneLit(tok.span))
            }
            TokenKind::LBrace => {
                self.advance();
                let mut entries = Vec::new();
                if !matches!(self.peek_kind(), TokenKind::RBrace) {
                    loop {
                        let k = self.parse_expr(0)?;
                        self.expect(&TokenKind::Colon, "expected `:` in dict literal")?;
                        let v = self.parse_expr(0)?;
                        entries.push((k, v));
                        if matches!(self.peek_kind(), TokenKind::Comma) {
                            self.advance();
                            if matches!(self.peek_kind(), TokenKind::RBrace) {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RBrace, "expected `}` in dict literal")?;
                Ok(Expr::DictLit(entries, tok.span))
            }
            TokenKind::LBracket => {
                self.advance();
                let mut elems = Vec::new();
                if !matches!(self.peek_kind(), TokenKind::RBracket) {
                    loop {
                        elems.push(self.parse_expr(0)?);
                        if matches!(self.peek_kind(), TokenKind::Comma) {
                            self.advance();
                            if matches!(self.peek_kind(), TokenKind::RBracket) {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RBracket, "expected `]`")?;
                Ok(Expr::ListLit(elems, tok.span))
            }
            TokenKind::Ident(name) => {
                self.advance();
                if matches!(self.peek_kind(), TokenKind::LParen) {
                    self.advance();
                    let mut args = Vec::new();
                    if !matches!(self.peek_kind(), TokenKind::RParen) {
                        loop {
                            args.push(self.parse_expr(0)?);
                            if matches!(self.peek_kind(), TokenKind::Comma) {
                                self.advance();
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect(&TokenKind::RParen, "expected `)` in call")?;
                    if name == "len" && args.len() == 1 {
                        Ok(Expr::MethodCall {
                            target: Box::new(args.pop().unwrap()),
                            method: "len".to_string(),
                            args: Vec::new(),
                            span: tok.span,
                        })
                    } else {
                        Ok(Expr::Call {
                            callee: name,
                            args,
                            span: tok.span,
                        })
                    }
                } else {
                    Ok(Expr::Var(name, tok.span))
                }
            }
            TokenKind::Minus => {
                self.advance();
                let expr = self.parse_expr(21)?;
                Ok(Expr::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(expr),
                    span: tok.span,
                })
            }
            TokenKind::Tilde => {
                self.advance();
                let expr = self.parse_expr(21)?;
                Ok(Expr::Unary {
                    op: UnaryOp::BitNot,
                    expr: Box::new(expr),
                    span: tok.span,
                })
            }
            TokenKind::Not => {
                self.advance();
                let expr = self.parse_expr(21)?;
                Ok(Expr::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(expr),
                    span: tok.span,
                })
            }
            TokenKind::Await => {
                self.advance();
                let expr = self.parse_expr(21)?;
                Ok(Expr::Await {
                    expr: Box::new(expr),
                    span: tok.span,
                })
            }
            TokenKind::LParen => {
                self.advance();
                let expr = self.parse_expr(0)?;
                self.expect(&TokenKind::RParen, "expected `)`")?;
                Ok(expr)
            }
            other => Err(ParseError {
                message: format!("unexpected token in expression: {:?}", other),
                span: tok.span,
            }),
        }
    }
}

/// Formats a parsed [`Program`] AST with canonical 4-space indentation.
pub fn format_program(prog: &Program) -> String {
    let mut out = String::new();
    for (idx, item) in prog.items.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        match item {
            Item::Import { module, .. } => {
                out.push_str(&format!("import {}\n", module));
            }
            Item::Const(c) => {
                if c.exported {
                    out.push_str("export ");
                }
                out.push_str(&format!("const {}", c.name));
                if let Some(ty) = &c.ty {
                    out.push_str(": ");
                    fmt_type(ty, &mut out);
                }
                out.push_str(" = ");
                fmt_expr(&c.value, &mut out);
                out.push('\n');
            }
            Item::Enum(e) => {
                out.push_str(&format!("enum {}:\n", e.name));
                for v in &e.variants {
                    out.push_str(&format!("    {}", v.name));
                    if !v.fields.is_empty() {
                        out.push('(');
                        for (i, fty) in v.fields.iter().enumerate() {
                            if i > 0 {
                                out.push_str(", ");
                            }
                            fmt_type(fty, &mut out);
                        }
                        out.push(')');
                    }
                    out.push('\n');
                }
            }
            Item::ExternFn {
                name,
                params,
                ret_type,
                ..
            } => {
                out.push_str(&format!("extern def {}(", name));
                fmt_params(params, &mut out);
                out.push(')');
                if let Some(rt) = ret_type {
                    out.push_str(" -> ");
                    fmt_type(rt, &mut out);
                }
                out.push('\n');
            }
            Item::Struct(s) => {
                out.push_str(&format!("struct {}:\n", s.name));
                for (fname, fty) in &s.fields {
                    out.push_str(&format!("    {}: ", fname));
                    fmt_type(fty, &mut out);
                    out.push('\n');
                }
            }
            Item::Impl {
                target, methods, ..
            } => {
                out.push_str(&format!("impl {}:\n", target));
                for (m_idx, m) in methods.iter().enumerate() {
                    if m_idx > 0 {
                        out.push('\n');
                    }
                    fmt_fn(m, 1, &mut out);
                }
            }
            Item::Function(f) => {
                fmt_fn(f, 0, &mut out);
            }
        }
    }
    out
}

fn fmt_indent(depth: usize, out: &mut String) {
    for _ in 0..depth {
        out.push_str("    ");
    }
}

fn fmt_type(ty: &TypeExpr, out: &mut String) {
    out.push_str(&ty.name);
    if !ty.args.is_empty() {
        out.push('[');
        for (i, a) in ty.args.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            fmt_type(a, out);
        }
        out.push(']');
    }
}

fn fmt_params(params: &[Param], out: &mut String) {
    for (i, p) in params.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&p.name);
        out.push_str(": ");
        match p.ownership {
            Ownership::Default => {}
            Ownership::Own => out.push_str("own "),
            Ownership::Ref => out.push_str("ref "),
            Ownership::MutRef => out.push_str("mut ref "),
        }
        fmt_type(&p.ty, out);
    }
}

fn fmt_fn(f: &FnDef, depth: usize, out: &mut String) {
    fmt_indent(depth, out);
    if f.exported {
        out.push_str("export ");
    }
    if f.is_async {
        out.push_str("async ");
    }
    out.push_str(&format!("def {}", f.name));
    if !f.type_params.is_empty() {
        out.push('[');
        out.push_str(&f.type_params.join(", "));
        out.push(']');
    }
    out.push('(');
    fmt_params(&f.params, out);
    out.push(')');
    if let Some(rt) = &f.ret_type {
        out.push_str(" -> ");
        fmt_type(rt, out);
    }
    out.push_str(":\n");

    for c in &f.contracts {
        fmt_indent(depth + 1, out);
        match c {
            Contract::Requires(e, _) => {
                out.push_str("requires ");
                fmt_expr(e, out);
            }
            Contract::Ensures(e, _) => {
                out.push_str("ensures ");
                fmt_expr(e, out);
            }
        }
        out.push('\n');
    }
    for s in &f.body {
        fmt_stmt(s, depth + 1, out);
    }
}

fn fmt_assign_op(op: AssignOp) -> &'static str {
    match op {
        AssignOp::Eq => "=",
        AssignOp::PlusEq => "+=",
        AssignOp::MinusEq => "-=",
    }
}

fn fmt_stmt(stmt: &Stmt, depth: usize, out: &mut String) {
    match stmt {
        Stmt::Let {
            name,
            mutable,
            ty,
            value,
            ..
        } => {
            fmt_indent(depth, out);
            out.push_str("let ");
            if *mutable {
                out.push_str("mut ");
            }
            out.push_str(name);
            if let Some(t) = ty {
                out.push_str(": ");
                fmt_type(t, out);
            }
            out.push_str(" = ");
            fmt_expr(value, out);
            out.push('\n');
        }
        Stmt::Assign {
            target, op, value, ..
        } => {
            fmt_indent(depth, out);
            out.push_str(&format!("{} {} ", target, fmt_assign_op(*op)));
            fmt_expr(value, out);
            out.push('\n');
        }
        Stmt::FieldAssign {
            target,
            field,
            op,
            value,
            ..
        } => {
            fmt_indent(depth, out);
            fmt_expr(target, out);
            out.push_str(&format!(".{} {} ", field, fmt_assign_op(*op)));
            fmt_expr(value, out);
            out.push('\n');
        }
        Stmt::IndexAssign {
            target,
            index,
            op,
            value,
            ..
        } => {
            fmt_indent(depth, out);
            fmt_expr(target, out);
            out.push('[');
            fmt_expr(index, out);
            out.push_str(&format!("] {} ", fmt_assign_op(*op)));
            fmt_expr(value, out);
            out.push('\n');
        }
        Stmt::Break(label, _) => {
            fmt_indent(depth, out);
            if let Some(l) = label {
                out.push_str(&format!("break {}\n", l));
            } else {
                out.push_str("break\n");
            }
        }
        Stmt::Continue(label, _) => {
            fmt_indent(depth, out);
            if let Some(l) = label {
                out.push_str(&format!("continue {}\n", l));
            } else {
                out.push_str("continue\n");
            }
        }
        Stmt::Pass(_) => {
            fmt_indent(depth, out);
            out.push_str("pass\n");
        }
        Stmt::Return { value, .. } => {
            fmt_indent(depth, out);
            out.push_str("return");
            if let Some(v) = value {
                out.push(' ');
                fmt_expr(v, out);
            }
            out.push('\n');
        }
        Stmt::If {
            cond,
            then_body,
            elifs,
            else_body,
            ..
        } => {
            fmt_indent(depth, out);
            out.push_str("if ");
            fmt_expr(cond, out);
            out.push_str(":\n");
            for s in then_body {
                fmt_stmt(s, depth + 1, out);
            }
            for (ec, eb) in elifs {
                fmt_indent(depth, out);
                out.push_str("elif ");
                fmt_expr(ec, out);
                out.push_str(":\n");
                for s in eb {
                    fmt_stmt(s, depth + 1, out);
                }
            }
            if let Some(eb) = else_body {
                fmt_indent(depth, out);
                out.push_str("else:\n");
                for s in eb {
                    fmt_stmt(s, depth + 1, out);
                }
            }
        }
        Stmt::While {
            label, cond, body, ..
        } => {
            fmt_indent(depth, out);
            if let Some(l) = label {
                out.push_str(&format!("{}: ", l));
            }
            out.push_str("while ");
            fmt_expr(cond, out);
            out.push_str(":\n");
            for s in body {
                fmt_stmt(s, depth + 1, out);
            }
        }
        Stmt::ForRange {
            label,
            var,
            start,
            end,
            body,
            ..
        } => {
            fmt_indent(depth, out);
            if let Some(l) = label {
                out.push_str(&format!("{}: ", l));
            }
            out.push_str(&format!("for {} in ", var));
            fmt_expr(start, out);
            out.push_str("..");
            fmt_expr(end, out);
            out.push_str(":\n");
            for s in body {
                fmt_stmt(s, depth + 1, out);
            }
        }
        Stmt::Match {
            scrutinee, arms, ..
        } => {
            fmt_indent(depth, out);
            out.push_str("match ");
            fmt_expr(scrutinee, out);
            out.push_str(":\n");
            for arm in arms {
                fmt_indent(depth + 1, out);
                out.push_str("case ");
                fmt_pattern(&arm.pattern, out);
                out.push_str(":\n");
                for s in &arm.body {
                    fmt_stmt(s, depth + 2, out);
                }
            }
        }
        Stmt::ExprStmt { expr, .. } => {
            fmt_indent(depth, out);
            fmt_expr(expr, out);
            out.push('\n');
        }
    }
}

fn fmt_expr(expr: &Expr, out: &mut String) {
    match expr {
        Expr::Int(v, _) => out.push_str(&v.to_string()),
        Expr::Float(v, _) => out.push_str(&v.to_string()),
        Expr::Bool(v, _) => out.push_str(if *v { "true" } else { "false" }),
        Expr::Str(s, _) => out.push_str(&format!("{:?}", s)),
        Expr::NoneLit(_) => out.push_str("None"),
        Expr::Var(v, _) => out.push_str(v),
        Expr::ListLit(elems, _) => {
            out.push('[');
            for (i, e) in elems.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                fmt_expr(e, out);
            }
            out.push(']');
        }
        Expr::DictLit(entries, _) => {
            out.push('{');
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                fmt_expr(k, out);
                out.push_str(": ");
                fmt_expr(v, out);
            }
            out.push('}');
        }
        Expr::Index { target, index, .. } => {
            fmt_expr(target, out);
            out.push('[');
            fmt_expr(index, out);
            out.push(']');
        }
        Expr::MethodCall {
            target,
            method,
            args,
            ..
        } => {
            fmt_expr(target, out);
            out.push_str(&format!(".{}(", method));
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                fmt_expr(a, out);
            }
            out.push(')');
        }
        Expr::FieldAccess { target, field, .. } => {
            fmt_expr(target, out);
            out.push_str(&format!(".{}", field));
        }
        Expr::Unary { op, expr, .. } => {
            match op {
                UnaryOp::Neg => out.push('-'),
                UnaryOp::Not => out.push_str("not "),
                UnaryOp::BitNot => out.push('~'),
            }
            fmt_expr(expr, out);
        }
        Expr::Binary { op, lhs, rhs, .. } => {
            fmt_expr(lhs, out);
            let op_str = match op {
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
            out.push_str(&format!(" {} ", op_str));
            fmt_expr(rhs, out);
        }
        Expr::Call { callee, args, .. } => {
            out.push_str(&format!("{}(", callee));
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                fmt_expr(a, out);
            }
            out.push(')');
        }
        Expr::Try { expr, .. } => {
            fmt_expr(expr, out);
            out.push('?');
        }
        Expr::Await { expr, .. } => {
            out.push_str("await ");
            fmt_expr(expr, out);
        }
    }
}

fn parse_fstring_expr(template: &str, span: Span) -> Result<Expr, ParseError> {
    let mut parts: Vec<Expr> = Vec::new();
    let mut lit = String::new();
    let mut chars = template.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                if chars.peek() == Some(&'{') {
                    chars.next();
                    lit.push('{');
                    continue;
                }
                if !lit.is_empty() {
                    parts.push(Expr::Str(std::mem::take(&mut lit), span));
                }
                let mut expr_src = String::new();
                let mut depth = 1usize;
                let mut in_str = false;
                let mut esc = false;
                let mut closed = false;
                for c in chars.by_ref() {
                    if in_str {
                        expr_src.push(c);
                        if esc {
                            esc = false;
                        } else if c == '\\' {
                            esc = true;
                        } else if c == '"' {
                            in_str = false;
                        }
                        continue;
                    }
                    match c {
                        '"' => {
                            in_str = true;
                            expr_src.push(c);
                        }
                        '{' => {
                            depth += 1;
                            expr_src.push(c);
                        }
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                closed = true;
                                break;
                            }
                            expr_src.push(c);
                        }
                        _ => expr_src.push(c),
                    }
                }
                if !closed {
                    return Err(ParseError {
                        message: "unterminated '{' in f-string".to_string(),
                        span,
                    });
                }
                let trimmed = expr_src.trim();
                if trimmed.is_empty() {
                    return Err(ParseError {
                        message: "empty '{}' expression in f-string".to_string(),
                        span,
                    });
                }
                let sub_tokens = mayon_lexer::tokenize(trimmed).map_err(|e| ParseError {
                    message: format!("invalid f-string expression: {}", e.message),
                    span,
                })?;
                let mut sub_parser = Parser::new(&sub_tokens);
                let inner = sub_parser.parse_expr(0)?;
                parts.push(Expr::Call {
                    callee: "str".to_string(),
                    args: vec![inner],
                    span,
                });
            }
            '}' => {
                if chars.peek() == Some(&'}') {
                    chars.next();
                    lit.push('}');
                } else {
                    return Err(ParseError {
                        message: "single '}' is not allowed in f-string (use '}}')".to_string(),
                        span,
                    });
                }
            }
            other => lit.push(other),
        }
    }

    if !lit.is_empty() {
        parts.push(Expr::Str(lit, span));
    }
    if parts.is_empty() {
        return Ok(Expr::Str(String::new(), span));
    }

    let mut iter = parts.into_iter();
    let mut acc = iter.next().unwrap();
    for part in iter {
        acc = Expr::Binary {
            op: BinOp::Add,
            lhs: Box::new(acc),
            rhs: Box::new(part),
            span,
        };
    }
    Ok(acc)
}

fn fmt_pattern(pat: &Pattern, out: &mut String) {
    match pat {
        Pattern::Wildcard(_) => out.push('_'),
        Pattern::Int(v, _) => out.push_str(&v.to_string()),
        Pattern::Bool(b, _) => out.push_str(if *b { "true" } else { "false" }),
        Pattern::Str(s, _) => out.push_str(&format!("{:?}", s)),
        Pattern::Variant {
            enum_name,
            variant,
            bindings,
            ..
        } => {
            if let Some(en) = enum_name {
                out.push_str(en);
                out.push('.');
            }
            out.push_str(variant);
            if !bindings.is_empty() {
                out.push('(');
                out.push_str(&bindings.join(", "));
                out.push(')');
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mayon_lexer::tokenize;

    #[test]
    fn test_parse_fib() {
        let src = "\
def fib(n: int) -> int:
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)
";
        let tokens = tokenize(src).unwrap();
        let prog = parse(&tokens).unwrap();
        assert_eq!(prog.items.len(), 1);
        match &prog.items[0] {
            Item::Function(f) => {
                assert_eq!(f.name, "fib");
                assert_eq!(f.params.len(), 1);
                assert_eq!(f.body.len(), 2);
            }
            _ => panic!("expected function"),
        }
    }

    #[test]
    fn test_parse_elif_while_for_struct() {
        let src = "\
struct Point:
    x: int
    y: int

def test(n: int) -> int:
    let mut total = 0
    if n == 0:
        return 0
    elif n < 0:
        return -1
    else:
        for i in 0..n:
            total += i
    while total > 100:
        total -= 10
    return total
";
        let tokens = tokenize(src).unwrap();
        let prog = parse(&tokens).unwrap();
        assert_eq!(prog.items.len(), 2);
    }

    #[test]
    fn test_parse_error_missing_colon() {
        let src = "def bad()\n    pass\n";
        let tokens = tokenize(src).unwrap();
        let err = parse(&tokens).unwrap_err();
        assert!(err.message.contains("expected `:`"));
    }

    #[test]
    fn test_parse_impl_break_continue_and_mut_assign() {
        let src = "\
struct Point:
    x: int
    y: int

impl Point:
    def move_x(self: mut ref Point, dx: int):
        self.x += dx

def main() -> int:
    let mut p = Point(1, 2)
    p.x = 10
    let arr = [1, 2, 3]
    arr[0] = 5
    for i in 0..5:
        if i == 1:
            continue
        if i == 3:
            break
    return p.x + arr[0]
";
        let tokens = tokenize(src).unwrap();
        let prog = parse(&tokens).unwrap();
        assert_eq!(prog.items.len(), 3);
    }

    #[test]
    fn test_parse_generic_fn() {
        let src = "\
def first[T](arr: ref List[T]) -> T:
    return arr[0]
";
        let tokens = tokenize(src).unwrap();
        let prog = parse(&tokens).unwrap();
        match &prog.items[0] {
            Item::Function(f) => {
                assert_eq!(f.name, "first");
                assert_eq!(f.type_params, vec!["T".to_string()]);
            }
            _ => panic!("expected function"),
        }
    }

    #[test]
    fn test_parse_extern_fn() {
        let src = "extern def puts(s: str) -> int\n";
        let tokens = tokenize(src).unwrap();
        let prog = parse(&tokens).unwrap();
        match &prog.items[0] {
            Item::ExternFn { name, params, .. } => {
                assert_eq!(name, "puts");
                assert_eq!(params.len(), 1);
            }
            _ => panic!("expected extern fn"),
        }
    }

    #[test]
    fn test_format_program_roundtrip() {
        let messy = "def add(  a:int,b:int )->int:\n    return   a+b\n";
        let tokens = tokenize(messy).unwrap();
        let prog = parse(&tokens).unwrap();
        let formatted = format_program(&prog);
        assert_eq!(formatted, "def add(a: int, b: int) -> int:\n    return a + b\n");
        let reparsed = parse(&tokenize(&formatted).unwrap()).unwrap();
        assert_eq!(prog.items.len(), reparsed.items.len());
    }

    #[test]
    fn test_parse_range_enumerate_and_len() {
        let src = "\
def demo(xs: ref List[int]) -> int:
    let mut s = 0
    for i in range(5):
        s += i
    for j in range(1, 4):
        s += j
    for idx, val in enumerate(xs):
        s += idx + val
    return s + len(xs)
";
        let tokens = tokenize(src).unwrap();
        let prog = parse(&tokens).unwrap();
        match &prog.items[0] {
            Item::Function(f) => {
                assert_eq!(f.body.len(), 5);
                assert!(matches!(f.body[1], Stmt::ForRange { .. }));
                assert!(matches!(f.body[2], Stmt::ForRange { .. }));
                assert!(matches!(f.body[3], Stmt::ForRange { .. }));
            }
            _ => panic!("expected function"),
        }
    }

    #[test]
    fn test_parse_for_each() {
        let src = "\
def sum_pairs(a: ref List[int], b: ref List[int]) -> int:
    let mut s = 0
    for x in a:
        for y in b:
            s += x + y
    return s
";
        let tokens = tokenize(src).unwrap();
        let prog = parse(&tokens).unwrap();
        match &prog.items[0] {
            Item::Function(f) => {
                assert_eq!(f.body.len(), 3);
                match &f.body[1] {
                    Stmt::ForRange { var, body, .. } => {
                        assert!(var.starts_with("__mayon_idx_"));
                        assert!(matches!(body[0], Stmt::Let { .. }));
                        assert!(matches!(body[1], Stmt::ForRange { .. }));
                    }
                    _ => panic!("expected ForRange"),
                }
            }
            _ => panic!("expected function"),
        }
    }
}
