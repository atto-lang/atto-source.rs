//! Index-only linking of one source with the relative files it imports.
//!
//! `attoc --check FILE --index OUT` describes FILE and nothing else, but the
//! checker needs the imported declarations to resolve FILE's calls. This lane
//! loads them through the caller's confined loader, checks the linked program
//! once, then keeps only FILE's own facts. A call into another file is named
//! by that file (`src/math.atto::square/1`), and every file that was read is
//! reported with its hash so a consumer knows when the facts went stale.
//!
//! No artifact is ever published from here. Three import forms are linked:
//! * everything the ordinary one-hop file linker accepts, through that linker;
//! * the same function imports over several hops, through the project linker;
//! * `import module name from "./file"`, the module spelling real projects use.
//!   The imported file may hold only modules. Member visibility is enforced.
//!   File-level module visibility is not: the spelling predates `pub` modules.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::diag::{Diagnostic, Pos};
use crate::index_export::{Callee, FnRecord, Node};
use crate::lexer::{self, Tok, Token};
use crate::{import_link, module_lower, parser};

type R<T> = Result<T, Diagnostic>;
const MAX_FILES: usize = 64;
const MAX_TOKENS: usize = 262_144;

fn err(pos: Pos, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, code, message)
}
fn word(t: Option<&Token>, name: &str) -> bool {
    matches!(t.map(|t| &t.tok), Some(Tok::Ident(s)) if s == name)
}
fn name_at(t: &[Token], i: usize) -> Option<&str> {
    match t.get(i).map(|t| &t.tok) { Some(Tok::Ident(s)) => Some(s), _ => None }
}
fn start() -> Pos { Pos { line: 1, col: 1 } }

/// Report a problem found in an imported file against the file being indexed.
fn within(path: &Path, d: &Diagnostic) -> Diagnostic {
    err(start(), d.code, format!("in imported file {}:{}:{}: {}", path.display(), d.pos.line, d.pos.col, d.message))
}

struct ModuleImport { name: String, path: PathBuf, pos: Pos }

/// Resolve `./x` or `../x` against the importing file, or `+x` against the
/// package root. `.atto` is optional.
fn module_path(importer: &Path, value: &str, pos: Pos) -> R<PathBuf> {
    if value.contains('\\') || value.contains('\0') {
        return Err(err(pos, "E_IMPORT_PATH", "file import requires a relative ./ or ../ path"));
    }
    let (folder, value) = match crate::project_root_import::below_root(value, pos)? {
        Some(path) => (Path::new(""), path),
        None => (importer.parent().unwrap_or(Path::new("")), value),
    };
    let mut path = PathBuf::new();
    for c in folder.components().chain(Path::new(value).components()) {
        match c {
            Component::CurDir => {}
            Component::Normal(s) => path.push(s),
            Component::ParentDir if path.pop() => {}
            Component::ParentDir => return Err(err(pos, "E_IMPORT_PATH", "import escapes project root")),
            _ => return Err(err(pos, "E_IMPORT_PATH", "absolute import paths are forbidden")),
        }
    }
    match path.extension() {
        Some(e) if e == "atto" => {}
        Some(_) => return Err(err(pos, "E_IMPORT_PATH", "imports must target .atto files")),
        None => { path.set_extension("atto"); }
    }
    Ok(path)
}

/// Take relative `import module x from "./x";` clauses out of a file, leaving
/// spaces so every remaining token keeps its position.
fn split_module_imports(source: &str, logical: &Path) -> R<(Vec<ModuleImport>, String)> {
    if source.len() > crate::SOURCE_CAP {
        return Err(err(start(), "E_SOURCE_LIMIT", format!("source exceeds {} UTF-8 bytes", crate::SOURCE_CAP)));
    }
    if !source.contains("import") { return Ok((Vec::new(), source.to_owned())); }
    let t = lexer::lex(source)?;
    let mut found = Vec::new();
    let mut spans = Vec::new();
    let mut i = 0;
    if word(t.first(), "use") {
        i = t.iter().position(|t| t.tok == Tok::Semi).map_or(t.len(), |n| n + 1);
    }
    while word(t.get(i), "import") {
        let end = (i..t.len()).find(|&n| t[n].tok == Tok::Semi).unwrap_or(t.len());
        if let ([_, _, _, _, Token { tok: Tok::Str(value), .. }], Some(name)) = (&t[i..end], name_at(&t, i + 2)) {
            if word(t.get(i + 1), "module") && word(t.get(i + 3), "from")
                && crate::project_root_import::is_file(value) {
                let pos = t[i].pos;
                found.push(ModuleImport { name: name.to_owned(), path: module_path(logical, value, pos)?, pos });
                spans.push((pos, t[end].pos));
            }
        }
        i = end + 1;
    }
    if spans.is_empty() { return Ok((found, source.to_owned())); }
    let (mut line, mut col, mut out) = (1, 1, String::with_capacity(source.len()));
    for c in source.chars() {
        let here = (line, col);
        let inside = spans.iter().any(|(a, b)| (a.line, a.col) <= here && here <= (b.line, b.col));
        out.push(if inside && c != '\n' { ' ' } else { c });
        if c == '\n' { line += 1; col = 1; } else { col += 1; }
    }
    Ok((found, out))
}

