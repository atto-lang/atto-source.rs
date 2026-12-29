//! Compile one resolved method call with an already lowered integer receiver.
//! This profile takes independently checked source pins from the host. It
//! cannot authenticate publishers, infer receiver layouts or execute an init.
use crate::lexer::{lex, Tok};
use crate::named_impl::{CallSite, Candidate, Obligation};
use crate::{compile_with_imports, sha256::sha256, Diagnostic, SOURCE_CAP};
use std::path::Path;

/// The artifact digest in the candidate covers the exact UTF-8 source bytes.
/// The host must verify the method, receiver layout, ABI and proof together.
pub struct ScalarPin<'a> {
    pub goal: &'a Obligation,
    pub method: &'a str,
    pub candidate: &'a Candidate,
    pub source: &'a str,
}

pub fn compile_call(site: &CallSite, receiver: i64, pin: ScalarPin<'_>) -> Result<Vec<u8>, Diagnostic> {
    let mismatch = || Diagnostic::new(site.pos, "E_IMPL_ABI", "method, implementation or source pin mismatch");
    if site.method != pin.method
        || !site.evidence.matches_pin(pin.goal, pin.candidate)
        || pin.source.len() > SOURCE_CAP
        || sha256(pin.source.as_bytes()) != pin.candidate.code.artifact
    {
        return Err(mismatch());
    }
    let symbol = site.evidence.direct_symbol(&pin.candidate.code)?;
    if !crate::static_import_graph::valid_component(symbol) {
        return Err(mismatch());
    }
    // Restrict this profile to a single exported synchronous (int) -> int
    // function. Leave parsing and ownership checking to the ordinary linker.
    let tokens = lex(pin.source)?;
    let mut header = lex(&format!("pub fnc {symbol}(int receiver): int {{"))?;
    header.pop();
    if tokens.len() <= header.len()
        || !matches!(&tokens[5].tok, Tok::Ident(name) if crate::static_import_graph::valid_component(name))
        || header.iter().zip(&tokens).enumerate().any(|(i, (a, b))| i != 5 && a.tok != b.tok)
    {
        return Err(mismatch());
    }
    let mut depth = 1usize;
    for (i, token) in tokens.iter().enumerate().skip(header.len()) {
        match token.tok {
            Tok::Eof if depth == 0 && i + 1 == tokens.len() => break,
            _ if depth == 0 => return Err(mismatch()),
            Tok::LBrace => depth += 1,
            Tok::RBrace => depth -= 1,
            _ => {}
        }
    }
    if depth != 0 {
        return Err(mismatch());
    }
    let entry = format!("import fnc {symbol} as selected from './impl.atto'; pub fnc main(): int {{ return selected({receiver}); }}");
    compile_with_imports(&entry, Path::new("checked/main.atto"), |path| {
        if path == Path::new("checked/impl.atto") {
            Ok(pin.source.to_owned())
        } else {
            Err(std::io::ErrorKind::NotFound.into())
        }
    })
}
