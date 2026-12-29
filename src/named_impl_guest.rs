//! Compile resolved method calls with an already lowered integer receiver.
//! This profile takes independently checked source pins from the host. It
//! cannot authenticate publishers, infer receiver layouts or execute an init.
use crate::lexer::{lex, Tok};
use crate::named_impl::{CallSite, Candidate, Obligation};
use crate::{compile_with_imports, sha256::sha256, Diagnostic, SOURCE_CAP};
use std::path::Path;

/// The artifact digest in the candidate covers the exact UTF-8 source bytes.
/// The host must verify the method, receiver layout, ABI and proof together.
#[derive(Clone)]
pub struct ScalarPin<'a> {
    pub goal: &'a Obligation,
    pub method: &'a str,
    pub candidate: &'a Candidate,
    pub source: &'a str,
}

fn verify_call<'a>(site: &'a CallSite, pin: &ScalarPin<'_>) -> Result<&'a str, Diagnostic> {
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
    Ok(symbol)
}

/// One call from the lexical planner, paired with its independently checked inputs.
pub struct ScalarCall<'a> {
    pub site: &'a CallSite,
    pub receiver: i64,
    pub pin: ScalarPin<'a>,
}

/// Link an ordered sequence of checked sites into one guest. The harness
/// returns the last value. Earlier calls still execute, including any traps.
/// No user-supplied path, local alias or receiver spelling enters generated code.
pub fn compile_calls(calls: &[ScalarCall<'_>]) -> Result<Vec<u8>, Diagnostic> {
    if calls.is_empty() || calls.len() > 16 {
        return Err(Diagnostic::new(
            Default::default(),
            "E_SOURCE_LIMIT",
            "expected 1 to 16 scalar calls",
        ));
    }
    let mut entry = String::new();
    let mut body = String::from("pub fnc main(): int {");
    let mut sources = std::collections::BTreeMap::new();
    for (i, call) in calls.iter().enumerate() {
        let symbol = verify_call(call.site, &call.pin)?;
        let file = format!("provider{i}.atto");
        sources.insert(Path::new("checked").join(&file), call.pin.source);
        entry.push_str(&format!("import fnc {symbol} as selected{i} from './{file}';\n"));
        body.push_str(&format!("val result{i} = selected{i}({});", call.receiver));
    }
    entry.push_str(&body);
    entry.push_str(&format!("return result{}; }}", calls.len() - 1));
    compile_with_imports(&entry, Path::new("checked/main.atto"), |path| {
        sources
            .get(path)
            .map(|s| s.to_string())
            .ok_or_else(|| std::io::ErrorKind::NotFound.into())
    })
}

pub fn compile_call(site: &CallSite, receiver: i64, pin: ScalarPin<'_>) -> Result<Vec<u8>, Diagnostic> {
    compile_calls(&[ScalarCall { site, receiver, pin }])
}
/// A single prechecked receiver and method for the scalar AOT profile.
/// The host supplies concrete type and ABI information once per method.
/// Source order and provider order need not agree.
pub struct CheckedMethod<'a> {
    pub receiver: &'a str,
    pub value: i64,
    pub method: &'a str,
    pub registry: &'a crate::named_impl::Registry,
    pub providers: &'a [ScalarPin<'a>],
}

/// Compile a bounded sequence of explicit impl imports and executable blocks.
/// As in compile_calls, the harness returns the final observed scalar. No
/// initialization, receiver construction or arbitrary expressions are implied.
pub fn compile_scoped_source(
    source: &str,
    views: &[&crate::static_import_graph::ExportView],
    checked: &CheckedMethod<'_>,
) -> Result<Vec<u8>, Diagnostic> {
    use crate::import_v2::{parse_mixed, Kind, Source};
    use crate::static_import_graph::{valid_component, Origin};
    let error = |code, message| Diagnostic::new(Default::default(), code, message);
    if source.len() > SOURCE_CAP || views.len() > 16 || checked.providers.len() > 256 {
        return Err(error(
            "E_SOURCE_LIMIT",
            "scoped source or environment exceeds budget",
        ));
    }
    if !valid_component(checked.receiver) || !valid_component(checked.method) {
        return Err(error("E_IMPL_ID", "invalid checked receiver or method"));
    }
    let tokens = lex(source)?;
    let mut scope = crate::named_impl::LexicalScope::default();
    let mut i = 0;
    while matches!(&tokens[i].tok, Tok::Ident(s) if s == "import") {
        let (import, next) = parse_mixed(&tokens, i + 1)?;
        let Source::Package(name) = &import.source else {
            return Err(error("E_IMPORT_PATH", "expected a pinned package"));
        };
        if import
            .selectors
            .iter()
            .any(|s| s.kind != Kind::Impl || s.binding == checked.receiver)
        {
            return Err(error(
                "E_IMPORT_KIND",
                "expected explicit implementation bindings distinct from the receiver",
            ));
        }
        let mut found = views
            .iter()
            .copied()
            .filter(|view| matches!(view.origin(), Origin::External(id) if id.name() == name));
        let view = found
            .next()
            .ok_or_else(|| error("E_UNBOUND", "package not in verified views"))?;
        if found.next().is_some() {
            return Err(error(
                "E_AMBIGUOUS",
                "multiple views for implementation package",
            ));
        }
        scope.import(&import, view)?;
        i = next;
    }
    let body = &tokens[i..];
    // This profile has one immutable receiver. Do not silently reinterpret
    // code that shadows it, uses a free-standing activation or runs an init.
    let mut depth = 0usize;
    for (i, token) in body.iter().enumerate() {
        match &token.tok {
            Tok::Eof => break,
            Tok::LBrace => depth += 1,
            Tok::RBrace if depth > 0 => depth -= 1,
            Tok::Ident(s) if s == "block" => {}
            Tok::Ident(s) if s == "let" && depth > 0 => {
                if matches!(body.get(i+1).map(|t| &t.tok), Some(Tok::Ident(n)) if n == checked.receiver)
                {
                    return Err(Diagnostic::new(
                        token.pos,
                        "E_DUPLICATE",
                        "cannot shadow the checked receiver",
                    ));
                }
            }
            Tok::Ident(s) if s == "init" => {
                return Err(Diagnostic::new(
                    token.pos,
                    "E_UNSUPPORTED",
                    "init requires the initialization pipeline",
                ))
            }
            _ if depth == 0 => {
                return Err(Diagnostic::new(
                    token.pos,
                    "E_SYNTAX",
                    "expected an executable block",
                ))
            }
            _ => {}
        }
    }
    let sites = scope.plan_calls(body, |pos, receiver, method| {
        if receiver != checked.receiver || method != checked.method {
            return Err(Diagnostic::new(
                pos,
                "E_UNBOUND",
                "unknown checked receiver or method",
            ));
        }
        Ok(checked.registry)
    })?;
    let calls = sites
        .iter()
        .map(|site| {
            let mut pins = checked.providers.iter().filter(|pin| {
                pin.method == site.method && site.evidence.matches_pin(pin.goal, pin.candidate)
            });
            let pin = pins.next().ok_or_else(|| {
                Diagnostic::new(
                    site.pos,
                    "E_IMPL_ABI",
                    "missing selected implementation pin",
                )
            })?;
            if pins.next().is_some() {
                return Err(Diagnostic::new(
                    site.pos,
                    "E_AMBIGUOUS",
                    "duplicate selected implementation pin",
                ));
            }
            Ok(ScalarCall {
                site,
                receiver: checked.value,
                pin: pin.clone(),
            })
        })
        .collect::<Result<Vec<_>, Diagnostic>>()?;
    compile_calls(&calls)
}
