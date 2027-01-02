//! First *executable* bounded relative-file constant import profile.
//!
//! Only direct, scalar, literal, one-hop `define [pub] const` declarations in
//! caller-supplied relative .atto files are admitted. The importer substitutes
//! literal tokens before the ordinary production type checker and Wasm emitter.
//! No compile-time host environment read, partial package resolver, dynamic
//! initialization, mutable storage or unsafe namespace alias is invented.
//! Every unsupported form fails before publishing a guest artifact.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use crate::diag::{Diagnostic, Pos};
use crate::lexer::{self, Tok, Token};
use crate::parser::Parser;

type R<T> = Result<T, Diagnostic>;
const MAX_FILES: usize = 16;
const MAX_BINDINGS: usize = 256;
const MAX_CONST_TOKENS: usize = 256;

#[derive(Clone)]
struct ConstExport {
    public: bool,
    // None marks a known direct function export: selecting it as a constant
    // produces E_IMPORT_KIND instead of an accidental E_UNBOUND or fallback.
    value: Option<Vec<Tok>>,
}

fn fail(pos: Pos, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, code, message)
}

fn word(tokens: &[Token], i: usize, name: &str) -> bool {
    matches!(tokens.get(i).map(|t| &t.tok), Some(Tok::Ident(s)) if s == name)
}

fn get_ident(tokens: &[Token], i: &mut usize, pos: Pos) -> R<String> {
    match tokens.get(*i) {
        Some(Token { tok: Tok::Ident(s), .. }) if !crate::parser::is_reserved(s)
            && !matches!(s.as_str(), "from" | "as" | "const" | "import" | "pkg" | "define" | "pub") => {
            *i += 1;
            Ok(s.clone())
        }
        _ => Err(fail(pos, "E_SYNTAX", "expected a non-keyword identifier")),
    }
}

fn expect_word(tokens: &[Token], i: &mut usize, word_name: &str, pos: Pos) -> R<()> {
    if !word(tokens, *i, word_name) {
        return Err(fail(pos, "E_SYNTAX", format!("expected '{word_name}'")));
    }
    *i += 1;
    Ok(())
}

fn source_path(logical: &Path, selector: &str, pos: Pos) -> R<PathBuf> {
    if logical.is_absolute() || !crate::project_root_import::is_file(selector)
        || selector.contains('\\') || selector.contains('\0') {
        return Err(fail(pos, "E_IMPORT_PATH",
            "a constant import starts with ./, ../ or + (the package root)"));
    }
    let (folder, selector) = match crate::project_root_import::below_root(selector, pos)? {
        Some(path) => (Path::new(""), path),
        None => (logical.parent().unwrap_or_else(|| Path::new("")), selector),
    };
    let mut normalized = PathBuf::new();
    let selector = crate::project_root_import::with_extension(selector);
    for c in folder.components().chain(Path::new(&*selector).components()) {
        match c {
            Component::CurDir => {},
            Component::Normal(name) => normalized.push(name),
            Component::ParentDir if normalized.pop() => {},
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(fail(pos, "E_IMPORT_PATH", "constant import escapes project root"));
            }
        }
    }
    if normalized.extension().and_then(|x| x.to_str()) != Some("atto") {
        return Err(fail(pos, "E_IMPORT_PATH", "constant import must target .atto"));
    }
    Ok(normalized)
}

fn reject_reserved(tokens: &[Token]) -> R<()> {
    for item in tokens {
        if let Tok::Ident(name) = &item.tok {
            if name.starts_with("__atto_file_import_")
                || name.starts_with("__atto_internal_module_") {
                return Err(fail(item.pos, "E_RESERVED",
                    "reserved compiler import/module identifier cannot occur in source"));
            }
        }
    }
    Ok(())
}

fn file_constants(src: &str, path: &Path) -> R<BTreeMap<String, ConstExport>> {
    if src.len() > crate::SOURCE_CAP {
        return Err(fail(Pos::default(), "E_SOURCE_LIMIT", "imported file exceeds byte limit"));
    }
    let tokens = lexer::lex(src)?;
    let mut normalized = crate::namespace::normalize(&tokens, Some(path))?;
    crate::extension_methods::lower(&mut normalized)?;
    file_constants_tokens(&normalized)
}

fn file_constants_tokens(tokens: &[Token]) -> R<BTreeMap<String, ConstExport>> {
    Ok(provider_declarations(tokens)?.0)
}

