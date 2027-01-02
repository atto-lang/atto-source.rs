//! Opt-in closed serial actor. Only integer literals and the owned mail value
//! survive a suspension. No guest source, lease or executable expression is
//! passed to the supervisor. See tests/actor_receive/RECOVERY.md for the ABI.
use super::{
    actor_application::RESERVED, canonical, without_block_comments, Kind, MAX_SOURCE_BYTES,
    MAX_TOKENS,
};
use logos::Logos;

mod emit;

struct Program {
    initial: i64,
    clauses: Vec<Clause>,
    messages: Vec<i64>,
}

enum Clause {
    Print,
    When(i64, Vec<Action>),
}

enum Action {
    Add(i64),
    Await(i64), // milliseconds, 0 for an immediately resolved local call
    Throw(i64), // little-endian ASCII, zero-padded
    Return,
}

fn invalid(at: usize) -> String {
    format!("E_ACTOR_RECOVERY unsupported serial receive or binding at byte {at}")
}

struct Parser<'a> {
    text: &'a str,
    tokens: std::iter::Peekable<std::vec::IntoIter<(&'a str, usize, Option<Kind>)>>,
}

impl<'a> Parser<'a> {
    fn at(&mut self) -> usize {
        self.tokens.peek().map_or(self.text.len(), |t| t.1)
    }

    fn peek(&mut self, word: &str) -> bool {
        self.tokens.peek().is_some_and(|t| t.0 == word)
    }

    fn expect(&mut self, words: &str) -> Result<(), String> {
        for word in words.split_ascii_whitespace() {
            if !self.peek(word) {
                return Err(invalid(self.at()));
            }
            self.tokens.next();
        }
        Ok(())
    }

    // Don't silently join operators split by whitespace or comments.
    fn contiguous(&mut self, spelling: &str, words: &str) -> Result<(), String> {
        let at = self.at();
        if !self.text[at..].starts_with(spelling) {
            return Err(invalid(at));
        }
        self.expect(words)
    }

