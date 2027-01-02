//! Closed checked-i64 reduction pilot. Proof controls grouping only.
use crate::ast::{BinOp, Expr, ExprKind, Func, Program, Stmt, Type, UnOp};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};

type Result<T> = std::result::Result<T, Diagnostic>;
const MAX_ELEMENTS: usize = 64;

fn identifier(word: &str) -> Tok {
    Tok::Ident(word.into())
}

fn matches_word(token: &Token, word: &str) -> bool {
    matches!(&token.tok, Tok::Ident(name) if name == word)
}

struct Cursor<'a> {
    tokens: &'a [Token],
    at: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> &Token {
        &self.tokens[self.at.min(self.tokens.len() - 1)]
    }

    fn reject(&self, message: &str) -> Diagnostic {
        Diagnostic::new(self.peek().pos, "E_PAR_REDUCE_PROFILE", message)
    }

    fn eat(&mut self, tok: Tok) -> bool {
        if self.peek().tok != tok {
            return false;
        }
        self.at += 1;
        true
    }

    fn expect(&mut self, expected: impl IntoIterator<Item = Tok>) -> Result<()> {
        for tok in expected {
            if !self.eat(tok) {
                return Err(self.reject("expected a closed literal reduction with the canonical checked-add callback"));
            }
        }
        Ok(())
    }

    fn binding(&mut self) -> Result<String> {
        let Tok::Ident(name) = &self.peek().tok else {
            return Err(self.reject("expected a reduction binding"));
        };
        if crate::parser::is_reserved(name) || name == "_" || name.starts_with("__") {
            return Err(self.reject("expected an ordinary reduction binding"));
        }
        let name = name.clone();
        self.at += 1;
        Ok(name)
    }

    fn literal(&mut self) -> Result<(i64, Expr)> {
        let pos = self.peek().pos;
        let negative = self.eat(Tok::Minus);
        let Tok::Int(raw) = self.peek().tok else {
            return Err(self.reject("the sequence must contain only signed i64 literals"));
        };
        let lit_pos = self.peek().pos;
        let value = match (negative, raw) {
            (false, Some(value)) => value as i64,
            (true, Some(value)) => -(value as i64),
            (true, None) => i64::MIN,
            (false, None) => return Err(Diagnostic::new(pos, "E_INTEGER_RANGE", "signed i64 literal is out of range")),
        };
        self.at += 1;
        let literal = Expr {
            kind: ExprKind::Int(raw),
            pos: lit_pos,
        };
        let expr = if negative {
            Expr {
                kind: ExprKind::Unary(UnOp::Neg, Box::new(literal)),
                pos,
            }
        } else {
            literal
        };
        Ok((value, expr))
    }
}

fn checked_add(left: Expr, right: Expr, pos: Pos) -> Expr {
    Expr {
        kind: ExprKind::Binary(BinOp::Add, Box::new(left), Box::new(right)),
        pos,
    }
}

fn zero(pos: Pos) -> Expr {
    Expr {
        kind: ExprKind::Int(Some(0)),
        pos,
    }
}

fn balanced(mut values: Vec<Expr>, pos: Pos) -> Expr {
    match values.len() {
        0 => zero(pos),
        1 => values.pop().expect("one reduction leaf"),
        n => {
            let right = values.split_off(n / 2);
            checked_add(balanced(values, pos), balanced(right, pos), pos)
        }
    }
}

// The negative and positive totals bound every subset sum. At most 64
// signed-i64 literals enter this sum, so neither i128 accumulator can wrap.
fn grouping_preserves_overflow(negative: i128, positive: i128) -> bool {
    negative >= i128::from(i64::MIN) && positive <= i128::from(i64::MAX)
}

