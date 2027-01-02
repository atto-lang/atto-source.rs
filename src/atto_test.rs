//! `#[test]`: a function that exists only in a test build, and runs by itself.
//!
//! A test takes no arguments and returns `void`. It passes when it returns, and fails when it
//! stops with an error. Each test becomes a program of its own, so one cannot change another.

use std::cell::RefCell;

use crate::build_config::{self, BuildConfig};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};

type R<T> = Result<T, Diagnostic>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Case {
    /// The name as other code writes it: `Tests.smoke`.
    pub name: String,
    pub pos: Pos,
    /// Where `pub` has to be added before the program's `main` can call a test in a module.
    private_at: Option<Pos>,
}

/// The tests of one source file.
pub struct Tests { source: String, cases: Vec<Case>, main: Option<Pos> }

thread_local! { static FOUND: RefCell<Option<Vec<Case>>> = const { RefCell::new(None) }; }

fn word(t: &[Token], i: usize) -> Option<&str> {
    match t.get(i).map(|t| &t.tok) { Some(Tok::Ident(s)) => Some(s), _ => None }
}

/// Checks the function that `#[test]` at `pos` stands on. Its keywords start at `keywords`.
pub(crate) fn case(t: &[Token], keywords: usize, name: usize, pos: Pos) -> R<Case> {
    let bad = |code, message: &str| Err(Diagnostic::new(pos, code, message));
    let has = |wanted: &[&str]| (keywords..name).any(|i| word(t, i).is_some_and(|w| wanted.contains(&w)));
    if !has(&["fnc"]) { return bad("E_ATTRIBUTE_TARGET", "a test is a 'fnc' of a file or a module"); }
    if has(&["susp", "suspends", "async"]) {
        return bad("E_ATTRIBUTE_UNSUPPORTED", "the browser compiler does not run a suspending test yet");
    }
    let tok = |i: usize| t.get(name + i).map(|t| &t.tok);
    if !(tok(1) == Some(&Tok::LParen) && tok(2) == Some(&Tok::RParen)
        && matches!(tok(3), Some(Tok::Colon | Tok::Arrow)) && word(t, name + 4) == Some("void")) {
        return bad("E_TEST_SIGNATURE", "a test takes no arguments and returns void: fnc name(): void");
    }
    let mut path = Vec::new();
    for i in 0..name {
        let Some(kind @ ("module" | "class" | "struct" | "trait" | "interface" | "actor" | "supervisor")) = word(t, i) else { continue };
        if i == 0 || !matches!(word(t, i - 1), Some("define" | "pub" | "serial" | "isolated" | "shared" | "untrusted" | "durable"
            | "persistent" | "abstract" | "sealed" | "structural")) { continue; }
        let from = i + 1 + usize::from(kind == "actor");
        if crate::namespace_units::skip_body(t, from, kind) <= name { continue; }
        if kind != "module" { return bad("E_ATTRIBUTE_TARGET", "a test is a 'fnc' of a file or a module"); }
        path.extend(word(t, i + 1).map(str::to_owned));
    }
    let public = keywords > 0 && word(t, keywords - 1) == Some("pub");
    let private_at = (!path.is_empty() && !public).then(|| t[keywords].pos);
    path.extend(word(t, name).map(str::to_owned));
    Ok(Case { name: path.join("."), pos: t[name].pos, private_at })
}

/// The lexer found a test that belongs to this build.
pub(crate) fn found(case: Case) {
    FOUND.with(|f| if let Some(list) = f.borrow_mut().as_mut() { list.push(case); });
}

/// `config` for a test build.
fn test_build(config: &BuildConfig) -> BuildConfig {
    let mut config = config.clone();
    config.test = true;
    config
}

/// Finds the tests in `source`, as a test build with this configuration sees it.
pub fn find(source: &str, config: &BuildConfig) -> R<Tests> {
    struct Stop;
    impl Drop for Stop { fn drop(&mut self) { FOUND.with(|f| *f.borrow_mut() = None); } }
    let _stop = Stop;
    FOUND.with(|f| *f.borrow_mut() = Some(Vec::new()));
    let tokens = build_config::with(test_build(config), || crate::lexer::scan(source))?;
    let cases = FOUND.with(|f| f.borrow_mut().take()).unwrap_or_default();
    for (i, case) in cases.iter().enumerate() {
        if cases[..i].iter().any(|c| c.name == case.name) {
            return Err(Diagnostic::new(case.pos, "E_DUPLICATE", format!("the test '{}' is declared twice", case.name)));
        }
    }
    let mut main = None;
    let mut i = 0;
    while i < tokens.len() {
        if word(&tokens, i) == Some("module") && i > 0 && matches!(word(&tokens, i - 1), Some("define" | "pub")) {
            i = crate::namespace_units::skip_body(&tokens, i + 1, "module").max(i + 1);
            continue;
        }
        if word(&tokens, i) == Some("fnc") && word(&tokens, i + 1) == Some("main")
            && tokens.get(i + 2).is_some_and(|t| t.tok == Tok::LParen) { main = Some(tokens[i + 1].pos); }
        i += 1;
    }
    Ok(Tests { source: source.to_owned(), cases, main })
}

impl Tests {
    pub fn cases(&self) -> &[Case] { &self.cases }

    /// Compiles the program that runs `case`. `compile` gets its source; lines keep their numbers.
    pub fn compile(&self, case: &Case, config: &BuildConfig, compile: impl FnOnce(&str) -> R<Vec<u8>>) -> R<Vec<u8>> {
        let mut source = self.source.clone();
        // The program's own `main` stays, under another name. From the end, so that offsets hold.
        let mut edits: Vec<(Pos, &str)> = self.main.map(|at| (at, "original_")).into_iter().collect();
        edits.extend(case.private_at.map(|at| (at, "pub ")));
        edits.sort_by_key(|(at, _)| std::cmp::Reverse((at.line, at.col)));
        for (at, text) in edits { source.insert_str(crate::library::byte_offset(&self.source, at), text); }
        source.push_str(&format!("\npub fnc main(): int {{ {}(); return 0; }}\n", case.name));
        build_config::with(test_build(config), || compile(&source))
    }
}
