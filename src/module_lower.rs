//! Bounded single-source nominal-module lowering for the browser compiler.
//!
//! This is NOT a cross-file importer or a runtime module object. Only direct
//! module-qualified calls to declared file-local functions are rewritten to
//! unforgeable names before the ordinary typed frontend and Wasm emitter.
//! Private members are inaccessible from other scopes, and any unsupported
//! declaration / first-class module expression fails without a guest artifact.
use std::collections::{BTreeMap, BTreeSet};

use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};

type R<T> = Result<T, Diagnostic>;
const PREFIX: &str = "__atto_internal_module_";
const MAX_MODULES: usize = 64;
const MAX_MEMBERS: usize = 128;
const MAX_NAME: usize = 64;

pub(crate) fn member_name(owner: &str, name: &str) -> String {
    format!("{PREFIX}{}_{}_{}_{}", owner.len(), owner, name.len(), name)
}

/// The names of actors as a host sees them: without the internal name of the
/// file they are in, unless two of them would then be the same.
pub(crate) fn host_names<'a>(symbols: impl Iterator<Item = &'a str>) -> Vec<String> {
    let names: Vec<(&str, String)> = symbols.map(|symbol| (symbol, match split_member(symbol) {
        Some((owner, name, "")) if owner.starts_with(crate::linker::MODULE_ID) => name.to_owned(),
        Some((owner, name, "")) => format!("{owner}.{name}"),
        _ => symbol.to_owned(),
    })).collect();
    let twice = |name: &str| names.iter().filter(|(_, other)| other == name).count() > 1;
    names.iter().map(|(symbol, name)| if twice(name) { (*symbol).to_owned() } else { name.clone() }).collect()
}

/// The module of a generated member name, and what follows that name.
fn split_member(symbol: &str) -> Option<(&str, &str, &str)> {
    fn part(s: &str) -> Option<(&str, &str)> {
        let (len, rest) = s.split_once('_')?;
        let len = len.parse::<usize>().ok()?;
        Some((rest.get(..len)?, rest.get(len..)?))
    }
    let (owner, rest) = part(symbol.strip_prefix(PREFIX)?)?;
    let (name, rest) = part(rest.strip_prefix('_')?)?;
    Some((owner, name, rest))
}

/// The name that the author gave to a declaration, also if it was generated.
pub(crate) fn own_name(symbol: &str) -> &str { split_member(symbol).map_or(symbol, |(_, name, _)| name) }

pub(crate) fn member_owner(symbol: &str) -> Option<&str> { split_member(symbol).map(|(owner, _, _)| owner) }

/// Undo `member_name` wherever it occurs in `text`: `module.member`, as the
/// author wrote it. For reports only; never feed the result back to a linker.
pub(crate) fn written_name(text: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(at) = rest.find(PREFIX) {
        out.push_str(&rest[..at]);
        match split_member(&rest[at..]) {
            Some((owner, name, tail)) => {
                out.push_str(owner);
                out.push('.');
                out.push_str(name);
                rest = tail;
            }
            None => { out.push_str(PREFIX); rest = &rest[at + PREFIX.len()..]; }
        }
    }
    out.push_str(rest);
    out
}

#[derive(Clone)]
struct Member {
    generated: String,
    public: bool,
    class: bool,
    /// A `define const`. The checker resolves a bare name, which a local may
    /// hide; `Owner.name` is rewritten here.
    constant: bool,
}
#[derive(Default)]
struct Module {
    members: BTreeMap<String, Member>,
}
/// Checked file-local module symbol collected before lowering removes its body.
/// This is NOT a cross-file export or linker grant.
#[derive(Clone, Debug)]
pub struct ModuleDecl {
    pub name: String,
    pub inline_public: bool,
    pub pos: Pos,
}
pub struct Lowered {
    pub tokens: Vec<Token>,
    pub modules: Vec<ModuleDecl>,
    /// First token that belongs to no module, if any.
    pub(crate) outside: Option<Pos>,
}

fn word(tokens: &[Token], i: usize, expected: &str) -> bool {
    matches!(tokens.get(i).map(|t| &t.tok), Some(Tok::Ident(s)) if s == expected)
}
fn ident(tokens: &[Token], i: usize, what: &str) -> R<String> {
    match tokens.get(i) {
        Some(Token {
            tok: Tok::Ident(s),
            pos: _,
        }) if !s.is_empty()
            && (s.len() <= MAX_NAME || crate::extension_methods::is_generated(s)) && !matches!(s.as_str(), "as" | "end" | "pub" | "fnc" | "define" | "module") => {
            Ok(s.clone())
        }
        Some(token) => Err(Diagnostic::new(
            token.pos,
            "E_SYNTAX",
            format!("invalid {what} (maximum {MAX_NAME} UTF-8 bytes)"),
        )),
        None => Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_EOF", format!("missing {what}"))),
    }
}
fn unsupported(pos: Pos, message: &str) -> Diagnostic {
    Diagnostic::new(pos, "E_UNSUPPORTED", message)
}