fn lower(tokens: &[Token], reduction_pos: Pos) -> Result<Program> {
    use Tok::*;
    let mut c = Cursor { tokens, at: 0 };
    c.expect([identifier("pub"), identifier("fnc")])?;
    let helper = c.binding()?;
    if helper != "total" {
        return Err(c.reject("the checked-sum pilot requires the total function from the shared profile"));
    }
    c.expect([LParen, identifier("Sequence"), Lt, identifier("int"), Gt])?;
    let input = c.binding()?;
    if input == "Integer" {
        return Err(c.reject("the sequence parameter cannot shadow Integer.checked_add"));
    }
    c.expect([
        RParen,
        Colon,
        identifier("int"),
        LBrace,
        identifier("return"),
        identifier("par"),
        identifier("reduce"),
        Int(Some(0)),
        identifier("over"),
        identifier(&input),
        identifier("with"),
        Pipe,
    ])?;
    let left = c.binding()?;
    c.expect([Colon, identifier("int"), Comma])?;
    let right = c.binding()?;
    if left == right || [left.as_str(), right.as_str()].contains(&"Integer") {
        return Err(c.reject("the checked-add callback requires two distinct unshadowed bindings"));
    }
    c.expect([
        Colon,
        identifier("int"),
        Pipe,
        Colon,
        identifier("int"),
        Arrow,
        identifier("Integer"),
        Dot,
        identifier("checked_add"),
        LParen,
        identifier(&left),
        Comma,
        identifier(&right),
        RParen,
        Semi,
        RBrace,
    ])?;
    let main_pos = c.peek().pos;
    c.expect([
        identifier("pub"),
        identifier("fnc"),
        identifier("main"),
        LParen,
        RParen,
        Colon,
        identifier("int"),
        LBrace,
        identifier("return"),
        identifier(&helper),
        LParen,
        LBracket,
    ])?;

    let mut values = Vec::new();
    let mut negative = 0i128;
    let mut positive = 0i128;
    while !c.eat(RBracket) {
        if values.len() == MAX_ELEMENTS {
            return Err(c.reject("checked-sum pilot admits at most 64 elements"));
        }
        let (value, expr) = c.literal()?;
        negative += i128::from(value.min(0));
        positive += i128::from(value.max(0));
        values.push(expr);
        if c.eat(RBracket) {
            break;
        }
        c.expect([Comma])?;
    }
    c.expect([RParen, Semi, RBrace, Eof])?;
    let sum = if grouping_preserves_overflow(negative, positive) {
        balanced(values, reduction_pos)
    } else {
        values
            .into_iter()
            .fold(zero(reduction_pos), |total, next| checked_add(total, next, reduction_pos))
    };
    Ok(Program {
        funcs: vec![Func {
            name: "main".into(),
            pos: main_pos,
            is_generator: false,
            is_suspending: false,
            is_pure: false,
            declared_effects: None,
            params: Vec::new(),
            ret: Type::Int,
            body: vec![Stmt::Return(Some(sum), main_pos)],
        }],
        ..Program::default()
    })
}

pub(crate) fn try_lower(tokens: &[Token]) -> Result<Option<Program>> {
    tokens
        .windows(2)
        .find(|pair| matches_word(&pair[0], "par") && matches_word(&pair[1], "reduce"))
        .map(|pair| lower(tokens, pair[0].pos))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proves_the_balanced_tree_from_the_parsed_literals() {
        let tokens = crate::lexer::lex(include_str!(
            "../tests/fixtures/bend-implicit-parallel-v1/par-reduce-checked-sum.atto"
        ))
        .unwrap();
        let program = try_lower(&tokens).unwrap().unwrap();
        let Stmt::Return(Some(expr), _) = &program.funcs[0].body[0] else {
            panic!("missing sum")
        };
        let ExprKind::Binary(BinOp::Add, left, right) = &expr.kind else {
            panic!("missing reduction")
        };
        assert!(matches!(left.kind, ExprKind::Int(Some(10))));
        assert!(matches!(right.kind, ExprKind::Binary(BinOp::Add, _, _)));
    }
}