// The declaration scanner is shared by the relative and frozen registry lanes.
// Function ranges exclude EOF and never include a constant declaration.
type ProviderDeclarations = (BTreeMap<String, ConstExport>, Vec<std::ops::Range<usize>>);
fn provider_declarations(tokens: &[Token]) -> R<ProviderDeclarations> {
    reject_reserved(tokens)?;
    let mut functions = Vec::new();
    let mut i = 0usize;
    let mut exports = BTreeMap::new();
    while tokens.get(i).is_some_and(|t| t.tok != Tok::Eof) {
        let pos = tokens[i].pos;
        if i == 0 && word(tokens, i, "use") {
            i += 1;
            expect_word(tokens, &mut i, "namespace", pos)?;
            get_ident(tokens, &mut i, pos)?;
            while tokens.get(i).is_some_and(|t| t.tok == Tok::Dot) {
                i += 1;
                get_ident(tokens, &mut i, pos)?;
            }
            if tokens.get(i).is_none_or(|t| t.tok != Tok::Semi) {
                return Err(fail(pos, "E_SYNTAX", "expected ';' after source namespace"));
            }
            i += 1;
            continue;
        }
        let declaration_start = i;
        let public = if word(tokens, i, "pub") { i += 1; true } else { false };
        if word(tokens, i, "fnc") {
            // Preserve negative kind evidence without executing or linking
            // imported functions. Only braced direct callable declarations
            // are recognized; their bodies are never evaluated.
            i += 1;
            let name = get_ident(tokens, &mut i, pos)?;
            let start = i;
            while tokens.get(i).is_some_and(|t| !matches!(t.tok, Tok::LBrace | Tok::Eof)) {
                i += 1;
                if i - start > 256 {
                    return Err(fail(pos, "E_SOURCE_LIMIT", "imported function header exceeds budget"));
                }
            }
            if tokens.get(i).is_none_or(|t| t.tok != Tok::LBrace) {
                return Err(fail(pos, "E_EOF", "imported function requires a braced body"));
            }
            let mut depth = 0_usize;
            loop {
                match tokens.get(i).map(|t| &t.tok) {
                    Some(Tok::LBrace) => {
                        depth += 1;
                        if depth > 128 {
                            return Err(fail(pos, "E_SOURCE_LIMIT", "imported function body nesting exceeds 128"));
                        }
                    }
                    Some(Tok::RBrace) => depth -= 1,
                    Some(Tok::Eof) | None =>
                        return Err(fail(pos, "E_EOF", "unterminated imported function body")),
                    _ => {}
                }
                i += 1;
                if depth == 0 { break; }
            }
            // A function in a constant provider must still be a syntactically
            // valid Atto function. Without this check, an unused malformed
            // function could be silently skipped while publishing a valid
            // constant-import guest. This preflight never executes its body.
            let mut one_function = tokens[declaration_start..i].to_vec();
            one_function.push(Token { tok: Tok::Eof, pos });
            let mut parser = Parser::new(one_function);
            let parsed = parser.parse_program()?;
            if parsed.funcs.len() != 1 || !parsed.classes.is_empty()
                || !parsed.actors.is_empty() || !parsed.enums.is_empty() {
                return Err(fail(pos, "E_UNSUPPORTED",
                    "constant provider contains unsupported function declaration"));
            }
            functions.push(declaration_start..i);
            if exports.insert(name.clone(), ConstExport { public, value: None }).is_some() {
                return Err(fail(pos, "E_DUPLICATE", format!("duplicate imported export '{name}'")));
            }
            if exports.len() > MAX_BINDINGS {
                return Err(fail(pos, "E_SOURCE_LIMIT", "too many imported declarations"));
            }
            continue;
        }
        expect_word(tokens, &mut i, "define", pos)?;
        let public_define = if word(tokens, i, "pub") { i += 1; true } else { false };
        if public && public_define {
            return Err(fail(pos, "E_SYNTAX", "duplicate pub modifier on constant"));
        }
        let public = public || public_define;
        expect_word(tokens, &mut i, "const", pos)?;
        let ty = get_ident(tokens, &mut i, pos)?;
        if !matches!(ty.as_str(), "int" | "bool" | "string") {
            return Err(fail(pos, "E_UNSUPPORTED", "only scalar int/bool/string file constants are linkable"));
        }
        let name = get_ident(tokens, &mut i, pos)?;
        if tokens.get(i).is_some_and(|t| t.tok == Tok::Assign) || word(tokens, i, "as") {
            i += 1;
        } else {
            return Err(fail(pos, "E_SYNTAX", "expected = or as in static constant"));
        }
        let start = i;
        while !tokens.get(i).is_some_and(|t| t.tok == Tok::Semi) {
            if tokens.get(i).is_none_or(|t| t.tok == Tok::Eof) {
                return Err(fail(pos, "E_EOF", "unterminated static constant"));
            }
            if i - start >= MAX_CONST_TOKENS {
                return Err(fail(pos, "E_SOURCE_LIMIT", "constant initializer exceeds token limit"));
            }
            i += 1;
        }
        let value = match (&ty[..], &tokens[start..i]) {
            ("int", [Token { tok: Tok::Int(Some(_)), .. }]) => {
                vec![tokens[start].tok.clone()]
            }
            ("int", [Token { tok: Tok::Minus, .. }, Token { tok: Tok::Int(_), .. }]) => {
                vec![tokens[start].tok.clone(), tokens[start + 1].tok.clone()]
            }
            ("bool", [Token { tok: Tok::Ident(s), .. }]) if s == "true" || s == "false" => {
                vec![tokens[start].tok.clone()]
            }
            ("string", [Token { tok: Tok::Str(_), .. }]) => {
                vec![tokens[start].tok.clone()]
            }
            (_, [Token { tok: Tok::Int(None), .. }]) => {
                return Err(fail(pos, "E_CONST_OVERFLOW", "constant i64 literal overflow"));
            }
            ("int" | "bool" | "string", [Token { tok: Tok::Int(_) | Tok::Str(_) | Tok::Float(_), .. }])
            | ("int" | "bool" | "string", [Token { tok: Tok::Ident(_), .. }]) => {
                return Err(fail(pos, "E_CONST_TYPE", "file constant type does not match literal initializer"));
            }
            _ => {
                // `std.env.read_env` and `os.read_env` require runtime
                // initialization, never compiler-machine environment folding.
                return Err(fail(pos, "E_UNSUPPORTED",
                    "non-literal or environment-backed file constants need typed runtime initialization"));
            }
        };
        i += 1; // ';'
        if exports.insert(name.clone(), ConstExport { public, value: Some(value) }).is_some() {
            return Err(fail(pos, "E_DUPLICATE", format!("duplicate file constant '{name}'")));
        }
        if exports.len() > MAX_BINDINGS {
            return Err(fail(pos, "E_SOURCE_LIMIT", "too many file constants"));
        }
    }
    Ok((exports, functions))
}