/// Drop file-level `export …;` directives; they never change what a call means.
fn without_exports(t: Vec<Token>) -> R<Vec<Token>> {
    let (mut out, mut depth, mut i) = (Vec::with_capacity(t.len()), 0usize, 0);
    while i < t.len() {
        if depth == 0 && word(t.get(i), "export") && word(t.get(i + 1), "pub") {
            i = crate::visibility_lower::parse_export_directive(&t, i)?.1;
            continue;
        }
        match t[i].tok {
            Tok::LBrace => depth += 1,
            Tok::RBrace => depth = depth.saturating_sub(1),
            _ => {}
        }
        out.push(t[i].clone());
        i += 1;
    }
    Ok(out)
}

/// Names a flattened program would expose to every file: top-level functions.
fn top_functions(t: &[Token]) -> BTreeSet<String> {
    let (mut depth, mut out) = (0usize, BTreeSet::new());
    for (i, x) in t.iter().enumerate() {
        match &x.tok {
            Tok::LBrace => depth += 1,
            Tok::RBrace => depth = depth.saturating_sub(1),
            Tok::Ident(s) if depth == 0 && (s == "fnc" || s == "routine") => {
                if let Some(n) = name_at(t, i + 1) { out.insert(n.to_owned()); }
            }
            _ => {}
        }
    }
    out
}

/// Reads each file once and remembers what was read, including failures.
struct Loader<F> { load: F, entry: PathBuf, seen: BTreeMap<PathBuf, Result<String, io::ErrorKind>> }
impl<F: FnMut(&Path) -> io::Result<String>> Loader<F> {
    fn get(&mut self, path: &Path) -> io::Result<String> {
        if path == self.entry {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "file imports itself"));
        }
        if !self.seen.contains_key(path) {
            if self.seen.len() >= MAX_FILES {
                return Err(io::Error::new(io::ErrorKind::QuotaExceeded, "too many imported files"));
            }
            let loaded = (self.load)(path).map_err(|e| e.kind());
            self.seen.insert(path.to_owned(), loaded);
        }
        self.seen[path].clone().map_err(io::Error::from)
    }
}

/// Which file each linked declaration came from.
#[derive(Default)]
pub struct Links {
    entry: PathBuf,
    /// Linked function symbol -> file and the name written there.
    symbols: BTreeMap<String, (PathBuf, String)>,
    /// Imported module name -> file.
    modules: BTreeMap<String, PathBuf>,
    /// File holding the reported error, when the linker already knows it.
    origin: Option<PathBuf>,
    /// Every file read besides the entry; `None` when it could not be read.
    pub dependencies: Vec<(PathBuf, Option<String>)>,
}

/// Check `source` together with the files it imports.
pub fn compile<F>(source: &str, logical: &Path, load: F) -> (R<Vec<u8>>, Links)
where F: FnMut(&Path) -> io::Result<String> {
    let _session = crate::attributes::session();
    let mut loader = Loader { load, entry: logical.to_owned(), seen: BTreeMap::new() };
    let mut links = Links { entry: logical.to_owned(), ..Links::default() };
    let result = link(source, logical, &mut loader, &mut links);
    links.dependencies = loader.seen.into_iter()
        .map(|(path, text)| (path, text.ok().map(|t| crate::sha256::hex_digest(t.as_bytes()))))
        .collect();
    (result, links)
}

