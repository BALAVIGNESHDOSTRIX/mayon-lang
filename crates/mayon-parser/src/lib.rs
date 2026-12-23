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

    fn peek_next_kind(&self) -> Option<&TokenKind> {
        self.tokens.get(self.pos + 1).map(|t| &t.kind)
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
                TokenKind::Def => items.push(Item::Function(self.parse_fn_def(exported)?)),
                TokenKind::Struct => items.push(Item::Struct(self.parse_struct_def()?)),
                other => {
                    return Err(ParseError {
                        message: format!("expected top-level `def` or `struct`, found {:?}", other),
                        span: self.peek().span,
                    });
                }
            }
            self.skip_newlines();
        }
        Ok(Program { items })
    }

    fn parse_fn_def(&mut self, exported: bool) -> Result<FnDef, ParseError> {
        let start = self.expect(&TokenKind::Def, "expected `def`")?;
        let (name, _) = self.expect_ident("expected function name")?;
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
            name,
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

    fn parse_type_expr(&mut self) -> Result<TypeExpr, ParseError> {
        let (name, span) = self.expect_ident("expected type name")?;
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
            TokenKind::While => self.parse_while(),
            TokenKind::For => self.parse_for_range(),
            TokenKind::Pass => {
                self.advance();
                self.expect_stmt_end()?;
                Ok(Stmt::Pass(span))
            }
            TokenKind::Ident(_)
                if matches!(
                    self.peek_next_kind(),
                    Some(TokenKind::Eq | TokenKind::PlusEq | TokenKind::MinusEq)
                ) =>
            {
                let (target, _) = self.expect_ident("expected variable name")?;
                let op = match self.advance().kind {
                    TokenKind::Eq => AssignOp::Eq,
                    TokenKind::PlusEq => AssignOp::PlusEq,
                    TokenKind::MinusEq => AssignOp::MinusEq,
                    _ => unreachable!(),
                };
                let value = self.parse_expr(0)?;
                self.expect_stmt_end()?;
                Ok(Stmt::Assign {
                    target,
                    op,
                    value,
                    span,
                })
            }
            _ => {
                let expr = self.parse_expr(0)?;
                self.expect_stmt_end()?;
                Ok(Stmt::ExprStmt { expr, span })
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

    fn parse_while(&mut self) -> Result<Stmt, ParseError> {
        let span = self.expect(&TokenKind::While, "expected `while`")?;
        let cond = self.parse_expr(0)?;
        self.expect(&TokenKind::Colon, "expected `:` after while condition")?;
        let body = self.parse_block()?;
        Ok(Stmt::While { cond, body, span })
    }

    fn parse_for_range(&mut self) -> Result<Stmt, ParseError> {
        let span = self.expect(&TokenKind::For, "expected `for`")?;
        let (var, _) = self.expect_ident("expected loop variable")?;
        self.expect(&TokenKind::In, "expected `in`")?;
        let start = self.parse_expr(0)?;
        self.expect(&TokenKind::DotDot, "expected `..` in range")?;
        let end = self.parse_expr(0)?;
        self.expect(&TokenKind::Colon, "expected `:` after for range")?;
        let body = self.parse_block()?;
        Ok(Stmt::ForRange {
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
                TokenKind::Plus => (BinOp::Add, 9, 10),
                TokenKind::Minus => (BinOp::Sub, 9, 10),
                TokenKind::Star => (BinOp::Mul, 11, 12),
                TokenKind::Slash => (BinOp::Div, 11, 12),
                TokenKind::Percent => (BinOp::Mod, 11, 12),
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
                    let (method, _) = self.expect_ident("expected method name after `.`")?;
                    self.expect(&TokenKind::LParen, "expected `(` after method name")?;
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
                        method,
                        args,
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
                    Ok(Expr::Call {
                        callee: name,
                        args,
                        span: tok.span,
                    })
                } else {
                    Ok(Expr::Var(name, tok.span))
                }
            }
            TokenKind::Minus => {
                self.advance();
                let expr = self.parse_expr(13)?;
                Ok(Expr::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(expr),
                    span: tok.span,
                })
            }
            TokenKind::Not => {
                self.advance();
                let expr = self.parse_expr(13)?;
                Ok(Expr::Unary {
                    op: UnaryOp::Not,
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
}