/// Validate each physical source unit before combining a namespace. This
/// prevents an incomplete declaration in one file consuming another file.
pub(crate) fn registry_file_inventory(tokens: &[Token]) -> R<BTreeMap<String,bool>> {
    let (exports,_) = provider_declarations(tokens)?;
    if exports.is_empty(){return Err(fail(Pos::default(),"E_MANIFEST","empty registry source unit"));}
    Ok(exports.into_iter().map(|(name,item)|(name,item.public)).collect())
}

/// Frozen registry provider inventory, derived only from authenticated tokens.
pub(crate) struct RegistryProvider {
    pub literals: BTreeMap<String, (bool, Vec<Tok>)>,
    pub functions: BTreeMap<String, bool>,
    pub function_tokens: Vec<Token>,
}

/// Whether every top-level `define` in a file declares a constant.
pub(crate) fn defines_only_constants(tokens: &[Token]) -> bool {
    let mut depth = 0usize;
    tokens.iter().enumerate().all(|(i, t)| {
        match &t.tok {
            Tok::LBrace => depth += 1,
            Tok::RBrace => depth = depth.saturating_sub(1),
            Tok::Ident(s) if depth == 0 && s == "define" => {
                let next = if word(tokens, i + 1, "pub") { i + 2 } else { i + 1 };
                return word(tokens, next, "const");
            }
            _ => {}
        }
        true
    })
}

