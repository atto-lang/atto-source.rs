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
    let mismatch = || {
        Diagnostic::new(
            site.pos,
            "E_IMPL_ABI",
            "method, implementation or source pin mismatch",
        )
    };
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
        || header
            .iter()
            .zip(&tokens)
            .enumerate()
            .any(|(i, (a, b))| i != 5 && a.tok != b.tok)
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
    let targets = calls
        .iter()
        .map(|call| lower(call.site, &call.pin, call.receiver))
        .collect::<Result<Vec<_>, Diagnostic>>()?;
    emit_calls(&targets, calls.len() - 1)
}

struct DirectCall<'a> {
    source: &'a str,
    symbol: String,
    receiver: i64,
}

fn lower<'a>(
    site: &CallSite,
    pin: &ScalarPin<'a>,
    receiver: i64,
) -> Result<DirectCall<'a>, Diagnostic> {
    Ok(DirectCall {
        source: pin.source,
        symbol: verify_call(site, pin)?.to_owned(),
        receiver,
    })
}

/// Read-only checked call evidence paired with the direct AOT targets.
/// Lifetimes keep the selected provider bytes immutable through emission.
pub struct ScopedPlan<'a> {
    sites: Vec<CallSite>,
    targets: Vec<DirectCall<'a>>,
    result: usize,
}

impl ScopedPlan<'_> {
    pub fn sites(&self) -> &[CallSite] {
        &self.sites
    }
    pub fn result_index(&self) -> usize {
        self.result
    }
    pub fn emit(&self) -> Result<Vec<u8>, Diagnostic> {
        emit_calls(&self.targets, self.result)
    }
}

fn emit_calls(calls: &[DirectCall<'_>], result: usize) -> Result<Vec<u8>, Diagnostic> {
    if result >= calls.len() || calls.len() > 16 {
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
        let symbol = &call.symbol;
        let file = format!("provider{i}.atto");
        sources.insert(Path::new("checked").join(&file), call.source);
        entry.push_str(&format!(
            "import fnc {symbol} as selected{i} from './{file}';\n"
        ));
        body.push_str(&format!("val result{i} = selected{i}({});", call.receiver));
    }
    entry.push_str(&body);
    entry.push_str(&format!("return result{result}; }}"));
    compile_with_imports(&entry, Path::new("checked/main.atto"), |path| {
        sources
            .get(path)
            .map(|s| s.to_string())
            .ok_or_else(|| std::io::ErrorKind::NotFound.into())
    })
}

pub fn compile_call(
    site: &CallSite,
    receiver: i64,
    pin: ScalarPin<'_>,
) -> Result<Vec<u8>, Diagnostic> {
    compile_calls(&[ScalarCall {
        site,
        receiver,
        pin,
    }])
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
    plan_profile(source, views, std::slice::from_ref(checked), false)?.emit()
}

/// Compile explicit impl imports and a scalar pub fnc main(): int entry.
/// The environment provides checked nominal receivers. Source code determines
/// lexical activation, call order and the visible binding returned by main.
pub fn compile_scoped_main(
    source: &str,
    views: &[&crate::static_import_graph::ExportView],
    methods: &[CheckedMethod<'_>],
) -> Result<Vec<u8>, Diagnostic> {
    plan_scoped_main(source, views, methods)?.emit()
}

/// Bind all calls and verify their source and ABI pins before code generation.
pub fn plan_scoped_main<'a>(
    source: &str,
    views: &[&crate::static_import_graph::ExportView],
    methods: &[CheckedMethod<'a>],
) -> Result<ScopedPlan<'a>, Diagnostic> {
    plan_profile(source, views, methods, true)
}

fn plan_profile<'a>(
    source: &str,
    views: &[&crate::static_import_graph::ExportView],
    methods: &[CheckedMethod<'a>],
    entry: bool,
) -> Result<ScopedPlan<'a>, Diagnostic> {
    use crate::import_v2::{parse_mixed, Kind, Source};
    use crate::static_import_graph::{valid_component, Origin};
    let error = |code, message| Diagnostic::new(Default::default(), code, message);
    if source.len() > SOURCE_CAP
        || views.len() > 16
        || methods.is_empty()
        || methods.len() > 32
        || methods.iter().any(|m| m.providers.len() > 256)
    {
        return Err(error(
            "E_SOURCE_LIMIT",
            "scoped source or environment exceeds budget",
        ));
    }
    let mut receivers = Vec::new();
    for (index, checked) in methods.iter().enumerate() {
        if !valid_component(checked.receiver) || !valid_component(checked.method) {
            return Err(error("E_IMPL_ID", "invalid checked receiver or method"));
        }
        for prior in methods[..index]
            .iter()
            .filter(|m| m.receiver == checked.receiver)
        {
            if prior.method == checked.method {
                return Err(error(
                    "E_AMBIGUOUS",
                    "duplicate checked receiver and method",
                ));
            }
            if prior.value != checked.value
                || prior.registry.receiver() != checked.registry.receiver()
            {
                return Err(error(
                    "E_IMPL_ID",
                    "inconsistent receiver identity or representation",
                ));
            }
        }
        receivers.push(checked.receiver);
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
            .any(|s| s.kind != Kind::Impl || receivers.contains(&s.binding.as_str()))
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
    let mut body = &tokens[i..];
    if entry {
        let header = lex("pub fnc main(): int {")?;
        let n = header.len() - 1;
        if body.len() < n + 2
            || !body[..n].iter().zip(&header).all(|(a, b)| a.tok == b.tok)
            || body[body.len() - 2].tok != Tok::RBrace
        {
            return Err(Diagnostic::new(
                tokens[i].pos,
                "E_SYNTAX",
                "expected a scalar main entry",
            ));
        }
        body = &body[n..body.len() - 2];
    }
    let lookup = |pos, receiver: &str, method: &str| {
        methods
            .iter()
            .find(|m| m.receiver == receiver && m.method == method)
            .ok_or_else(|| Diagnostic::new(pos, "E_UNBOUND", "unknown checked receiver or method"))
    };
    let (sites, returned) = scope.plan_inner(
        body,
        |pos, receiver, method| Ok(lookup(pos, receiver, method)?.registry),
        Some((entry, &receivers)),
    )?;
    let calls = sites
        .iter()
        .map(|site| {
            let checked = lookup(site.pos, &site.receiver, &site.method)?;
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
            lower(site, pin, checked.value)
        })
        .collect::<Result<Vec<_>, Diagnostic>>()?;
    if calls.is_empty() {
        return Err(error("E_SOURCE_LIMIT", "expected at least one scalar call"));
    }
    let result = returned.unwrap_or(calls.len() - 1);
    Ok(ScopedPlan {
        sites,
        targets: calls,
        result,
    })
}
