//! Source-only checks before a specialized compiler rewrites any user tokens.
use atto_compiler::{
    diag::Diagnostic,
    lexer::{lex, Tok, Token},
    parser::Parser,
};

pub fn check(source: &str) -> Result<(), Diagnostic> {
    let tokens = lex(source)?;
    check_spelling(&tokens)?;
    let expanded = atto_compiler::library::expand(source)?;
    let lowered = atto_compiler::module_lower::lower(lex(&expanded)?)?;
    let mut parser = Parser::new(lowered);
    if let Err(error) = parser.clone().parse_canonical_statements() {
        // If the ordinary grammar admits this program the failure is a
        // canonical violation. Never retry it in compatibility mode.
        if parser.parse_program().is_ok() {
            return Err(error);
        }
        // Records, interfaces, dimensions, etc. can be valid only after
        // specialized lowering. Require the actual compiler to accept them.
        // No host imports are read and no guest is written or executed.
        atto_compiler::compile(source)?;
    }
    Ok(())
}

fn statement_start(tokens: &[Token], index: usize) -> bool {
    match index.checked_sub(1).map(|i| &tokens[i].tok) {
        None | Some(Tok::Semi | Tok::LBrace | Tok::RBrace) => true,
        Some(Tok::Ident(w)) => matches!(w.as_str(), "do" | "else" | "then" | "fi" | "end" | "done" | "for"),
        Some(Tok::LParen) if index >= 2 => {
            matches!(&tokens[index - 2].tok, Tok::Ident(w) if w == "for")
        }
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Conditional {
    Statement,
    PrefixDo,
    Value,
}

fn check_spelling(tokens: &[Token]) -> Result<(), Diagnostic> {
    // Look only at a scalar statement head. Assignments in initializers,
    // named arguments, generic defaults and field writes have different
    // grammar. The lexer already stripped comments and delimited strings.
    // Each header records whether its condition is a statement and
    // whether it uses the leading `do if` grammar. Keep value arms
    // separate so `return if a then if b then ... fi else ... fi` works.
    let mut headers = Vec::new();
    let mut arms = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if matches!(token.tok, Tok::LBrace) {
            headers.clear();
        }
        let Tok::Ident(word) = &token.tok else { continue };
        let previous = i.checked_sub(1).map(|j| &tokens[j].tok);
        let start = statement_start(tokens, i);
        if (start || matches!(previous, Some(Tok::Ident(w)) if w == "set"))
            && matches!(tokens.get(i + 1).map(|next| &next.tok), Some(Tok::Assign))
        {
            return Err(Diagnostic::new(token.pos, "E_SYNTAX", "rebind a local with 'set name <- value'"));
        }
        match word.as_str() {
            "if" => {
                // A leading 'do if' already marks a statement. After a
                // loop/branch's trailing 'do', a new 'if' stands on its own.
                let prefix = matches!(previous, Some(Tok::Ident(w)) if w == "do") && statement_start(tokens, i - 1);
                let value_arm =
                    matches!(previous, Some(Tok::Ident(w)) if w == "then" || w == "else") && arms.last() == Some(&Conditional::Value);
                headers.push(if prefix {
                    Conditional::PrefixDo
                } else if start && !value_arm {
                    Conditional::Statement
                } else {
                    Conditional::Value
                });
            }
            "elif" | "elseif" => {
                if let Some(kind) = arms.pop() {
                    headers.push(kind);
                }
            }
            "fi" => {
                arms.pop();
            }
            "then" | "do" => {
                let Some(kind) = headers.pop() else { continue };
                arms.push(kind);
                if kind == Conditional::Statement && word == "then" {
                    return Err(Diagnostic::new(
                        token.pos,
                        "E_SYNTAX",
                        "use 'if condition do ... fi' for an imperative branch",
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
}