    fn name(&mut self, upper: bool, bound: &[&str]) -> Result<&'a str, String> {
        let at = self.at();
        match self.tokens.next() {
            Some((s, _, Some(Kind::Identifier)))
                if (if upper {
                    s.as_bytes()[0].is_ascii_uppercase()
                } else {
                    s.as_bytes()[0].is_ascii_lowercase()
                }) && !RESERVED.contains(&s)
                    && !bound.contains(&s)
                    && !matches!(s, "set" | "process" | "to_string" | "Error") =>
            {
                Ok(s)
            }
            _ => Err(invalid(at)),
        }
    }

    fn number(&mut self) -> Result<i64, String> {
        let at = self.at();
        match self.tokens.next() {
            Some((s, _, Some(Kind::Number))) if s.bytes().all(|b| b.is_ascii_digit()) => {
                s.parse().map_err(|_| invalid(at))
            }
            _ => Err(invalid(at)),
        }
    }

    fn binder(&mut self, write: bool, bound: &[&str]) -> Result<&'a str, String> {
        self.expect("self . handle_state (")?;
        if write {
            self.contiguous("critical-write", "critical - write")?;
        } else {
            self.contiguous("critical-read", "critical - read")?;
        }
        self.expect("|")?;
        let state = self.name(false, bound)?;
        self.expect("| ->")?;
        Ok(state)
    }

    fn reason(&mut self) -> Result<i64, String> {
        self.contiguous("throw!", "throw !")?;
        self.expect("new Error (")?;
        let at = self.at();
        self.expect("\"")?;
        let Some((reason, _, _)) = self.tokens.next() else {
            return Err(invalid(at));
        };
        if reason.len() > 8
            || !reason
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || !self.text[at..].starts_with(&format!("\"{reason}\""))
        {
            return Err(invalid(at));
        }
        self.expect("\" ) ;")?;
        let mut bytes = [0; 8];
        bytes[..reason.len()].copy_from_slice(reason.as_bytes());
        Ok(i64::from_le_bytes(bytes))
    }

    fn body(
        &mut self,
        field: &str,
        helper: Option<&str>,
        bound: &[&'a str],
    ) -> Result<Vec<Action>, String> {
        let mut actions = vec![];
        let mut scope = bound.to_vec();
        let mut locals: Vec<(&str, i64)> = vec![];
        loop {
            if self.peek("self") {
                let state = self.binder(true, &scope)?;
                self.expect("{ set")?;
                self.expect(state)?;
                self.expect(".")?;
                self.expect(field)?;
                self.contiguous("<-", "< -")?;
                self.expect(state)?;
                self.expect(".")?;
                self.expect(field)?;
                self.expect("+")?;
                let value = if let Some(&(_, n)) = locals.iter().find(|&&(name, _)| self.peek(name))
                {
                    self.tokens.next();
                    n
                } else {
                    self.number()?
                };
                self.expect("; } ) ;")?;
                actions.push(Action::Add(value));
            } else if self.peek("val") {
                self.expect("val int")?;
                let local = self.name(false, &scope)?;
                self.expect("= await self .")?;
                let helper = helper.ok_or_else(|| invalid(self.at()))?;
                self.expect(helper)?;
                self.expect("(")?;
                let value = self.number()?;
                self.expect(") ;")?;
                // Only a checked identity body is eligible for this fold.
                // The value is known, but the await is still a commit point.
                scope.push(local);
                locals.push((local, value));
                actions.push(Action::Await(0));
            } else if self.peek("await") {
                self.expect("await process . sleep_async (")?;
                let at = self.at();
                let ms = self.number()?;
                if !(1..=86_400_000).contains(&ms) {
                    return Err(invalid(at));
                }
                self.expect(") ;")?;
                actions.push(Action::Await(ms));
            } else {
                actions.push(if self.peek("throw") {
                    Action::Throw(self.reason()?)
                } else {
                    self.expect("return ;")?;
                    Action::Return
                });
                self.expect("fi")?;
                return Ok(actions);
            }
        }
    }

    fn program(mut self) -> Result<Program, String> {
        self.expect("define serial actor")?;
        let actor = self.name(true, &[])?;
        self.expect("as state { let int")?;
        let field = self.name(false, &[])?;
        self.expect("=")?;
        let initial = self.number()?;
        self.expect("; } susp")?;
        let helper = if self.peek("fnc") {
            self.expect("fnc")?;
            let name = self.name(false, &[field])?;
            self.expect("( int")?;
            let arg = self.name(false, &[])?;
            self.expect(") : int { return")?;
            self.expect(arg)?;
            self.expect("; } susp")?;
            Some(name)
        } else {
            None
        };
        self.expect("receive ( ActorMail < int >")?;
        let mail = self.name(false, &[])?;
        self.expect(") : void using state . read , state . write { val int")?;
        let key = self.name(false, &[mail])?;
        self.expect("=")?;
        self.expect(mail)?;
        self.expect(". value ;")?;
        let mut clauses = vec![];
        while !self.peek("return") {
            if self.peek("if") {
                self.expect("if")?;
                self.expect(key)?;
                self.expect("eq")?;
                let value = self.number()?;
                self.expect("do")?;
                clauses.push(Clause::When(value, self.body(field, helper, &[mail, key])?));
            } else {
                self.expect("stdio . println ( to_string (")?;
                let state = self.binder(false, &[mail, key])?;
                self.expect(state)?;
                self.expect(".")?;
                self.expect(field)?;
                self.expect(") ) ) ;")?;
                clauses.push(Clause::Print);
            }
        }
        self.expect("return ; } end pub fnc main ( ) : int { val")?;
        let child = self.name(false, &[])?;
        self.expect("= spawn")?;
        self.expect(actor)?;
        self.expect("( ) ;")?;
        let mut messages = vec![];
        while self.peek(child) && messages.len() < 64 {
            self.expect(child)?;
            self.expect(". send (")?;
            messages.push(self.number()?);
            self.expect(") ;")?;
        }
        if messages.is_empty() {
            return Err(invalid(self.at()));
        }
        self.expect("return 0 ; }")?;
        if self.tokens.next().is_some() {
            return Err(invalid(self.text.len()));
        }
        Ok(Program {
            initial,
            clauses,
            messages,
        })
    }
}

fn parse(source: &str) -> Result<Program, String> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(invalid(MAX_SOURCE_BYTES));
    }
    if let Some(at) = source.bytes().position(|b| matches!(b, 0 | 27 | 127)) {
        return Err(invalid(at));
    }
    let text = without_block_comments(source).map_err(|e| e.to_string())?;
    let mut words = Vec::new();
    for (kind, span) in Kind::lexer(&text).spanned() {
        let word = &text[span.clone()];
        if words.len() >= MAX_TOKENS || (kind.is_err() && !matches!(word, "|" | "\"" | "!")) {
            return Err(invalid(span.start));
        }
        // String bodies retain their spelling, including primitive type aliases.
        let word = if words.last().is_some_and(|&(w, _, _)| w == "\"") {
            word
        } else {
            canonical(word)
        };
        words.push((word, span.start, kind.ok()));
    }
    Parser {
        text: &text,
        tokens: words.into_iter().peekable(),
    }
    .program()
}

pub fn compile(source: &str) -> Result<Vec<u8>, String> {
    emit::object(parse(source)?)
}
