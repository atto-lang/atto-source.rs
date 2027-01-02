//! Opt-in SC-01 local ABI. Matching symbols check compatibility only.
//! The build driver must independently authenticate headers and objects.
pub mod build;
pub mod interface;
use crate::{codegen, effects, frontend, mir, static_facts::sha256_hex};
use serde::{Deserialize, Serialize};
const LEGACY_ABI: &str = "atto-sc01-v1:checked-i64-by-value:sync:nonblocking:noheap:may-trap";
const ABI: &str = "atto-sc01-v2:baseline:checked-i64-by-value:sync:nonblocking:noheap:may-trap";
const V3: &str = "atto-sc01-v3:baseline:checked-i64-by-value:sync:nonblocking:noheap:may-trap";
type Imports = Vec<(String, usize, String)>;
const RESERVED: &str = "__atto_sc01_";

pub(crate) enum Boundary {
    Producer(String, Imports),
    Consumer(Imports),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    abi: String,
    target: String,
    provider: String,
    package: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    module: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    requires: Vec<String>,
    exports: Vec<(String, usize)>,
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.as_bytes()[0].is_ascii_digit()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn target() -> Result<String, String> {
    let isa = cranelift::native::builder().map_err(str::to_owned)?;
    Ok(isa.triple().to_string())
}

impl Header {
    fn canonical(&self) -> Result<String, String> {
        let name = self.package.strip_prefix('@').unwrap_or(&self.package);
        if self.abi == V3 {
            if self.module.len() > 255
                || !self.module.split('.').all(|n| {
                    identifier(n)
                        && frontend::import_identifier(n)
                        && !n.starts_with(RESERVED)
                        && n != "main"
                })
                || self.requires.len() >= MAX_PACKAGES
                || self.requires.windows(2).any(|w| w[0] >= w[1])
                || self.requires.iter().any(|p| {
                    p.len() != 64
                        || !p
                            .bytes()
                            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                })
            {
                return Err("invalid module or dependency pins".into());
            }
        } else if !self.module.is_empty()
            || !self.requires.is_empty()
            || (self.abi != ABI && self.abi != LEGACY_ABI)
        {
            return Err("invalid scalar ABI".into());
        }
        if self.target != target()?
            || !identifier(&self.provider)
            || name.len() > 255
            || !name.contains('.')
            || !name.split('.').all(identifier)
            || self.exports.is_empty()
            || self.exports.len() > 128
            || self.exports.windows(2).any(|w| w[0].0 >= w[1].0)
            || self
                .exports
                .iter()
                .any(|(n, a)| !identifier(n) || n == "main" || n.starts_with(RESERVED) || *a > 16)
        {
            return Err("invalid or incompatible scalar interface".into());
        }
        serde_json::to_string(self).map_err(|e| e.to_string())
    }
}

// Keep v1 consumers interoperable with previously emitted libraries.
// The v2 prefix excludes the export list so unrelated declarations do
// not invalidate existing relocations. Delimiters cannot occur in names.
fn prefix(h: &Header, header: &str) -> String {
    if h.abi == LEGACY_ABI {
        return format!("{RESERVED}{}_", sha256_hex(header.as_bytes()));
    }
    let identity = format!("{}|{}|{}|{}", h.abi, h.target, h.provider, h.package);
    if h.abi == V3 {
        return format!(
            "{RESERVED}v3_{}",
            sha256_hex(format!("{identity}|{}", h.module).as_bytes())
        );
    }
    format!("{RESERVED}v2_{}", sha256_hex(identity.as_bytes()))
}

pub(crate) fn symbol(prefix: &str, name: &str, arity: usize) -> String {
    if prefix.ends_with('_') {
        return format!("{prefix}{name}");
    }
    let signature = format!("{prefix}|{name}|{arity}");
    let version = if prefix.starts_with("__atto_sc01_v3_") {
        "v3"
    } else {
        "v2"
    };
    format!(
        "{RESERVED}{version}_{}_{name}",
        sha256_hex(signature.as_bytes())
    )
}

/// Build-time content pin for a canonical header and the exact native bytes.
/// The expected pin must come from an independently trusted lock or driver.
pub fn artifact_pin(header: &str, object: &[u8]) -> String {
    let input = format!(
        "atto-native-pair-v1:{}:{}",
        sha256_hex(header.as_bytes()),
        sha256_hex(object)
    );
    sha256_hex(input.as_bytes())
}

pub const MAX_OBJECT_BYTES: usize = 16 * 1024 * 1024;

/// On success the caller must link the same object slice, never reopen a path.
pub fn pinned_consumer(
    provider: &str,
    package: &str,
    expected: &str,
    header: &str,
    object: &[u8],
    src: &str,
) -> Result<Vec<u8>, String> {
    check_pin(expected, header, object)?;
    consumer(provider, package, header, src)
}

fn check_pin(expected: &str, header: &str, object: &[u8]) -> Result<(), String> {
    if header.len() > 32768
        || object.is_empty()
        || object.len() > MAX_OBJECT_BYTES
        || expected.len() != 64
        || expected != artifact_pin(header, object)
    {
        return Err("native artifact pin mismatch or invalid size".into());
    }
    Ok(())
}

fn parse(src: &str) -> Result<frontend::Program, String> {
    let ast = frontend::parse(src).map_err(|e| e.to_string())?;
    if ast.functions.iter().any(|f| f.name.starts_with(RESERVED)) {
        return Err("reserved linkage prefix".into());
    }
    Ok(ast)
}

/// Export checked public functions. Private helpers retain local linkage.
pub fn library(provider: &str, package: &str, src: &str) -> Result<(String, Vec<u8>), String> {
    library_with_inputs(provider, package, src, &[])
}

pub fn library_with_inputs(
    provider: &str,
    package: &str,
    src: &str,
    inputs: &[PackageInput<'_>],
) -> Result<(String, Vec<u8>), String> {
    let (h, module, imports) = check_library(provider, package, src, inputs, true)?;
    let header = h.canonical()?;
    let bytes = codegen::emit_separate(&module, &Boundary::Producer(prefix(&h, &header), imports))?;
    Ok((header, bytes))
}

// A build can have sibling modules already checked. The final application
// still has to reach every supplied object, including those siblings.
fn check_library(
    provider: &str,
    package: &str,
    src: &str,
    inputs: &[PackageInput<'_>],
    exact: bool,
) -> Result<(Header, mir::Module, Imports), String> {
    if src.len() > frontend::MAX_SOURCE_BYTES
        || src.bytes().any(|b| matches!(b, 0 | 0x1b | 0x7f))
        || inputs.len() >= MAX_PACKAGES
    {
        return Err("invalid library input or budget".into());
    }
    let prepared = frontend::without_block_comments(src).map_err(|e| e.to_string())?;
    // Braces inside line comments cannot open or close a module.
    let mut clean = String::with_capacity(prepared.len());
    for line in prepared.split_inclusive(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']) {
        if let Some((before, _)) = line.split_once("//") {
            clean.push_str(before);
            clean.push('\n');
        } else {
            clean.push_str(line);
        }
    }
    let text = skip_trivia(&clean);
    let (path, body, imports, requires) = if text.split_whitespace().next() == Some("define") {
        let (decl, rest) = text.split_once('{').ok_or("missing module body")?;
        let words: Vec<_> = decl.split_whitespace().take(4).collect();
        let ["define", "module", path] = words.as_slice() else {
            return Err("invalid module declaration".into());
        };
        let (body, after) = rest.rsplit_once('}').ok_or("missing module close")?;
        if !skip_trivia(after).is_empty() {
            return Err("unexpected text after module".into());
        }
        let (body, imports, requires) =
            resolve(inputs, body, Some((provider, package, path)), exact)?;
        (*path, body, imports, requires)
    } else {
        if !inputs.is_empty() {
            return Err("library imports require a declared module".into());
        }
        ("", src.to_owned(), vec![], vec![])
    };
    let ast = parse_importing(&body, &imports)?;
    let signatures: Vec<_> = imports.iter().map(|(n, a, _)| (n.clone(), *a)).collect();
    let module =
        mir::lower_importing(ast, Default::default(), &signatures).map_err(|e| e.to_string())?;
    if module.functions.iter().any(|f| f.symbol == "main") {
        return Err("library cannot define main".into());
    }
    effects::export_effect_ir_checked(&module)?;
    let mut exports: Vec<_> = module
        .functions
        .iter()
        .filter(|f| f.exported)
        .map(|f| (f.symbol.clone(), f.params.len()))
        .collect();
    exports.sort();
    let h = Header {
        abi: if path.is_empty() { ABI } else { V3 }.into(),
        module: path.into(),
        requires,
        target: target()?,
        provider: provider.into(),
        package: package.into(),
        exports,
    };
    Ok((h, module, imports))
}

/// Import signatures into MIR without adding synthetic function bodies.
pub fn consumer(provider: &str, package: &str, header: &str, src: &str) -> Result<Vec<u8>, String> {
    compile_client(src, flat_imports(provider, package, header)?)
}

fn flat_imports(provider: &str, package: &str, header: &str) -> Result<Imports, String> {
    let h = decode(header)?;
    if h.abi == V3 || h.provider != provider || h.package != package {
        return Err("mismatched scalar interface".into());
    }
    let base = prefix(&h, header);
    Ok(h.exports
        .into_iter()
        .map(|(name, arity)| {
            let link = symbol(&base, &name, arity);
            (name, arity, link)
        })
        .collect())
}

/// Require a canonical native module for the explicitly mapped Zed identity.
pub fn check_zed_module(header: &str, package: &str) -> Result<(), String> {
    let h = decode(header)?;
    if h.abi != V3 || h.provider != "zed" || h.package != package {
        return Err("Zed module package mismatch".into());
    }
    Ok(())
}

fn decode(header: &str) -> Result<Header, String> {
    if header.len() > 32768 {
        return Err("header exceeds budget".into());
    }
    let h: Header = serde_json::from_str(header).map_err(|e| e.to_string())?;
    if h.canonical()? != header {
        return Err("noncanonical or mismatched scalar interface".into());
    }
    Ok(h)
}

fn compile_client(src: &str, imports: Vec<(String, usize, String)>) -> Result<Vec<u8>, String> {
    let module = checked_client(src, &imports)?;
    codegen::emit_separate(&module, &Boundary::Consumer(imports))
}

fn checked_client(src: &str, imports: &Imports) -> Result<mir::Module, String> {
    let ast = parse_importing(src, imports)?;
    if !ast
        .functions
        .iter()
        .any(|f| f.name == "main" && f.params.is_empty())
        || ast.functions.iter().any(|f| f.exported && f.name != "main")
    {
        return Err("consumer requires zero-argument main as sole entry".into());
    }
    let signatures: Vec<_> = imports
        .iter()
        .map(|(name, a, _)| (name.clone(), *a))
        .collect();
    let module =
        mir::lower_importing(ast, Default::default(), &signatures).map_err(|e| e.to_string())?;
    effects::export_effect_ir_checked(&module)?;
    Ok(module)
}

/// A driver-supplied snapshot. Pins must come from a trusted source outside
/// the package. The caller links these exact bytes after successful checking.
pub struct PackageInput<'a> {
    pub pin: &'a str,
    pub header: &'a str,
    pub object: &'a [u8],
}

pub const MAX_PACKAGES: usize = 16;
pub const TOTAL_OBJECT_BYTES: usize = 64 * 1024 * 1024;

fn skip_trivia(mut s: &str) -> &str {
    loop {
        s = s.trim_start_matches([
            ' ', '\t', '\r', '\n', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
        ]);
        if !s.starts_with("//") {
            return s;
        }
        s = &s[s
            .find(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
            .unwrap_or(s.len())..];
    }
}

/// Bounded leading import declarations only. Keep source offsets for
/// diagnostics and never derive a filesystem path from the package name.
pub fn packages(inputs: &[PackageInput<'_>], src: &str) -> Result<Vec<u8>, String> {
    if inputs.is_empty() {
        return Err("missing packages".into());
    }
    let (body, imports, _) = resolve(inputs, src, None, true)?;
    compile_client(&body, imports)
}

fn resolve(
    inputs: &[PackageInput<'_>],
    src: &str,
    owner: Option<(&str, &str, &str)>,
    exact: bool,
) -> Result<(String, Imports, Vec<String>), String> {
    use std::collections::{BTreeMap, BTreeSet};
    let mut graph = BTreeMap::new();
    if inputs.len() > MAX_PACKAGES || src.len() > frontend::MAX_SOURCE_BYTES {
        return Err("package or source budget exceeded".into());
    }
    let mut available = BTreeMap::new();
    let mut remaining = TOTAL_OBJECT_BYTES;
    for input in inputs {
        remaining = remaining
            .checked_sub(input.object.len())
            .ok_or("package byte budget exceeded")?;
        check_pin(input.pin, input.header, input.object)?;
        let h = decode(input.header)?;
        let base = prefix(&h, input.header);
        let path = if h.abi == V3 {
            h.module
        } else {
            h.package.rsplit('.').next().unwrap().to_owned()
        };
        if owner == Some((&h.provider, &h.package, &path)) {
            return Err("self dependency".into());
        }
        graph.insert(input.pin.to_owned(), h.requires);
        if available
            .insert(
                (h.provider, h.package, path),
                (base, h.exports, input.pin, h.abi == V3),
            )
            .is_some()
        {
            return Err("duplicate package identity".into());
        }
    }
    if src.bytes().any(|b| matches!(b, 0 | 0x1b | 0x7f)) {
        return Err("invalid source control".into());
    }
    let mut bindings = BTreeSet::new();
    let prepared = frontend::without_block_comments(src).map_err(|e| e.to_string())?;
    let mut rest = skip_trivia(&prepared);
    let mut selected = BTreeMap::new();
    let mut used = BTreeSet::new();
    while rest
        .strip_prefix("import")
        .is_some_and(|r| r.starts_with(char::is_whitespace))
    {
        if selected.len() >= 128 {
            return Err("import budget exceeded".into());
        }
        let (line, tail) = rest.split_once(';').ok_or("unterminated package import")?;
        let words: Vec<_> = line.split_whitespace().take(9).collect();
        let (module, name, alias, selector, raw) = match words.as_slice() {
            ["import", "fnc", name, "from", selector, raw] => {
                (false, *name, *name, *selector, *raw)
            }
            ["import", "module", name, "from", selector, raw] => (
                true,
                *name,
                name.rsplit('.').next().unwrap(),
                *selector,
                *raw,
            ),
            ["import", "module", name, "as", alias, "from", selector, raw] => {
                (true, *name, *alias, *selector, *raw)
            }
            _ => return Err("expected function or module import".into()),
        };
        if !identifier(alias)
            || !frontend::import_identifier(alias)
            || alias.starts_with(RESERVED)
            || alias == "main"
        {
            return Err("invalid import binding".into());
        }
        if !bindings.insert(alias) {
            return Err("ambiguous or duplicate import binding".into());
        }
        let provider = if selector == "pkg" {
            "zed"
        } else {
            selector
                .strip_prefix("pkg:")
                .ok_or("invalid provider selector")?
        };
        let package = raw
            .strip_prefix('\'')
            .and_then(|s| s.strip_suffix('\''))
            .unwrap_or(raw);
        let path = if module {
            name
        } else {
            package.rsplit('.').next().unwrap()
        };
        let key = (provider.to_owned(), package.to_owned(), path.to_owned());
        let (base, exports, pin, explicit) = available
            .get(&key)
            .ok_or("package or module absent from pinned inputs")?;
        if module {
            if selected.len() + exports.len() > 128 {
                return Err("import budget exceeded".into());
            }
            for (member, arity) in exports {
                selected.insert(
                    format!("{alias}.{member}"),
                    (*arity, symbol(base, member, *arity)),
                );
            }
        } else {
            if *explicit {
                return Err("declared module requires qualified import".into());
            }
            let (_, arity) = exports
                .iter()
                .find(|(n, _)| n == name)
                .ok_or("function is not exported")?;
            selected.insert(name.to_owned(), (*arity, symbol(base, name, *arity)));
        }
        used.insert((*pin).to_owned());
        rest = skip_trivia(tail);
    }
    let direct = used.iter().cloned().collect();
    // Only pinned, reachable objects are link inputs. Transitive edges
    // never add names to the source scope.
    let mut pending: Vec<_> = used.iter().cloned().collect();
    while let Some(pin) = pending.pop() {
        for child in graph.get(&pin).ok_or("missing transitive dependency pin")? {
            if used.insert(child.clone()) {
                pending.push(child.clone());
            }
        }
    }
    if exact && used.len() != available.len() {
        return Err("unused package input".into());
    }
    let offset = prepared.len() - rest.len();
    let body = " ".repeat(offset) + &src[offset..];
    Ok((
        body,
        selected.into_iter().map(|(n, (a, l))| (n, a, l)).collect(),
        direct,
    ))
}

fn parse_importing(src: &str, imports: &Imports) -> Result<frontend::Program, String> {
    let modules: std::collections::BTreeSet<_> = imports
        .iter()
        .filter_map(|(name, _, _)| name.split_once('.').map(|v| v.0))
        .collect();
    let ast = if modules.is_empty() {
        parse(src)?
    } else {
        let ast = frontend::parse_modules(src).map_err(|e| e.to_string())?;
        if ast.functions.iter().any(|f| {
            f.name.starts_with(RESERVED)
                || modules.contains(f.name.as_str())
                || f.params.iter().any(|n| modules.contains(n.as_str()))
                || f.locals.iter().any(|l| modules.contains(l.name.as_str()))
        }) {
            return Err("reserved name or shadowed module".into());
        }
        ast
    };
    Ok(ast)
}

// This is a projection of the admitted ABI. Unknown contracts fail in decode
// before any default ownership or execution information can be assigned.
#[derive(Serialize)]
struct ScalarContract {
    parameters: Vec<&'static str>,
    result: &'static str,
    execution: &'static str,
    blocking: bool,
    heap: bool,
    may_trap: bool,
    borrows: bool,
    callbacks: bool,
}

#[derive(Serialize)]
struct Declaration {
    semantic_sha256: String,
    abi_sha256: String,
    contract: ScalarContract,
    symbol: String,
}

fn declarations(
    h: &Header,
    text: &str,
) -> Result<std::collections::BTreeMap<String, Declaration>, String> {
    let base = prefix(h, text);
    h.exports
        .iter()
        .map(|(name, arity)| {
            let contract = ScalarContract {
                parameters: vec!["checked-i64-by-value"; *arity],
                result: "checked-i64-by-value",
                execution: "synchronous",
                blocking: false,
                heap: false,
                may_trap: true,
                borrows: false,
                callbacks: false,
            };
            let semantic = serde_json::to_vec(&(
                "atto-scalar-semantic-v1",
                &h.provider,
                &h.package,
                &h.module,
                name,
                &contract,
            ))
            .map_err(|e| e.to_string())?;
            let symbol = symbol(&base, name, *arity);
            let abi = serde_json::to_vec(&("atto-scalar-link-v1", &h.target, &h.abi, &symbol))
                .map_err(|e| e.to_string())?;
            Ok((
                name.clone(),
                Declaration {
                    semantic_sha256: sha256_hex(&semantic),
                    abi_sha256: sha256_hex(&abi),
                    contract,
                    symbol,
                },
            ))
        })
        .collect()
}

/// Tooling only. Header reports do not authorize loading an artifact.
pub fn describe_header(text: &str) -> Result<String, String> {
    let h = decode(text)?;
    let exports = declarations(&h, text)?;
    serde_json::to_string(&serde_json::json!({
        "schema":"atto-scalar-declarations-v1","provider":h.provider,"package":h.package,
        "module":h.module,"target":h.target,"exports":exports
    }))
    .map_err(|e| e.to_string())
}

/// Compare matching module identities. Keep link changes separate from
/// source-level changes, especially for legacy whole-header symbols.
pub fn compare_headers(old: &str, new: &str) -> Result<String, String> {
    let a = decode(old)?;
    let b = decode(new)?;
    if a.provider != b.provider
        || a.package != b.package
        || a.module != b.module
        || a.target != b.target
    {
        return Err("cannot compare different scalar module identities".into());
    }
    let before = declarations(&a, old)?;
    let after = declarations(&b, new)?;
    let mut removed = Vec::new();
    let mut changed = Vec::new();
    let mut linkage = Vec::new();
    for (name, prior) in &before {
        if let Some(next) = after.get(name) {
            if prior.semantic_sha256 != next.semantic_sha256 {
                changed.push(name);
            }
            if prior.abi_sha256 != next.abi_sha256 {
                linkage.push(name);
            }
        } else {
            removed.push(name);
        }
    }
    let added: Vec<_> = after
        .keys()
        .filter(|name| !before.contains_key(*name))
        .collect();
    serde_json::to_string(&serde_json::json!({
        "schema":"atto-scalar-diff-v1","added":added,"removed":removed,
        "semantic_changes":changed,"linkage_changes":linkage,"requires_changed":a.requires!=b.requires
    })).map_err(|e|e.to_string())
}

/// Direct dependency records for the supplied --use-header clients. The build
/// driver owns the unit inventory and must pass the exact compilation sources.
pub fn scalar_callers(
    provider: &str,
    package: &str,
    header: &str,
    units: &[(&str, String)],
) -> Result<String, String> {
    use std::collections::BTreeMap;
    let imports = flat_imports(provider, package, header)?;
    if !(1..=4096).contains(&units.len()) {
        return Err("invalid caller count".into());
    }
    let mut callers = BTreeMap::new();
    let mut edges = 0;
    for (id, src) in units {
        let id = *id;
        if id.is_empty()
            || id.len() > 512
            || id.chars().any(char::is_control)
            || callers.contains_key(id)
        {
            return Err("invalid or duplicate caller ID".into());
        }
        let module = checked_client(src, &imports).map_err(|e| format!("{id}: {e}"))?;
        let used = called_imports(&module, &imports);
        if used.is_empty() {
            return Err(format!("{id}: no scalar dependency"));
        }
        edges += used.len();
        if edges > 16384 {
            return Err("caller edge budget exceeded".into());
        }
        callers.insert(id, used);
    }
    let digest = sha256_hex(format!("{}\n", describe_header(header)?).as_bytes());
    let report=serde_json::json!({"schema":"atto-scalar-callers-v1","before_sha256":digest,"callers":callers}).to_string();
    if report.len() >= 1024 * 1024 {
        return Err("caller report too large".into());
    }
    Ok(report)
}

fn called_imports<'a>(
    module: &mir::Module,
    imports: &'a Imports,
) -> std::collections::BTreeSet<&'a str> {
    use frontend::Expr;
    use std::collections::BTreeSet;
    let names: BTreeSet<_> = imports.iter().map(|i| i.0.as_str()).collect();
    let mut used = BTreeSet::new();
    for f in &module.functions {
        let mut stack = vec![&f.return_value];
        stack.extend(f.locals.iter().map(|(_, expr)| expr));
        while let Some(expr) = stack.pop() {
            match expr {
                Expr::Integer(_) | Expr::Bool(_) | Expr::Name(_) => {}
                Expr::Negate(v) => stack.push(v),
                Expr::Add(a, b)
                | Expr::Subtract(a, b)
                | Expr::Multiply(a, b)
                | Expr::Equals(a, b) => {
                    stack.push(a);
                    stack.push(b);
                }
                Expr::Conditional {
                    condition,
                    when_true,
                    when_false,
                } => {
                    stack.push(condition);
                    stack.push(when_true);
                    stack.push(when_false);
                }
                Expr::Call { name, args } => {
                    if let Some(import) = names.get(name.as_str()) {
                        used.insert(*import);
                    }
                    stack.extend(args);
                }
            }
        }
    }
    used
}
