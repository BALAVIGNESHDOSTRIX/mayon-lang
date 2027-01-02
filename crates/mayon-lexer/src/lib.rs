//! Indentation-aware lexer for Mayon (`.myn`) source files.

pub mod token;

use std::fmt;
pub use token::{Span, Token, TokenKind};

/// Error returned when the lexer encounters invalid syntax or indentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexError {
    pub message: String,
    pub span: Span,
}

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "lex error at {}:{}: {}",
            self.span.line, self.span.col, self.message
        )
    }
}

impl std::error::Error for LexError {}

/// Tokenizes Mayon source code into a sequence of [`Token`]s ending with [`TokenKind::Eof`].
pub fn tokenize(source: &str) -> Result<Vec<Token>, LexError> {
    Lexer::new(source).tokenize_all()
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    line: usize,
    line_start: usize,
    indent_stack: Vec<usize>,
    bracket_depth: usize,
    at_line_start: bool,
    tokens: Vec<Token>,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            line: 1,
            line_start: 0,
            indent_stack: vec![0],
            bracket_depth: 0,
            at_line_start: true,
            tokens: Vec::new(),
        }
    }

    fn col_at(&self, byte_pos: usize) -> usize {
        byte_pos - self.line_start + 1
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<u8> {
        self.bytes.get(self.pos + 1).copied()
    }

    fn tokenize_all(mut self) -> Result<Vec<Token>, LexError> {
        while self.pos < self.bytes.len() {
            if self.at_line_start {
                self.handle_line_start()?;
                if self.pos >= self.bytes.len() {
                    break;
                }
            }

            let b = self.bytes[self.pos];
            match b {
                b' ' | b'\r' => {
                    self.pos += 1;
                }
                b'\t' => {
                    let span = Span::new(self.pos, self.pos + 1, self.line, self.col_at(self.pos));
                    return Err(LexError {
                        message: "unexpected tab character".to_string(),
                        span,
                    });
                }
                b'#' => {
                    while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                        self.pos += 1;
                    }
                }
                b'\n' => {
                    let span = Span::new(self.pos, self.pos + 1, self.line, self.col_at(self.pos));
                    self.pos += 1;
                    self.line += 1;
                    self.line_start = self.pos;
                    if self.bracket_depth == 0 {
                        // Avoid duplicate Newline tokens on consecutive logical lines
                        if self.tokens.last().is_some_and(|t| {
                            !matches!(t.kind, TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent)
                        }) {
                            self.tokens.push(Token::new(TokenKind::Newline, span));
                        }
                        self.at_line_start = true;
                    }
                }
                b'f' | b'F' if self.peek_next() == Some(b'"') => {
                    self.lex_fstring()?;
                }
                b'"' => self.lex_string()?,
                b'0'..=b'9' => self.lex_number()?,
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => self.lex_ident_or_keyword(),
                _ => self.lex_punct()?,
            }
        }

        // Emit trailing Newline if the last line had tokens and didn't end with one
        if self.tokens.last().is_some_and(|t| {
            !matches!(t.kind, TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent)
        }) {
            let eof_span = Span::new(self.pos, self.pos, self.line, self.col_at(self.pos));
            self.tokens.push(Token::new(TokenKind::Newline, eof_span));
        }

        // Close all remaining indentation levels
        let eof_span = Span::new(self.pos, self.pos, self.line, self.col_at(self.pos));
        while self.indent_stack.len() > 1 {
            self.indent_stack.pop();
            self.tokens.push(Token::new(TokenKind::Dedent, eof_span));
        }

        self.tokens.push(Token::new(TokenKind::Eof, eof_span));
        Ok(self.tokens)
    }

    fn handle_line_start(&mut self) -> Result<(), LexError> {
        loop {
            let start = self.pos;
            let mut spaces = 0usize;
            while self.pos < self.bytes.len() {
                match self.bytes[self.pos] {
                    b' ' => {
                        spaces += 1;
                        self.pos += 1;
                    }
                    b'\t' => {
                        let span =
                            Span::new(self.pos, self.pos + 1, self.line, self.col_at(self.pos));
                        return Err(LexError {
                            message: "tabs are not allowed for indentation; use spaces".to_string(),
                            span,
                        });
                    }
                    _ => break,
                }
            }

            if self.pos >= self.bytes.len() {
                self.at_line_start = false;
                return Ok(());
            }

            // Skip blank lines and comment-only lines without changing indentation
            match self.bytes[self.pos] {
                b'\r' => {
                    self.pos += 1;
                    if self.peek() == Some(b'\n') {
                        self.pos += 1;
                    }
                    self.line += 1;
                    self.line_start = self.pos;
                    continue;
                }
                b'\n' => {
                    self.pos += 1;
                    self.line += 1;
                    self.line_start = self.pos;
                    continue;
                }
                b'#' => {
                    while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                        self.pos += 1;
                    }
                    if self.peek() == Some(b'\n') {
                        self.pos += 1;
                        self.line += 1;
                        self.line_start = self.pos;
                    }
                    continue;
                }
                _ => {}
            }

            self.at_line_start = false;
            if self.bracket_depth > 0 {
                return Ok(());
            }

            let span = Span::new(start, self.pos, self.line, 1);
            let current = *self.indent_stack.last().unwrap_or(&0);
            if spaces > current {
                self.indent_stack.push(spaces);
                self.tokens.push(Token::new(TokenKind::Indent, span));
            } else if spaces < current {
                while let Some(&top) = self.indent_stack.last() {
                    if top > spaces {
                        self.indent_stack.pop();
                        self.tokens.push(Token::new(TokenKind::Dedent, span));
                    } else {
                        break;
                    }
                }
                if *self.indent_stack.last().unwrap_or(&0) != spaces {
                    return Err(LexError {
                        message: format!(
                            "inconsistent dedent: found {} spaces, expected one of {:?}",
                            spaces, self.indent_stack
                        ),
                        span,
                    });
                }
            }
            return Ok(());
        }
    }

    fn lex_string(&mut self) -> Result<(), LexError> {
        let start = self.pos;
        let col = self.col_at(start);
        self.pos += 1; // opening '"'
        let out = self.lex_string_inner(start, col)?;
        let span = Span::new(start, self.pos, self.line, col);
        self.tokens.push(Token::new(TokenKind::StrLit(out), span));
        Ok(())
    }

    fn lex_fstring(&mut self) -> Result<(), LexError> {
        let start = self.pos;
        let col = self.col_at(start);
        self.pos += 2; // 'f"'
        let out = self.lex_string_inner(start, col)?;
        let span = Span::new(start, self.pos, self.line, col);
        self.tokens.push(Token::new(TokenKind::FStrLit(out), span));
        Ok(())
    }

    fn lex_string_inner(&mut self, start: usize, col: usize) -> Result<String, LexError> {
        let mut out = String::new();

        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            match b {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let esc = self.peek().ok_or_else(|| LexError {
                        message: "unterminated escape sequence in string literal".to_string(),
                        span: Span::new(start, self.pos, self.line, col),
                    })?;
                    self.pos += 1;
                    match esc {
                        b'n' => out.push('\n'),
                        b't' => out.push('\t'),
                        b'r' => out.push('\r'),
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        other => {
                            return Err(LexError {
                                message: format!("unknown escape sequence '\\{}'", other as char),
                                span: Span::new(self.pos - 2, self.pos, self.line, col),
                            });
                        }
                    }
                }
                b'\n' => {
                    return Err(LexError {
                        message: "unterminated string literal".to_string(),
                        span: Span::new(start, self.pos, self.line, col),
                    });
                }
                _ => {
                    let ch = self.src[self.pos..]
                        .chars()
                        .next()
                        .expect("pos is at char boundary");
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }

        Err(LexError {
            message: "unterminated string literal at end of file".to_string(),
            span: Span::new(start, self.pos, self.line, col),
        })
    }

    fn lex_number(&mut self) -> Result<(), LexError> {
        let start = self.pos;
        let col = self.col_at(start);
        let mut is_float = false;

        while let Some(b) = self.peek() {
            if b.is_ascii_digit() || b == b'_' {
                self.pos += 1;
            } else if b == b'.'
                && self.peek_next().is_some_and(|n| n.is_ascii_digit())
                && !is_float
            {
                is_float = true;
                self.pos += 1;
            } else {
                break;
            }
        }

        let raw: String = self.src[start..self.pos]
            .chars()
            .filter(|&c| c != '_')
            .collect();
        let span = Span::new(start, self.pos, self.line, col);

        if is_float {
            let val = raw.parse::<f64>().map_err(|e| LexError {
                message: format!("invalid float literal '{}': {}", raw, e),
                span,
            })?;
            self.tokens.push(Token::new(TokenKind::FloatLit(val), span));
        } else {
            let val = raw.parse::<i64>().map_err(|e| LexError {
                message: format!("invalid integer literal '{}': {}", raw, e),
                span,
            })?;
            self.tokens.push(Token::new(TokenKind::IntLit(val), span));
        }
        Ok(())
    }

    fn lex_ident_or_keyword(&mut self) {
        let start = self.pos;
        let col = self.col_at(start);
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || b == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        let text = &self.src[start..self.pos];
        let kind = match text {
            "def" => TokenKind::Def,
            "struct" => TokenKind::Struct,
            "enum" => TokenKind::Enum,
            "interface" => TokenKind::Interface,
            "impl" => TokenKind::Impl,
            "export" => TokenKind::Export,
            "extern" => TokenKind::Extern,
            "import" => TokenKind::Import,
            "from" => TokenKind::From,
            "as" => TokenKind::As,
            "own" => TokenKind::Own,
            "ref" => TokenKind::Ref,
            "mut" => TokenKind::Mut,
            "let" => TokenKind::Let,
            "const" => TokenKind::Const,
            "return" => TokenKind::Return,
            "if" => TokenKind::If,
            "elif" => TokenKind::Elif,
            "else" => TokenKind::Else,
            "for" => TokenKind::For,
            "while" => TokenKind::While,
            "in" => TokenKind::In,
            "break" => TokenKind::Break,
            "continue" => TokenKind::Continue,
            "match" => TokenKind::Match,
            "case" => TokenKind::Case,
            "requires" => TokenKind::Requires,
            "ensures" => TokenKind::Ensures,
            "invariant" => TokenKind::Invariant,
            "async" => TokenKind::Async,
            "await" => TokenKind::Await,
            "unsafe" => TokenKind::Unsafe,
            "true" => TokenKind::True,
            "false" => TokenKind::False,
            "none" | "None" => TokenKind::None,
            "and" => TokenKind::And,
            "or" => TokenKind::Or,
            "not" => TokenKind::Not,
            "pass" => TokenKind::Pass,
            _ => TokenKind::Ident(text.to_string()),
        };
        let span = Span::new(start, self.pos, self.line, col);
        self.tokens.push(Token::new(kind, span));
    }

    fn lex_punct(&mut self) -> Result<(), LexError> {
        let start = self.pos;
        let col = self.col_at(start);
        let b = self.bytes[self.pos];
        let next = self.peek_next();

        let (kind, len) = match (b, next) {
            (b'-', Some(b'>')) => (TokenKind::Arrow, 2),
            (b'.', Some(b'.')) => (TokenKind::DotDot, 2),
            (b'=', Some(b'=')) => (TokenKind::EqEq, 2),
            (b'!', Some(b'=')) => (TokenKind::BangEq, 2),
            (b'<', Some(b'=')) => (TokenKind::LtEq, 2),
            (b'>', Some(b'=')) => (TokenKind::GtEq, 2),
            (b'<', Some(b'<')) => (TokenKind::Shl, 2),
            (b'>', Some(b'>')) => (TokenKind::Shr, 2),
            (b'+', Some(b'=')) => (TokenKind::PlusEq, 2),
            (b'-', Some(b'=')) => (TokenKind::MinusEq, 2),
            (b'+', _) => (TokenKind::Plus, 1),
            (b'-', _) => (TokenKind::Minus, 1),
            (b'*', _) => (TokenKind::Star, 1),
            (b'/', _) => (TokenKind::Slash, 1),
            (b'%', _) => (TokenKind::Percent, 1),
            (b'&', _) => (TokenKind::Amp, 1),
            (b'|', _) => (TokenKind::Pipe, 1),
            (b'^', _) => (TokenKind::Caret, 1),
            (b'~', _) => (TokenKind::Tilde, 1),
            (b'=', _) => (TokenKind::Eq, 1),
            (b'<', _) => (TokenKind::Lt, 1),
            (b'>', _) => (TokenKind::Gt, 1),
            (b'.', _) => (TokenKind::Dot, 1),
            (b':', _) => (TokenKind::Colon, 1),
            (b',', _) => (TokenKind::Comma, 1),
            (b'(', _) => {
                self.bracket_depth += 1;
                (TokenKind::LParen, 1)
            }
            (b')', _) => {
                self.bracket_depth = self.bracket_depth.saturating_sub(1);
                (TokenKind::RParen, 1)
            }
            (b'[', _) => {
                self.bracket_depth += 1;
                (TokenKind::LBracket, 1)
            }
            (b']', _) => {
                self.bracket_depth = self.bracket_depth.saturating_sub(1);
                (TokenKind::RBracket, 1)
            }
            (b'{', _) => {
                self.bracket_depth += 1;
                (TokenKind::LBrace, 1)
            }
            (b'}', _) => {
                self.bracket_depth = self.bracket_depth.saturating_sub(1);
                (TokenKind::RBrace, 1)
            }
            (b'?', _) => (TokenKind::Question, 1),
            (b'@', _) => (TokenKind::At, 1),
            _ => {
                return Err(LexError {
                    message: format!("unexpected character '{}'", b as char),
                    span: Span::new(start, start + 1, self.line, col),
                });
            }
        };

        self.pos += len;
        let span = Span::new(start, self.pos, self.line, col);
        self.tokens.push(Token::new(kind, span));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Result<Vec<TokenKind>, LexError> {
        Ok(tokenize(src)?.into_iter().map(|t| t.kind).collect())
    }

    #[test]
    fn test_def_with_nested_if_else() {
        let src = "\
def fib(n: int) -> int:
    if n <= 1:
        return n
    else:
        return fib(n - 1) + fib(n - 2)
";
        let got = kinds(src).unwrap();
        assert_eq!(
            got,
            vec![
                TokenKind::Def,
                TokenKind::Ident("fib".into()),
                TokenKind::LParen,
                TokenKind::Ident("n".into()),
                TokenKind::Colon,
                TokenKind::Ident("int".into()),
                TokenKind::RParen,
                TokenKind::Arrow,
                TokenKind::Ident("int".into()),
                TokenKind::Colon,
                TokenKind::Newline,
                TokenKind::Indent,
                TokenKind::If,
                TokenKind::Ident("n".into()),
                TokenKind::LtEq,
                TokenKind::IntLit(1),
                TokenKind::Colon,
                TokenKind::Newline,
                TokenKind::Indent,
                TokenKind::Return,
                TokenKind::Ident("n".into()),
                TokenKind::Newline,
                TokenKind::Dedent,
                TokenKind::Else,
                TokenKind::Colon,
                TokenKind::Newline,
                TokenKind::Indent,
                TokenKind::Return,
                TokenKind::Ident("fib".into()),
                TokenKind::LParen,
                TokenKind::Ident("n".into()),
                TokenKind::Minus,
                TokenKind::IntLit(1),
                TokenKind::RParen,
                TokenKind::Plus,
                TokenKind::Ident("fib".into()),
                TokenKind::LParen,
                TokenKind::Ident("n".into()),
                TokenKind::Minus,
                TokenKind::IntLit(2),
                TokenKind::RParen,
                TokenKind::Newline,
                TokenKind::Dedent,
                TokenKind::Dedent,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn test_blank_lines_and_comments_ignored() {
        let src = "\
# leading comment
def foo():
    # indented comment

        # deeper comment on blank line
    let x = 1 # trailing comment

    return x
";
        let got = kinds(src).unwrap();
        assert_eq!(
            got,
            vec![
                TokenKind::Def,
                TokenKind::Ident("foo".into()),
                TokenKind::LParen,
                TokenKind::RParen,
                TokenKind::Colon,
                TokenKind::Newline,
                TokenKind::Indent,
                TokenKind::Let,
                TokenKind::Ident("x".into()),
                TokenKind::Eq,
                TokenKind::IntLit(1),
                TokenKind::Newline,
                TokenKind::Return,
                TokenKind::Ident("x".into()),
                TokenKind::Newline,
                TokenKind::Dedent,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn test_operators_and_literals() {
        let src = "x += 10_000\ny -= 3.25\nfor i in 0..10:\n    s = \"hello\\n\"\n    ok = a == b and c != d and e <= f and g >= h\n";
        let got = kinds(src).unwrap();
        assert!(got.contains(&TokenKind::PlusEq));
        assert!(got.contains(&TokenKind::IntLit(10_000)));
        assert!(got.contains(&TokenKind::MinusEq));
        assert!(got.contains(&TokenKind::FloatLit(3.25)));
        assert!(got.contains(&TokenKind::DotDot));
        assert!(got.contains(&TokenKind::StrLit("hello\n".into())));
        assert!(got.contains(&TokenKind::EqEq));
        assert!(got.contains(&TokenKind::BangEq));
        assert!(got.contains(&TokenKind::LtEq));
        assert!(got.contains(&TokenKind::GtEq));
    }

    #[test]
    fn test_indentation_errors() {
        let bad_dedent = "def f():\n    let x = 1\n  let y = 2\n";
        let err = kinds(bad_dedent).unwrap_err();
        assert!(err.message.contains("inconsistent dedent"));

        let tab_indent = "def f():\n\tlet x = 1\n";
        let err = kinds(tab_indent).unwrap_err();
        assert!(err.message.contains("tabs are not allowed"));
    }

    #[test]
    fn test_brackets_suppress_newlines_and_indent() {
        let src = "\
let items = [
    1,
    2,
    3
]
let total = add(
    10,
    20
)
";
        let got = kinds(src).unwrap();
        assert!(!got.contains(&TokenKind::Indent));
        assert!(!got.contains(&TokenKind::Dedent));
        assert_eq!(
            got,
            vec![
                TokenKind::Let,
                TokenKind::Ident("items".into()),
                TokenKind::Eq,
                TokenKind::LBracket,
                TokenKind::IntLit(1),
                TokenKind::Comma,
                TokenKind::IntLit(2),
                TokenKind::Comma,
                TokenKind::IntLit(3),
                TokenKind::RBracket,
                TokenKind::Newline,
                TokenKind::Let,
                TokenKind::Ident("total".into()),
                TokenKind::Eq,
                TokenKind::Ident("add".into()),
                TokenKind::LParen,
                TokenKind::IntLit(10),
                TokenKind::Comma,
                TokenKind::IntLit(20),
                TokenKind::RParen,
                TokenKind::Newline,
                TokenKind::Eof,
            ]
        );
    }
}