fn link<F>(source: &str, logical: &Path, loader: &mut Loader<F>, links: &mut Links) -> R<Vec<u8>>
where F: FnMut(&Path) -> io::Result<String> {
    let (own_modules, entry_text) = split_module_imports(source, logical)?;
    // Which modules each file may name, checked once all modules are known.
    let mut visible = BTreeMap::<PathBuf, BTreeSet<String>>::new();
    let mut wanted = VecDeque::new();
    let mut want = |file: &Path, found: Vec<ModuleImport>, wanted: &mut VecDeque<(PathBuf, ModuleImport)>| {
        let names = visible.entry(file.to_owned()).or_default();
        for m in found { names.insert(m.name.clone()); wanted.push_back((file.to_owned(), m)); }
    };
    want(logical, own_modules, &mut wanted);

    // Follow function imports. Unreadable or unsupported ones are left for the
    // real linker below, which owns their diagnostics.
    let mut functions = BTreeMap::<PathBuf, String>::new();
    let mut several_hops = false;
    let planned = crate::library::expand_for_file_linker(&entry_text).unwrap_or_else(|_| entry_text.clone());
    let mut queue = VecDeque::from([(logical.to_owned(), planned)]);
    while let Some((file, text)) = queue.pop_front() {
        for path in import_link::relative_imports(&text, &file) {
            several_hops |= file != logical;
            if functions.contains_key(&path) { continue; }
            let Ok(raw) = loader.get(&path) else { continue };
            let (found, text) = split_module_imports(&raw, &path).map_err(|d| within(&path, &d))?;
            want(&path, found, &mut wanted);
            functions.insert(path.clone(), text.clone());
            queue.push_back((path, text));
        }
    }

    // Follow module imports. Cycles are allowed: each file is linked once.
    let mut module_files = BTreeMap::<PathBuf, (Vec<Token>, BTreeSet<String>)>::new();
    let mut extra = Vec::new();
    while let Some((importer, want_module)) = wanted.pop_front() {
        let ModuleImport { name, path, pos } = want_module;
        let at = |d: Diagnostic| if importer == logical { d } else { within(&importer, &d) };
        if path == logical { continue; } // back to the file being indexed
        if !module_files.contains_key(&path) {
            let raw = loader.get(&path).map_err(|e| at(err(pos, "E_IMPORT",
                format!("cannot load source {}: {}", path.display(), crate::import_link::load_reason(&e)))))?;
            let (tokens, found, names) = module_file(&raw, &path).map_err(|d| within(&path, &d))?;
            want(&path, found, &mut wanted);
            for n in &names {
                if let Some(other) = links.modules.insert(n.clone(), path.clone()) {
                    return Err(at(err(pos, "E_DUPLICATE", format!("module '{n}' is declared by both {} and {}",
                        other.display(), path.display()))));
                }
            }
            extra.extend(tokens.iter().filter(|t| t.tok != Tok::Eof).cloned());
            if extra.len() > MAX_TOKENS {
                return Err(at(err(pos, "E_SOURCE_LIMIT", "linked source token budget exceeded")));
            }
            module_files.insert(path.clone(), (tokens, names));
        }
        if !module_files[&path].1.contains(&name) {
            return Err(at(err(pos, "E_UNBOUND", format!("{} does not declare module '{name}'", path.display()))));
        }
    }

    // Linking flattens files, so refuse a name the writing file cannot see.
    let entry_tokens = lexer::lex(&entry_text)?;
    if !extra.is_empty() {
        let entry_functions = top_functions(&entry_tokens);
        let check = |file: &Path, tokens: &[Token], own: &BTreeSet<String>, modules: bool| -> R<()> {
            let seen = visible.get(file);
            for (i, t) in tokens.iter().enumerate() {
                let Tok::Ident(n) = &t.tok else { continue };
                if i > 0 && tokens[i - 1].tok == Tok::Dot { continue; }
                let next = tokens.get(i + 1).map(|t| &t.tok);
                if next == Some(&Tok::Dot) && links.modules.contains_key(n)
                    && !own.contains(n) && !seen.is_some_and(|s| s.contains(n)) {
                    return Err(err(t.pos, "E_UNBOUND", format!("module '{n}' is not imported by this file")));
                }
                if modules && next == Some(&Tok::LParen) && entry_functions.contains(n)
                    && !(i > 0 && (word(tokens.get(i - 1), "fnc") || word(tokens.get(i - 1), "routine"))) {
                    return Err(err(t.pos, "E_UNBOUND", format!("function '{n}' is outside this file's import scope")));
                }
            }
            Ok(())
        };
        check(logical, &entry_tokens, &BTreeSet::new(), false)?;
        for (path, (_, names)) in &module_files {
            // Sibling calls are already bound to their module here.
            let raw = loader.get(path).map_err(|_| err(start(), "E_IMPORT", "imported source disappeared"))?;
            let (_, text) = split_module_imports(&raw, path)?;
            let bound = module_lower::lower_with_manifest(without_exports(lexer::lex(&text)?)?)?;
            check(path, &bound.tokens, names, true).map_err(|d| within(path, &d))?;
        }
        for (path, text) in &functions {
            check(path, &lexer::lex(text)?, &BTreeSet::new(), false).map_err(|d| within(path, &d))?;
        }
    }

    let mut bodies = crate::project_body_origin::Bodies::new();
    let mut origin = None;
    let result = if several_hops {
        project(&entry_text, logical, &functions, extra, &mut bodies, &mut origin)
    } else {
        crate::compile_with_import_links(&entry_text, logical, |path| {
            let raw = loader.get(path)?;
            split_module_imports(&raw, path).map(|(_, text)| text)
                .map_err(|d| io::Error::new(io::ErrorKind::InvalidData, d.message))
        }, &mut origin, extra, &mut bodies)
    };
    links.symbols = bodies.into_iter().map(|(symbol, (path, f, _))| (symbol, (path, f.name))).collect();
    links.origin = origin;
    result
}