/// Select the mixed-provider lane only when a top-level define is present.
/// The existing direct-function lane retains its original behavior otherwise.
pub(crate) fn registry_provider(tokens: &[Token], start: usize) -> R<Option<RegistryProvider>> {
    let mut depth=0usize;
    let mut contains_define=false;
    for t in &tokens[start..] {
        match &t.tok {
            Tok::LBrace=>depth+=1,
            Tok::RBrace=>depth=depth.saturating_sub(1),
            Tok::Ident(s) if depth==0 && s=="define"=>contains_define=true,
            _=>{}
        }
    }
    if !contains_define{return Ok(None);}
    let (exports,ranges)=provider_declarations(tokens)?;
    let mut literals=BTreeMap::new();
    let mut functions=BTreeMap::new();
    for (name,item) in exports {
        if let Some(value)=item.value{literals.insert(name,(item.public,value));}
        else{functions.insert(name,item.public);}
    }
    let extensions:BTreeSet<String>=functions.keys()
        .filter_map(|name|crate::extension_methods::method_name(name)).map(str::to_owned).collect();
    let mut body=Vec::new();
    for range in ranges {
        // Substitution is restricted to expression references. In particular,
        // a parameter/local with the same spelling cannot capture a literal.
        for i in range {
            let t=&tokens[i];
            if let Tok::Ident(s)=&t.tok {
                if let Some((_,value))=literals.get(s) {
                    if let Some(code)=is_disallowed_reference_context(tokens,i)
                        .filter(|_|!is_extension_receiver(tokens,i,&extensions)){
                        return Err(fail(t.pos,code,"provider constant used in disallowed context"));
                    }
                    body.push(Token{tok:Tok::LParen,pos:t.pos});
                    body.extend(value.iter().cloned().map(|tok|Token{tok,pos:t.pos}));
                    body.push(Token{tok:Tok::RParen,pos:t.pos});
                    if body.len()>lexer::MAX_TOKENS{return Err(fail(t.pos,"E_SOURCE_LIMIT","provider token limit exceeded"));}
                    continue;
                }
            }
            body.push(t.clone());
            if body.len()>lexer::MAX_TOKENS{return Err(fail(t.pos,"E_SOURCE_LIMIT","provider token limit exceeded"));}
        }
    }
    body.push(tokens.last().cloned().ok_or_else(||fail(Pos::default(),"E_EOF","missing provider EOF"))?);
    if !functions.is_empty() {
        let (parsed,_)=crate::import_link::functions(&body)?;
        if parsed!=functions{return Err(fail(Pos::default(),"E_INTERNAL","provider declaration inventory mismatch"));}
    }
    Ok(Some(RegistryProvider{literals,functions,function_tokens:body}))
}

/// `CONSTANT.name(...)`, where `name` is an active extension method.
fn is_extension_receiver(tokens: &[Token], i: usize, extensions: &BTreeSet<String>) -> bool {
    !i.checked_sub(1).is_some_and(|before| tokens[before].tok == Tok::Dot)
        && tokens.get(i + 1).is_some_and(|t| t.tok == Tok::Dot)
        && matches!(tokens.get(i + 2).map(|t| &t.tok), Some(Tok::Ident(name)) if extensions.contains(name))
        && tokens.get(i + 3).is_some_and(|t| t.tok == Tok::LParen)
}

pub(crate) fn is_disallowed_reference_context(tokens: &[Token], i: usize) -> Option<&'static str> {
    let before = i.checked_sub(1).and_then(|n| tokens.get(n));
    let after = tokens.get(i + 1);
    if after.is_some_and(|t| matches!(t.tok, Tok::Assign | Tok::LeftArrow | Tok::PlusAssign | Tok::PlusPlus | Tok::MinusMinus))
        || before.is_some_and(|t| matches!(&t.tok, Tok::Ident(s)
            if matches!(s.as_str(), "mut" | "borrow" | "take" | "drop"))) {
        return Some("E_ASSIGN_CONST");
    }
    if before.is_some_and(|t| matches!(&t.tok, Tok::Ident(s)
        if matches!(s.as_str(), "fnc" | "routine" | "val" | "let" | "const"
            | "class" | "actor" | "enum" | "int" | "bool" | "string"))) {
        return Some("E_DUPLICATE");
    }
    if after.is_some_and(|t| t.tok == Tok::LParen) {
        return Some("E_IMPORT_KIND");
    }
    if before.is_some_and(|t| t.tok == Tok::Dot)
        || after.is_some_and(|t| t.tok == Tok::Dot) {
        return Some("E_UNSUPPORTED");
    }
    None
}

pub(crate) fn has_selections(tokens: &[Token]) -> bool {
    (0..tokens.len()).any(|i| word(tokens, i, "import")
        && (word(tokens, i + 1, "const")
            || (crate::import_v2::is_mixed(tokens, i + 1)
                && crate::import_v2::parse_mixed(tokens, i + 1).is_ok_and(|(group, _)|
                    crate::import_v2::local_constant_group(&group)))))
}

