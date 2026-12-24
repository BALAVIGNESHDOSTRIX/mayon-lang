//! Ownership and borrow checker for Mayon (Phase 4: MIR CFG dataflow).
//!
//! Lowers `TypedProgram` to `mayon_mir` CFG and runs fixed-point forward
//! dataflow analysis for move tracking and per-call aliasing checks.

use std::fmt;

use mayon_lexer::Span;
use mayon_typeck::TypedProgram;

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

/// Checks ownership and borrowing rules across all functions in `prog` via MIR CFG dataflow.
pub fn check_borrows(
    prog: &TypedProgram,
    mode: BorrowMode,
) -> Result<Vec<BorrowWarning>, BorrowError> {
    let mir = mayon_mir::lower_to_mir(prog);
    match mayon_mir::check_mir_borrows(&mir, mode == BorrowMode::Strict) {
        Ok(warns) => Ok(warns
            .into_iter()
            .map(|(message, span)| BorrowWarning { message, span })
            .collect()),
        Err((message, span)) => Err(BorrowError { message, span }),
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

    #[test]
    fn test_use_after_move_across_loop_iterations() {
        let src = "\
def consume(s: own str) -> int:
    return 1

def main() -> int:
    let s = \"secret\"
    let mut i = 0
    while i < 3:
        consume(s)
        i += 1
    return 0
";
        let err = run_borrowck(src, BorrowMode::Strict).unwrap_err();
        assert!(err.message.contains("use of moved value"));
    }
}