/// Function imports that reach further than one file.
fn project(entry: &str, logical: &Path, functions: &BTreeMap<PathBuf, String>, extra: Vec<Token>,
    bodies: &mut crate::project_body_origin::Bodies, origin: &mut Option<PathBuf>) -> R<Vec<u8>> {
    let unnamed = || err(start(), "E_IMPORT_PATH", "import paths must be UTF-8");
    let mut texts = vec![(slashed(logical).ok_or_else(unnamed)?, entry)];
    for (path, text) in functions { texts.push((slashed(path).ok_or_else(unnamed)?, text)); }
    for (path, text) in &texts {
        if parser::Parser::has_named_stage(&lexer::lex(text)?) {
            return Err(err(start(), "E_UNSUPPORTED",
                format!("{path}: named pipeline stages require a closed single-file source")));
        }
    }
    let files: BTreeMap<&str, (&str, u16)> = texts.iter().enumerate()
        .map(|(i, (path, text))| (path.as_str(), (*text, i as u16))).collect();
    let linked = import_link::link_project_graph(&texts[0].0, &files).map_err(|d| {
        *origin = d.file_index.and_then(|i| texts.get(i as usize)).map(|(p, _)| PathBuf::from(p));
        d.diagnostic
    })?;
    *bodies = linked.bodies;
    crate::compile_linked_tokens(with_extra(linked.tokens, extra), logical, bodies)
}

pub(crate) fn with_extra(mut tokens: Vec<Token>, extra: Vec<Token>) -> Vec<Token> {
    if extra.is_empty() { return tokens; }
    let end = tokens.pop();
    tokens.extend(extra);
    tokens.extend(end);
    tokens
}

pub fn slashed(path: &Path) -> Option<String> {
    path.iter().map(|p| p.to_str()).collect::<Option<Vec<_>>>().map(|p| p.join("/"))
}

type ModuleFile = (Vec<Token>, Vec<ModuleImport>, BTreeSet<String>);
fn module_file(raw: &str, path: &Path) -> R<ModuleFile> {
    let (found, text) = split_module_imports(raw, path)?;
    let tokens = without_exports(lexer::lex(&text)?)?;
    if let Some(t) = tokens.iter().find(|t| word(Some(t), "import")) {
        return Err(err(t.pos, "E_UNSUPPORTED", "an imported module file may import only relative modules"));
    }
    let lowered = module_lower::lower_with_manifest(tokens.clone())?;
    if let Some(pos) = lowered.outside {
        return Err(err(pos, "E_UNSUPPORTED", "an imported module file may declare only modules"));
    }
    Ok((tokens, found, lowered.modules.into_iter().map(|m| m.name).collect()))
}

