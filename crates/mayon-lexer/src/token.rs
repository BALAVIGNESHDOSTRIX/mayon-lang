//! Token definitions and source spans for the Mayon lexer.

/// Byte-offset and 1-based line/column span in a source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub col: usize,
}

impl Span {
    pub fn new(start: usize, end: usize, line: usize, col: usize) -> Self {
        Self { start, end, line, col }
    }
}

/// A lexical token paired with its source span.
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl Token {
    pub fn new(kind: TokenKind, span: Span) -> Self {
        Self { kind, span }
    }
}

/// All token variants produced by the Mayon lexer.
#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Indentation & layout
    Indent,
    Dedent,
    Newline,
    Eof,

    // Literals
    IntLit(i64),
    FloatLit(f64),
    StrLit(String),
    FStrLit(String),

    // Identifier
    Ident(String),

    // Keywords
    Def,
    Struct,
    Enum,
    Interface,
    Impl,
    Export,
    Extern,
    Import,
    From,
    As,
    Own,
    Ref,
    Mut,
    Let,
    Const,
    Return,
    If,
    Elif,
    Else,
    For,
    While,
    In,
    Break,
    Continue,
    Match,
    Case,
    Requires,
    Ensures,
    Invariant,
    Async,
    Await,
    Unsafe,
    True,
    False,
    None,
    And,
    Or,
    Not,
    Pass,

    // Operators & punctuation
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Amp,
    Pipe,
    Caret,
    Tilde,
    Shl,
    Shr,
    Eq,
    EqEq,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Arrow,
    DotDot,
    Dot,
    Colon,
    Comma,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Question,
    At,
    PlusEq,
    MinusEq,
}