pub(crate) struct LoweredConstants {
    pub(crate) tokens: Vec<Token>,
    pub(crate) providers: BTreeMap<PathBuf, String>,
    pub(crate) has_function_imports: bool,
}

struct ConstSelection {
    path: PathBuf,
    names: Vec<(String, String)>,
    pos: Pos,
}

/// Leave one kind of selection from a mixed group for the function linker.
fn retain(output: &mut Vec<Token>, group: &crate::import_v2::MixedImport,
    kind: crate::import_v2::Kind, spelling: &str, path: &str, pos: Pos) {
    let mut functions = group.selectors.iter().filter(|item| item.kind == kind).peekable();
    if functions.peek().is_none() { return; }
    let mut push = |tok| output.push(Token { tok, pos });
    push(Tok::Ident("import".into()));
    push(Tok::Ident(spelling.into()));
    push(Tok::LParen);
    while let Some(item) = functions.next() {
        push(Tok::Ident(item.path.clone()));
        if item.explicit_alias {
            push(Tok::Ident("as".into()));
            push(Tok::Ident(item.binding.clone()));
        }
        if functions.peek().is_some() { push(Tok::Comma); }
    }
    push(Tok::RParen);
    push(Tok::Ident("from".into()));
    push(Tok::Str(path.to_owned()));
    push(Tok::Semi);
}