enum Home<'a> { Own, File(&'a Path), Library }

impl Links {
    fn home(&self, r: &FnRecord, lines: usize) -> Home<'_> {
        let path = self.symbols.get(&r.qname).map(|(path, _)| path)
            .or_else(|| module_lower::member_owner(&r.qname).and_then(|m| self.modules.get(m)));
        match path {
            Some(path) if *path != self.entry => Home::File(path),
            Some(_) => Home::Own,
            // The library expander appends its sources after the entry text.
            None if r.pos.line as usize > lines => Home::Library,
            None => Home::Own,
        }
    }

    fn written_name(&self, qname: &str) -> String {
        self.symbols.get(qname).map_or_else(|| module_lower::written_name(qname), |(_, name)| name.clone())
    }

    /// Keep only the indexed file's records, name its declarations as written,
    /// and point calls that leave the file at the file they land in.
    pub fn own_records(&self, records: Vec<FnRecord>, lines: usize, unit: &dyn Fn(&Path) -> String) -> Vec<FnRecord> {
        let mut counts = BTreeMap::<(&str, u32), usize>::new();
        for r in &records { *counts.entry((&r.qname, r.arity)).or_default() += 1; }
        let target = |r: &FnRecord| match self.home(r, lines) {
            Home::Own => None,
            Home::Library => Some(Callee::Builtin(self.written_name(&r.qname))),
            Home::File(path) => {
                let key = format!("{}::{}/{}", unit(path), self.written_name(&r.qname), r.arity);
                // An overload's number is private to the build that chose it.
                Some(if counts[&(r.qname.as_str(), r.arity)] == 1 { Callee::Linked(key) } else { Callee::Named(key) })
            }
        };
        let by_index: BTreeMap<u32, Callee> = records.iter()
            .filter_map(|r| target(r).map(|t| (r.index, t))).collect();
        let mut by_name = BTreeMap::<String, Option<Callee>>::new();
        for r in &records {
            // More than one record under a name leaves the call unresolved.
            by_name.entry(r.qname.clone()).and_modify(|t| *t = None).or_insert_with(|| target(r));
        }
        let own: BTreeSet<u32> = records.iter().filter(|r| matches!(self.home(r, lines), Home::Own))
            .map(|r| r.index).collect();
        let callee = |c: &mut Callee| match c {
            Callee::Func(i) => if let Some(t) = by_index.get(i) { *c = t.clone(); },
            Callee::Named(n) => match by_name.get(n) {
                Some(Some(t)) => *c = t.clone(),
                _ => *n = module_lower::written_name(n),
            },
            Callee::Builtin(n) | Callee::Spawn(n) | Callee::Send(Some(n)) => *n = module_lower::written_name(n),
            Callee::Linked(_) | Callee::Send(None) => {}
        };
        let node = |n: &mut Node| match n {
            Node::CalleeRet(c) | Node::Param(c, _) => callee(c),
            Node::Field(f) => *f = module_lower::written_name(f),
            Node::Slot(_) | Node::Ret => {}
        };
        records.into_iter().filter(|r| own.contains(&r.index)).map(|mut r| {
            r.qname = self.written_name(&r.qname);
            r.owner = module_lower::written_name(&r.owner);
            r.ret = module_lower::written_name(&r.ret);
            for b in &mut r.ix.bindings { b.ty = module_lower::written_name(&b.ty); }
            for c in &mut r.ix.calls { callee(&mut c.callee); }
            for f in &mut r.ix.flows { node(&mut f.dst); node(&mut f.src); }
            for f in &mut r.ix.field_refs { f.0 = module_lower::written_name(&f.0); }
            r
        }).collect()
    }

    /// Say which imported file an error belongs to. The linked program mixes
    /// positions from several files, so a bare position would mislead.
    pub fn attribute(&self, records: &[FnRecord], lines: usize, d: Diagnostic) -> Diagnostic {
        let failed = records.iter().rev().find(|r| r.rejected.is_some());
        if let Some(Home::File(path)) = failed.map(|r| self.home(r, lines)) { return within(path, &d); }
        match &self.origin {
            Some(path) if *path != self.entry => within(path, &d),
            _ => d,
        }
    }
}