/// Return token text with file-local declarations flattened, retaining each
/// original token's source position for normal parser/typechecker diagnostics.
pub fn lower(toks: Vec<Token>) -> R<Vec<Token>> {
    Ok(lower_with_manifest(toks)?.tokens)
}

/// Returns exact checked module declarations alongside flattened member tokens,
/// so exports cannot accidentally bind an imported or forged module name.
pub fn lower_with_manifest(toks: Vec<Token>) -> R<Lowered> {
    if !toks.iter().any(|t| matches!(&t.tok, Tok::Ident(s) if s == "module")) {
        return Ok(Lowered {
            outside: toks.iter().find(|t| t.tok != Tok::Eof).map(|t| t.pos),
            tokens: toks,
            modules: vec![],
        });
    }
    let mut toks = crate::module_names::join(toks, [])?;
    crate::module_names::define_actors(&mut toks);
    // Mangled declarations cannot be impersonated by user code, including
    // declarations that occur before the modules themselves.
    for token in &toks {
        if let Tok::Ident(name) = &token.tok {
            if name.starts_with(PREFIX) {
                return Err(Diagnostic::new(
                    token.pos,
                    "E_RESERVED",
                    "reserved internal module symbol cannot appear in source",
                ));
            }
        }
    }

    let mut modules = BTreeMap::<String, Module>::new();
    let mut declarations: Vec<ModuleDecl> = vec![];
    let mut expanded = Vec::<(Token, Option<String>)>::new();
    let (mut i, mut braces) = (0usize, 0usize);

    while i < toks.len() {
        let inline_public = braces == 0 && word(&toks, i, "define") && word(&toks, i + 1, "pub") && word(&toks, i + 2, "module");
        if braces == 0 && word(&toks, i, "define") && (word(&toks, i + 1, "module") || inline_public) {
            let pos = toks[i].pos;
            let name_index = if inline_public { i + 3 } else { i + 2 };
            if modules.len() >= MAX_MODULES {
                return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "too many modules"));
            }
            let owner = ident(&toks, name_index, "module name")?;
            let braced = toks.get(name_index + 1).map(|t| &t.tok) == Some(&Tok::LBrace);
            if !braced && !word(&toks, name_index + 1, "as") {
                return Err(Diagnostic::new(
                    toks[name_index].pos,
                    "E_SYNTAX",
                    "file-local module must start with 'define [pub] module Name as' or 'define [pub] module Name {'",
                ));
            }
            if modules.contains_key(&owner) {
                return Err(Diagnostic::new(pos, "E_DUPLICATE", format!("duplicate module '{owner}'")));
            }
            i = name_index + 2;
            let mut module = Module::default();
            while !(if braced { toks.get(i).map(|t| &t.tok) == Some(&Tok::RBrace) } else { word(&toks, i, "end") }) {
                let Some(current) = toks.get(i) else {
                    return Err(Diagnostic::new(pos, "E_EOF", "unterminated module"));
                };
                if current.tok == Tok::Eof {
                    return Err(Diagnostic::new(pos, "E_EOF", "unterminated module"));
                }
                if current.tok == Tok::CheckedFileExport {
                    return Err(Diagnostic::new(current.pos, "E_SCOPE", "export directives must be file-level"));
                }
                if module.members.len() >= MAX_MEMBERS {
                    return Err(Diagnostic::new(current.pos, "E_SOURCE_LIMIT", "module member budget exceeded"));
                }
                let member_start = i;
                // `define [pub] class Name as ... end`: flattened to a mangled
                // top-level class; references are rewritten below. A struct,
                // enum, trait, interface or actor is the same kind of member.
                // Both `define pub class` and `pub define class` spellings.
                let serial = |at| usize::from(word(&toks, at, "serial") && word(&toks, at + 1, "actor"));
                let nominal = |at| ["class", "struct", "enum", "trait", "interface", "actor"].iter().any(|kind| word(&toks, at + serial(at), kind));
                let define_pub = word(&toks, i, "define") && word(&toks, i + 1, "pub") && nominal(i + 2);
                let pub_define = word(&toks, i, "pub") && word(&toks, i + 1, "define") && nominal(i + 2);
                let class_public = define_pub || pub_define;
                if class_public || (word(&toks, i, "define") && nominal(i + 1)) {
                    let kind_at = if class_public { i + 2 } else { i + 1 };
                    let name_at = kind_at + serial(kind_at) + 1;
                    let class_name = ident(&toks, name_at, "module class name")?;
                    if module.members.contains_key(&class_name) {
                        return Err(Diagnostic::new(
                            toks[name_at].pos,
                            "E_DUPLICATE",
                            format!("duplicate module member '{owner}.{class_name}'"),
                        ));
                    }
                    // Variants are names of the enum, not uses of a sibling of
                    // that name. The types of their fields are uses.
                    let whole = word(&toks, name_at - 1, "enum").then(|| crate::enum_scope::own_names(&toks, name_at)).flatten();
                    let (known_end, own) = whole.map_or((None, BTreeSet::new()), |(end, own)| (Some(end), own));
                    let (mut close, mut depth) = (known_end.unwrap_or(name_at + 1), 0usize);
                    while known_end.is_none() {
                        match toks.get(close).map(|t| &t.tok) {
                            Some(Tok::LBrace) => depth += 1,
                            Some(Tok::RBrace) => depth = depth.saturating_sub(1),
                            Some(Tok::Eof) | None => {
                                return Err(Diagnostic::new(toks[name_at].pos, "E_EOF", "unterminated module class"))
                            }
                            _ => {}
                        }
                        if depth == 0 && word(&toks, close, "end") {
                            close += 1;
                            break;
                        }
                        close += 1;
                    }
                    let generated = member_name(&owner, &class_name);
                    // Emit the frontend's canonical `pub define class` order.
                    let mut head: Vec<Token> = toks[member_start..name_at].to_vec();
                    if define_pub {
                        head.swap(0, 1);
                    }
                    for token in head {
                        expanded.push((token, Some(owner.clone())));
                    }
                    for (index, original) in toks[name_at..close].iter().enumerate() {
                        let mut token = original.clone();
                        if index == 0 {
                            token.tok = Tok::Ident(generated.clone());
                        }
                        let scope = if own.contains(&(name_at + index)) { String::new() } else { owner.clone() };
                        expanded.push((token, Some(scope)));
                    }
                    module.members.insert(class_name, Member { generated, public: class_public, class: true, constant: false });
                    i = close;
                    continue;
                }
                let pair = |at: usize, a: &str, b: &str| word(&toks, at, a) && word(&toks, at + 1, b);
                let shown = pair(i, "define", "pub") && word(&toks, i + 2, "const") || word(&toks, i, "pub") && pair(i + 1, "define", "const");
                if shown || pair(i, "define", "const") {
                    let stops = |at: &usize| matches!(toks[*at].tok, Tok::Assign | Tok::Semi | Tok::Eof) || word(&toks, *at, "as");
                    let name_at = (i..toks.len()).find(stops).unwrap_or(toks.len()) - 1;
                    let close = (name_at..toks.len()).find(|&at| matches!(toks[at].tok, Tok::Semi | Tok::Eof)).unwrap_or(toks.len());
                    if toks.get(close).is_none_or(|t| t.tok == Tok::Eof) {
                        return Err(Diagnostic::new(toks[i].pos, "E_EOF", "unterminated module constant"));
                    }
                    let name = ident(&toks, name_at, "module constant name")?;
                    let generated = member_name(&owner, &name);
                    for (at, original) in toks.iter().enumerate().take(close + 1).skip(i) {
                        let mut token = original.clone();
                        if at == name_at { token.tok = Tok::Ident(generated.clone()); }
                        expanded.push((token, Some(owner.clone())));
                    }
                    let member = Member { generated, public: shown, class: false, constant: true };
                    if module.members.insert(name.clone(), member).is_some() {
                        return Err(Diagnostic::new(toks[name_at].pos, "E_DUPLICATE", format!("duplicate module member '{owner}.{name}'")));
                    }
                    i = close + 1;
                    continue;
                }
                let public = word(&toks, i, "pub");
                if public {
                    i += 1;
                }
                if !word(&toks, i, "fnc") {
                    return Err(unsupported(
                        toks[i].pos,
                        "a module holds functions, constants, classes, structs, enums, traits, interfaces and actors here",
                    ));
                }
                i += 1;
                let name_at = i;
                let name = ident(&toks, i, "module function name")?;
                i += 1;
                // A generic parameter list stays attached to the flattened
                // function; the ordinary frontend checks and instantiates it.
                if toks.get(i).map(|t| &t.tok) == Some(&Tok::Lt) {
                    let mut depth = 0usize;
                    while let Some(token) = toks.get(i) {
                        match token.tok {
                            Tok::Lt => depth += 1,
                            Tok::Gt => {
                                depth -= 1;
                                if depth == 0 {
                                    i += 1;
                                    break;
                                }
                            }
                            Tok::LParen | Tok::LBrace | Tok::Semi | Tok::Eof => break,
                            _ => {}
                        }
                        i += 1;
                    }
                }
                if toks.get(i).map(|t| &t.tok) != Some(&Tok::LParen) {
                    return Err(unsupported(
                        toks[i.min(toks.len() - 1)].pos,
                        "generic or non-function module members need a full module linker",
                    ));
                }
                if module.members.contains_key(&name) {
                    return Err(Diagnostic::new(
                        toks[name_at].pos,
                        "E_DUPLICATE",
                        format!("duplicate module member '{owner}.{name}'"),
                    ));
                }
                // Only brace-bodied methods in this first executable module
                // profile: no false assumption about nested end-delimiters.
                let mut header = i;
                while header < toks.len()
                    && toks[header].tok != Tok::LBrace
                    && toks[header].tok != Tok::Eof
                    && toks[header].tok != Tok::RBrace
                    && !word(&toks, header, "end")
                {
                    header += 1;
                }
                if toks.get(header).map(|t| &t.tok) != Some(&Tok::LBrace) {
                    return Err(unsupported(toks[i].pos, "only braced module function bodies are executable"));
                }
                let (mut close, mut depth) = (header + 1, 1usize);
                while depth > 0 {
                    match toks.get(close).map(|t| &t.tok) {
                        Some(Tok::LBrace) => depth += 1,
                        Some(Tok::RBrace) => depth -= 1,
                        Some(Tok::Eof) | None => {
                            return Err(Diagnostic::new(toks[header].pos, "E_EOF", "unterminated module function body"))
                        }
                        _ => {}
                    }
                    if depth > 128 {
                        return Err(Diagnostic::new(
                            toks[header].pos,
                            "E_NESTING",
                            "module function nesting exceeds 128",
                        ));
                    }
                    close += 1;
                }
                let generated = member_name(&owner, &name);
                for (index, original) in toks[member_start..close].iter().enumerate() {
                    let mut token = original.clone();
                    if member_start + index == name_at {
                        token.tok = Tok::Ident(generated.clone());
                    }
                    expanded.push((token, Some(owner.clone())));
                }
                module.members.insert(name, Member { generated, public, class: false, constant: false });
                i = close;
            }
            i += 1; // consume the module's own 'end' or closing brace
            declarations.push(ModuleDecl {
                name: owner.clone(),
                inline_public,
                pos,
            });
            modules.insert(owner, module);
            continue;
        }
        match toks[i].tok {
            Tok::LBrace => braces += 1,
            Tok::RBrace => braces = braces.saturating_sub(1),
            _ => {}
        }
        expanded.push((toks[i].clone(), None));
        i += 1;
    }
    if modules.is_empty() {
        return Ok(Lowered {
            outside: toks.iter().find(|t| t.tok != Tok::Eof).map(|t| t.pos),
            tokens: toks,
            modules: vec![],
        }); // Normal class/actor syntax remains untouched.
    }

    let outside = expanded.iter().find(|(t, scope)| scope.is_none() && t.tok != Tok::Eof).map(|(t, _)| t.pos);
    // Unqualified sibling function calls inside their own module (`a()` in
    // `define module M as fnc a() ... pub fnc b() { return a(); } end`).
    // Conservative: a name is rewritten only when EVERY unqualified use of it
    // inside that module is a direct call, so a local binding, parameter or
    // closure that shadows the name is never captured by the module member.
    let mut shadowed = std::collections::BTreeSet::<(String, String)>::new();
    for (k, (token, scope)) in expanded.iter().enumerate() {
        let (Tok::Ident(name), Some(scope)) = (&token.tok, scope) else { continue };
        let after_dot = k > 0 && expanded[k - 1].0.tok == Tok::Dot;
        let call = expanded.get(k + 1).map(|x| &x.0.tok) == Some(&Tok::LParen);
        if !after_dot && !call {
            shadowed.insert((scope.clone(), name.clone()));
        }
    }
    let mut out = Vec::with_capacity(expanded.len());
    let mut i = 0;
    while i < expanded.len() {
        if let (Tok::Ident(name), Some(scope)) = (&expanded[i].0.tok, expanded[i].1.as_ref()) {
            let after_dot = i > 0 && expanded[i - 1].0.tok == Tok::Dot;
            let call = expanded.get(i + 1).map(|x| &x.0.tok) == Some(&Tok::LParen);
            if !after_dot && call && !shadowed.contains(&(scope.clone(), name.clone())) {
                if let Some(member) = modules.get(scope).and_then(|m| m.members.get(name)).filter(|m| !m.class && !m.constant) {
                    out.push(Token { tok: Tok::Ident(member.generated.clone()), pos: expanded[i].0.pos });
                    i += 1;
                    continue;
                }
            }
        }
        // Unqualified reference to a sibling class inside its own module.
        if let (Tok::Ident(name), Some(scope)) = (&expanded[i].0.tok, expanded[i].1.as_ref()) {
            let after_dot = i > 0 && expanded[i - 1].0.tok == Tok::Dot;
            if !after_dot {
                if let Some(member) = modules.get(scope).and_then(|m| m.members.get(name)).filter(|m| m.class) {
                    out.push(Token { tok: Tok::Ident(member.generated.clone()), pos: expanded[i].0.pos });
                    i += 1;
                    continue;
                }
            }
        }
        // `Owner.Class` in a type, constructor or static position.
        if let (Tok::Ident(owner), Some(Tok::Dot), Some(Tok::Ident(member))) = (
            &expanded[i].0.tok,
            expanded.get(i + 1).map(|x| &x.0.tok),
            expanded.get(i + 2).map(|x| &x.0.tok),
        ) {
            let after_dot = i > 0 && expanded[i - 1].0.tok == Tok::Dot;
            if let Some(found) = modules.get(owner).and_then(|m| m.members.get(member)).filter(|m| m.class) {
                if !after_dot {
                    if !found.public && expanded[i].1.as_deref() != Some(owner.as_str()) {
                        return Err(Diagnostic::new(
                            expanded[i].0.pos,
                            "E_PRIVATE",
                            format!("private module class '{owner}.{member}' is not externally accessible"),
                        ));
                    }
                    out.push(Token { tok: Tok::Ident(found.generated.clone()), pos: expanded[i].0.pos });
                    i += 3;
                    continue;
                }
            }
        }
        if let Tok::Ident(owner) = &expanded[i].0.tok {
            // Followed by a dot, the name starts a module path: `join` has
            // rejected every function where it could also be a local. Without
            // one it is an ordinary name, as in `fnc f(int foo)`.
            let after_dot = i > 0 && expanded[i - 1].0.tok == Tok::Dot;
            let path = !after_dot && expanded.get(i + 1).map(|x| &x.0.tok) == Some(&Tok::Dot);
            if let Some(module) = modules.get(owner).filter(|_| path) {
                let pos = expanded[i].0.pos;
                let called = expanded.get(i + 3).map(|x| &x.0.tok) == Some(&Tok::LParen);
                let Some(Tok::Ident(member)) = expanded.get(i + 2).map(|x| &x.0.tok)
                    .filter(|tok| called || matches!(tok, Tok::Ident(name) if module.members.get(name).is_none_or(|m| m.constant)))
                else {
                    return Err(unsupported(pos, "file-local modules support direct qualified calls only, not module values"));
                };
                let found = module
                    .members
                    .get(member)
                    // An extension is also callable as `owner.name(receiver, ...)`.
                    .or_else(|| module.members.iter()
                        .find(|(name, _)| crate::extension_methods::method_name(name) == Some(member))
                        .map(|(_, found)| found))
                    .ok_or_else(|| Diagnostic::new(pos, "E_UNBOUND", format!("unknown module member '{owner}.{member}'")))?;
                if !found.public && expanded[i].1.as_deref() != Some(owner.as_str()) {
                    return Err(Diagnostic::new(
                        pos,
                        "E_PRIVATE",
                        format!("private module member '{owner}.{member}' is not externally accessible"),
                    ));
                }
                out.push(Token {
                    tok: Tok::Ident(found.generated.clone()),
                    pos,
                });
                i += 3;
                continue;
            }
        }
        out.push(expanded[i].0.clone());
        i += 1;
    }
    Ok(Lowered {
        tokens: out,
        modules: declarations,
        outside,
    })
}