/// Resolve leading local literal selections and retain the validated function
/// selections for the ordinary linker. Both kinds share one binding inventory.
pub(crate) fn lower<F>(source: &str, logical: &Path, mut load: F) -> R<Option<LoweredConstants>>
where F: FnMut(&Path) -> std::io::Result<String> {
    if source.len() > crate::SOURCE_CAP {
        return Err(fail(Pos::default(), "E_SOURCE_LIMIT", "source exceeds byte limit"));
    }
    let tokens = lexer::lex(source)?;
    if !has_selections(&tokens) { return Ok(None); }
    reject_reserved(&tokens)?;
    // Normalize the original ordering before extracting any header.
    let tokens = crate::namespace::normalize(&tokens, Some(logical))?;
    let mut i = 0;
    if word(&tokens, i, "use") {
        i = tokens.iter().position(|t| t.tok == Tok::Semi)
            .ok_or_else(|| fail(tokens[0].pos, "E_SYNTAX", "unterminated namespace header"))? + 1;
    }
    let prefix_end = i;
    let mut output = tokens[..i].to_vec();
    let mut selected = Vec::new();
    while word(&tokens, i, "import") {
        let start = i;
        let pos = tokens[i].pos;
        i += 1;
        if crate::import_v2::is_mixed(&tokens, i) {
            let (group, end) = crate::import_v2::parse_mixed(&tokens, i)?;
            i = end;
            if crate::import_v2::local_constant_group(&group) {
                let crate::import_v2::Source::Local(path) = &group.source else { unreachable!() };
                retain(&mut output, &group, crate::import_v2::Kind::Fnc, "fnc", path, pos);
                retain(&mut output, &group, crate::import_v2::Kind::Extension, "extension", path, pos);
                let path = source_path(logical, path, pos)?;
                let names = group.selectors.into_iter()
                    .filter(|item| item.kind == crate::import_v2::Kind::Const)
                    .map(|item| (item.path, item.binding)).collect();
                selected.push(ConstSelection { path, names, pos });
            } else {
                output.extend_from_slice(&tokens[start..i]);
            }
            continue;
        }
        if !word(&tokens, i, "const") {
            let semi = tokens[i..].iter().position(|token| token.tok == Tok::Semi)
                .ok_or_else(|| fail(pos, "E_SYNTAX", "unterminated import"))?;
            i += semi + 1;
            output.extend_from_slice(&tokens[start..i]);
            continue;
        }
        i += 1;
        let mut names = Vec::new();
        loop {
            if names.len() >= MAX_BINDINGS {
                return Err(fail(pos, "E_SOURCE_LIMIT", "too many constant selections"));
            }
            let remote = get_ident(&tokens, &mut i, pos)?;
            let local = if word(&tokens, i, "as") {
                i += 1;
                get_ident(&tokens, &mut i, pos)?
            } else { remote.clone() };
            names.push((remote, local));
            if tokens.get(i).is_some_and(|t| t.tok == Tok::Comma) { i += 1; }
            else { break; }
        }
        expect_word(&tokens, &mut i, "from", pos)?;
        if word(&tokens, i, "pkg") {
            return Err(fail(pos, "E_UNSUPPORTED",
                "named package constants need an authenticated package export resolver"));
        }
        let selector = match tokens.get(i).map(|t| &t.tok) {
            Some(Tok::Str(s)) => s,
            _ => return Err(fail(pos, "E_SYNTAX", "expected quoted constant file path")),
        };
        let path = source_path(logical, selector, pos)?;
        i += 1;
        if tokens.get(i).is_none_or(|t| t.tok != Tok::Semi) {
            return Err(fail(pos, "E_SYNTAX", "expected ';' after constant import"));
        }
        i += 1;
        selected.push(ConstSelection { path, names, pos });
    }
    if selected.is_empty() {
        return Err(fail(tokens[i].pos, "E_UNSUPPORTED", "executable constant imports must appear in the file header"));
    }
    let mut bindings = BTreeSet::new();
    for selection in &selected {
        for (_, name) in &selection.names {
            if !bindings.insert(name.clone()) {
                return Err(fail(selection.pos, "E_DUPLICATE", format!("duplicate local import '{name}'")));
            }
            if bindings.len() > MAX_BINDINGS {
                return Err(fail(selection.pos, "E_SOURCE_LIMIT", "too many imported constant bindings"));
            }
        }
    }
    let has_function_imports = output.len() != prefix_end;
    if has_function_imports {
        crate::import_link::check_const_bindings(&output, logical, &bindings)?;
    }
    let mut providers = BTreeMap::new();
    let mut loaded = BTreeMap::<PathBuf, BTreeMap<String, ConstExport>>::new();
    let mut bound = BTreeMap::new();
    for ConstSelection { path, names, pos } in selected {
        if !loaded.contains_key(&path) {
            if loaded.len() >= MAX_FILES {
                return Err(fail(pos, "E_SOURCE_LIMIT", "too many imported files"));
            }
            let text = load(&path).map_err(|err| fail(pos, "E_IMPORT",
                format!("cannot load source file: {}", crate::import_link::load_reason(&err))))?;
            loaded.insert(path.clone(), file_constants(&text, &path)?);
            providers.insert(path.clone(), text);
        }
        for (remote, local) in names {
            let item = loaded[&path].get(&remote).ok_or_else(|| {
                if loaded[&path].keys().any(|name| crate::extension_methods::method_name(name) == Some(&remote)) {
                    fail(pos, "E_IMPORT_KIND", format!("export '{remote}' is an extension method, not a static constant"))
                } else {
                    fail(pos, "E_UNBOUND", format!("file has no constant '{remote}'"))
                }
            })?;
            if !item.public {
                return Err(fail(pos, "E_PRIVATE", format!("constant '{remote}' is not public")));
            }
            let value = item.value.as_ref().ok_or_else(|| fail(pos, "E_IMPORT_KIND",
                format!("export '{remote}' is a function, not a static constant")))?;
            bound.insert(local, value.clone());
        }
    }
    let extensions = crate::import_link::extension_bindings(&output, logical, &tokens[i..])?;
    for (j, item) in tokens[i..].iter().enumerate() {
        if let Tok::Ident(name) = &item.tok {
            // Extension names have their own table, so `value.name(...)` may
            // share a constant's name.
            if tokens[i + j - 1].tok == Tok::Dot && extensions.contains(name) {
                output.push(item.clone());
                continue;
            }
            if let Some(value) = bound.get(name) {
                let absolute = i + j;
                if let Some(code) = is_disallowed_reference_context(&tokens, absolute)
                    .filter(|_| !is_extension_receiver(&tokens, absolute, &extensions)) {
                    return Err(fail(item.pos, code,
                        format!("imported constant '{name}' used in disallowed context")));
                }
                output.push(Token { tok: Tok::LParen, pos: item.pos });
                for tok in value {
                    output.push(Token { tok: tok.clone(), pos: item.pos });
                }
                output.push(Token { tok: Tok::RParen, pos: item.pos });
                continue;
            }
        }
        output.push(item.clone());
    }
    if output.len() > lexer::MAX_TOKENS {
        return Err(fail(tokens[0].pos, "E_SOURCE_LIMIT", "linked token limit exceeded"));
    }
    Ok(Some(LoweredConstants { tokens: output, providers, has_function_imports }))
}
