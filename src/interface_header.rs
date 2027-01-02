//! Generated interface files for one module of scalar functions.
//!
//! Naming follows atto-spec `language/header-ratification-v1.md`:
//! * `.attoh`: native declaration-only interface;
//! * `.atto.h`: C and C++ header;
//! * `.attoabi`: machine-readable contract.
//!
//! `.attoi` is the semantic interface of atto-spec
//! `proposals/generated-semantic-interfaces-v1.md`, for Atto callers.
//!
//! All four are rendered from one [`Interface`]. Every public function of the
//! unit must take and return only `int` and `bool`. Anything else is an error
//! that names the export, so an export is never left out silently.
//!
//! Two readings must agree. A strict pass over the source tokens finds the
//! public declarations: the checked program keeps neither `pub` nor erased
//! nominal types, so it cannot say what was exported. The ordinary checker then
//! compiles the unit, and each signature must match its typed function.
use crate::ast::Type;
use crate::check::TProgram;
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{self, Tok, Token};

pub const PROFILE: &str = "atto-header-module-scalar-v1";
/// Format and fingerprint domain of `.attoi`.
pub const SEMANTIC: &str = "atto-semantic-interface-scalar-v1";
const MAX_UNIT: usize = 128;

type R<T> = Result<T, Diagnostic>;
/// The module name, if any, and each public function with its position.
type Declarations = (Option<String>, Vec<(Function, Pos)>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scalar { Int, Bool }

impl Scalar {
    fn atto(self) -> &'static str { match self { Self::Int => "int", Self::Bool => "bool" } }
    fn c(self) -> &'static str { match self { Self::Int => "int64_t", Self::Bool => "bool" } }
    fn abi(self) -> &'static str { match self { Self::Int => "int64", Self::Bool => "bool" } }
    fn checked(self) -> Type { match self { Self::Int => Type::Int, Self::Bool => Type::Bool } }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function {
    pub name: String,
    pub params: Vec<(String, Scalar)>,
    pub ret: Scalar,
}

/// The checked public surface of one unit, with functions sorted by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interface {
    /// Logical identity such as `core/cmp`. Never a file path.
    pub unit: String,
    /// The `define module` name, when the unit declares one.
    pub module: Option<String>,
    pub functions: Vec<Function>,
}

fn error(pos: Pos, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, code, message)
}

/// `core/cmp`, `core/policy/mem`: lowercase segments that join into a C name.
fn valid_unit(unit: &str) -> bool {
    unit.len() <= MAX_UNIT && unit.split('/').all(|part| {
        part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            && !part.ends_with('_') && !part.contains("__")
    })
}

struct Scan<'t> { toks: &'t [Token], at: usize }

impl Scan<'_> {
    fn tok(&self) -> &Tok { self.peek(0) }
    fn peek(&self, n: usize) -> &Tok { self.toks.get(self.at + n).map_or(&Tok::Eof, |t| &t.tok) }
    fn pos(&self) -> Pos { self.toks.get(self.at).or(self.toks.last()).map_or(Pos { line: 1, col: 1 }, |t| t.pos) }
    fn word_at(&self, n: usize) -> Option<&str> {
        match self.peek(n) { Tok::Ident(s) => Some(s), _ => None }
    }
    fn is(&self, n: usize, word: &str) -> bool { self.word_at(n) == Some(word) }
    fn eat(&mut self, tok: &Tok) -> bool {
        let hit = self.tok() == tok;
        if hit { self.at += 1; }
        hit
    }
    fn ident(&mut self, what: &str) -> R<String> {
        match self.tok().clone() {
            Tok::Ident(s) if s.is_ascii() => { self.at += 1; Ok(s) }
            Tok::Ident(s) => Err(error(self.pos(), "E_HEADER_EXPORT", format!("'{s}' is not an ASCII name, so it has no C spelling"))),
            _ => Err(error(self.pos(), "E_SYNTAX", format!("expected {what}"))),
        }
    }

    /// Skip a braced body whose opening brace is the current token.
    fn skip_body(&mut self) -> R<()> {
        let start = self.pos();
        let mut depth = 0usize;
        loop {
            match self.tok() {
                Tok::LBrace => depth += 1,
                Tok::RBrace => depth = depth.saturating_sub(1),
                Tok::Eof => return Err(error(start, "E_EOF", "unterminated function body")),
                _ => {}
            }
            self.at += 1;
            if depth == 0 { return Ok(()); }
        }
    }

    /// One `int` or `bool`; every other type is named in the error.
    fn scalar(&mut self, export: &str, place: &str) -> R<Scalar> {
        let pos = self.pos();
        let reject = |what: String| error(pos, "E_HEADER_TYPE", format!(
            "cannot export '{export}': {place} is {what}; generated interfaces carry only int and bool"));
        let name = match self.tok() {
            Tok::Ident(s) => s.clone(),
            Tok::LParen => return Err(reject("a closure or tuple type".into())),
            _ => return Err(error(pos, "E_SYNTAX", format!("expected a type for {place} of '{export}'"))),
        };
        if name == "fnc" { return Err(reject("a closure type".into())); }
        if *self.peek(1) == Tok::Lt {
            return Err(reject(if name == "Future" { "a Future".into() } else { format!("the generic type {name}<...>") }));
        }
        let scalar = match name.as_str() {
            // One 64-bit type with three spellings.
            "int" | "i64" | "int64" => Scalar::Int,
            "bool" => Scalar::Bool,
            "mut" | "borrow" | "take" | "share" | "copy" | "rebind" | "byval" =>
                return Err(reject(format!("marked '{name}'"))),
            _ => return Err(reject(format!("of type {name}"))),
        };
        self.at += 1;
        Ok(scalar)
    }

    /// `name(params): type {`, starting at the name. Leaves the body unread.
    fn header(&mut self) -> R<Function> {
        let pos = self.pos();
        if *self.tok() == Tok::Star {
            return Err(error(pos, "E_HEADER_EFFECT", "cannot export a generator: generated interfaces carry only int and bool"));
        }
        let name = self.ident("an exported function name")?;
        if name == "main" {
            return Err(error(pos, "E_HEADER_EXPORT", "a unit that declares main is an executable, not a library interface"));
        }
        if *self.tok() == Tok::Lt {
            return Err(error(pos, "E_HEADER_GENERIC", format!("cannot export '{name}': generic functions have no single C signature")));
        }
        if !self.eat(&Tok::LParen) {
            return Err(error(self.pos(), "E_SYNTAX", format!("expected the parameter list of '{name}'")));
        }
        let mut params: Vec<(String, Scalar)> = Vec::new();
        while !self.eat(&Tok::RParen) {
            if !params.is_empty() && !self.eat(&Tok::Comma) {
                return Err(error(self.pos(), "E_HEADER_EXPORT", format!(
                    "cannot export '{name}': parameter '{}' has a default value or a modifier", params[params.len() - 1].0)));
            }
            let place = format!("parameter {}", params.len() + 1);
            // Both `int x` and `x: int` declare a parameter.
            if matches!(self.tok(), Tok::Ident(_)) && *self.peek(1) == Tok::Colon {
                let param = self.ident("a parameter name")?;
                self.at += 1;
                let ty = self.scalar(&name, &place)?;
                params.push((param, ty));
            } else {
                let ty = self.scalar(&name, &place)?;
                params.push((self.ident("a parameter name")?, ty));
            }
        }
        if !self.eat(&Tok::Colon) && !self.eat(&Tok::Arrow) {
            return Err(error(self.pos(), "E_HEADER_TYPE", format!("cannot export '{name}': the result type must be written as int or bool")));
        }
        let ret = self.scalar(&name, "the result")?;
        if *self.tok() != Tok::LBrace {
            return Err(error(self.pos(), "E_HEADER_EFFECT", format!(
                "cannot export '{name}': only a plain braced body may follow the result type (no throws or other effect clause)")));
        }
        Ok(Function { name, params, ret })
    }
}

/// Read every declaration of the unit. Public functions become exports,
/// private functions are skipped, and any other declaration is an error.
fn declarations(toks: &[Token]) -> R<Declarations> {
    let mut s = Scan { toks, at: 0 };
    let mut module: Option<String> = None;
    let mut braced = false;
    let mut open = false;
    let mut found: Vec<(Function, Pos)> = Vec::new();
    // `export pub fnc name;` may name a function declared without `pub`.
    let mut private: Vec<(String, usize)> = Vec::new();
    let mut directives: Vec<(String, Pos)> = Vec::new();
    loop {
        let pos = s.pos();
        if open && (if braced { *s.tok() == Tok::RBrace } else { s.is(0, "end") }) {
            s.at += 1;
            open = false;
            continue;
        }
        if *s.tok() == Tok::Eof {
            if open { return Err(error(pos, "E_EOF", "unterminated module")); }
            break;
        }
        if module.is_some() && !open {
            return Err(error(pos, "E_HEADER_UNIT", "an interface covers one module; found another declaration after it"));
        }
        if !open && s.is(0, "export") {
            if !s.is(1, "pub") {
                return Err(error(pos, "E_HEADER_EXPORT", "export directives must be 'export pub [fnc] name;'"));
            }
            s.at += 2;
            if s.is(0, "fnc") { s.at += 1; }
            let at = s.pos();
            let name = s.ident("a plain exported function name")?;
            if !s.eat(&Tok::Semi) {
                return Err(error(at, "E_HEADER_EXPORT", format!("cannot export '{name}': only functions have a generated interface")));
            }
            directives.push((name, at));
            continue;
        }
        // Accept `pub`, `define`, `pub define` and `define pub` before a declaration.
        let mut public = false;
        let mut define = false;
        loop {
            if !public && s.is(0, "pub") { public = true; }
            else if !define && s.is(0, "define") { define = true; }
            else { break; }
            s.at += 1;
        }
        if define && s.is(0, "module") {
            if open || !found.is_empty() || !private.is_empty() || !directives.is_empty() {
                return Err(error(pos, "E_HEADER_UNIT", "an interface covers one module; this file mixes a module with other declarations"));
            }
            s.at += 1;
            module = Some(s.ident("a module name")?);
            braced = s.eat(&Tok::LBrace);
            if !braced && !s.is(0, "as") {
                return Err(error(s.pos(), "E_HEADER_UNIT", "an interface needs a simple module name followed by 'as' or '{'"));
            }
            if !braced { s.at += 1; }
            open = true;
            continue;
        }
        if public && ["suspends", "susp", "async"].iter().any(|w| s.is(0, w)) {
            return Err(error(pos, "E_HEADER_EFFECT", "cannot export a suspending function: it returns a Future, and generated interfaces carry only int and bool"));
        }
        if !s.is(0, "fnc") {
            let what = match s.tok() {
                Tok::Ident(w) => format!("'{w}'"),
                Tok::At => "an annotation".into(),
                Tok::LBracket | Tok::LParen if public => "package or file visibility".into(),
                _ => "this declaration".into(),
            };
            let role = if public { "cannot export" } else { "unit contains" };
            return Err(error(pos, "E_HEADER_EXPORT", format!(
                "{role} {what}: generated interfaces cover units that declare only int and bool functions")));
        }
        s.at += 1;
        if public {
            let at = s.pos();
            found.push((s.header()?, at));
        } else {
            if *s.tok() == Tok::Star { s.at += 1; }
            let at = s.at;
            private.push((s.ident("a function name")?, at));
            while !matches!(s.tok(), Tok::LBrace | Tok::Eof) { s.at += 1; }
        }
        s.skip_body()?;
    }
    for (name, pos) in directives {
        if found.iter().any(|(f, _)| f.name == name) { continue; }
        let Some((_, at)) = private.iter().find(|(n, _)| *n == name) else {
            return Err(error(pos, "E_UNBOUND", format!("export '{name}' has no file-local function")));
        };
        found.push((Scan { toks, at: *at }.header()?, pos));
    }
    Ok((module, found))
}

/// Reject behaviour that the scalar signature would hide from a C caller.
fn pure_scalar(program: &TProgram) -> R<()> {
    let hidden = if !program.actors.is_empty() || !program.globals.is_empty() { "actor state" }
        else if !program.tasks.is_empty() || program.task_main { "suspension" }
        else if !program.generators.is_empty() { "generators" }
        else if !program.imports.is_empty() { "host calls such as output" }
        else if program.heap || program.strings { "heap or string storage" }
        else if program.guest_eh || program.raise_tag || program.catch_depth || program.arith_errors.is_some() { "throw, raise or trap" }
        else { return Ok(()); };
    Err(error(Pos { line: 1, col: 1 }, "E_HEADER_EFFECT",
        format!("unit uses {hidden}, which an int and bool interface cannot describe")))
}

/// Check `source` and return its public interface. `unit` is the logical
/// identity; it defaults to the module name and is required without a module.
pub fn interface(source: &str, unit: Option<&str>) -> R<Interface> {
    let start = Pos { line: 1, col: 1 };
    if source.len() > crate::SOURCE_CAP {
        return Err(error(start, "E_SOURCE_LIMIT", format!("source exceeds {} UTF-8 bytes", crate::SOURCE_CAP)));
    }
    let (module, mut found) = declarations(&lexer::lex(source)?)?;
    let unit = match unit.map(str::to_string).or_else(|| module.clone()) {
        Some(unit) if valid_unit(&unit) => unit,
        Some(unit) => return Err(error(start, "E_HEADER_UNIT",
            format!("'{unit}' is not a unit name such as core/cmp"))),
        None => return Err(error(start, "E_HEADER_UNIT", "a file without a module needs --unit, for example --unit core/cmp")),
    };
    if let Some(module) = &module {
        if unit.rsplit('/').next() != Some(module) {
            return Err(error(start, "E_HEADER_UNIT", format!("unit '{unit}' does not end with its module name '{module}'")));
        }
    }
    if found.is_empty() {
        return Err(error(start, "E_HEADER_EXPORT", "unit has no public functions"));
    }
    found.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    if let Some(pair) = found.windows(2).find(|w| w[0].0.name == w[1].0.name) {
        return Err(error(pair[1].1, "E_HEADER_EXPORT", format!(
            "cannot export '{}': overloads would share one C symbol", pair[1].0.name)));
    }
    let program = crate::check_library_program(source)?;
    pure_scalar(&program)?;
    for (f, pos) in &found {
        let checked = module.as_ref().map_or_else(|| f.name.clone(), |m| crate::module_lower::member_name(m, &f.name));
        let same = program.funcs.iter().filter(|t| t.name == checked).collect::<Vec<_>>();
        let agrees = matches!(same.as_slice(), [t] if t.ret == f.ret.checked()
            && t.params.iter().copied().eq(f.params.iter().map(|p| p.1.checked())));
        if !agrees {
            return Err(error(*pos, "E_HEADER_MISMATCH", format!(
                "the checked signature of '{}' differs from its declaration; no interface was written", f.name)));
        }
    }
    Ok(Interface { unit, module, functions: found.into_iter().map(|f| f.0).collect() })
}

/// Words a C or C++ compiler may refuse, or replace, as a parameter name.
fn c_reserved(name: &str) -> bool {
    const WORDS: &str = " alignas alignof and and_eq asm auto bitand bitor \
bool break case catch char char8_t char16_t char32_t class co_await co_return co_yield compl concept const const_cast \
consteval constexpr constinit continue decltype default delete do double dynamic_cast else enum explicit export extern \
false float for friend goto if inline int int64_t linux long mutable namespace new noexcept not not_eq nullptr operator \
or or_eq private protected public register reinterpret_cast requires restrict return short signed sizeof static \
static_assert static_cast struct switch template this thread_local throw true try typedef typeid typename typeof \
typeof_unqual union unix unsigned using virtual void volatile wchar_t while xor xor_eq ";
    WORDS.split(' ').any(|w| w == name) || name.starts_with('_')
}

impl Interface {
    /// The C symbol of one export. Atto names are kept, so two units could
    /// spell the same symbol; whoever ships several units must check for that.
    pub fn symbol(&self, function: &str) -> String {
        format!("atto_{}_{function}", self.unit.replace('/', "_"))
    }

    pub fn attoh(&self) -> String {
        let mut out = format!("// Generated by attoc --emit-header=atto. Do not edit.\n\
            // atto-header-profile: {PROFILE}\n// atto-unit: {}\n\
            // Declarations only. Nothing here runs when it is loaded.\n", self.unit);
        let indent = if self.module.is_some() { "  " } else { "" };
        if let Some(module) = &self.module { out += &format!("define module {module} as\n"); }
        for f in &self.functions {
            let params = f.params.iter().map(|(n, t)| format!("{n}: {}", t.atto())).collect::<Vec<_>>().join(", ");
            out += &format!("{indent}pub fnc {}({params}): {};\n", f.name, f.ret.atto());
        }
        if self.module.is_some() { out += "end\n"; }
        out
    }

    pub fn c_header(&self) -> String {
        let guard = format!("ATTO_{}_ATTO_H", self.unit.replace('/', "_").to_ascii_uppercase());
        let mut out = format!("/* Generated by attoc --emit-header=c. Do not edit. */\n\
            /* atto-header-profile: {PROFILE} */\n/* atto-unit: {} */\n\
            /* Calls are synchronous. Failed checked arithmetic ends in the provider's\n   \
            panic handler and never returns to the caller. */\n\
            #ifndef {guard}\n#define {guard}\n\n#include <stdint.h>\n\
            #ifndef __cplusplus\n#include <stdbool.h>\n#endif\n\n\
            #ifdef __cplusplus\nextern \"C\" {{\n#endif\n\n", self.unit);
        for f in &self.functions {
            // Parameter names are not part of the C ABI. Number them all when one
            // is a C or C++ word, so a replacement can never meet another name.
            let numbered = f.params.iter().any(|(n, _)| c_reserved(n));
            let params = f.params.iter().enumerate().map(|(i, (n, t))| {
                if numbered { format!("{} p{}", t.c(), i + 1) } else { format!("{} {n}", t.c()) }
            }).collect::<Vec<_>>().join(", ");
            let params = if params.is_empty() { "void".to_string() } else { params };
            out += &format!("{} {}({params});\n", f.ret.c(), self.symbol(&f.name));
        }
        out += &format!("\n#ifdef __cplusplus\n}}\n#endif\n\n#endif /* {guard} */\n");
        out
    }

    /// Canonical JSON, one function per line so that a change reads as a diff.
    /// Names are plain ASCII identifiers, so no value needs escaping.
    pub fn attoabi(&self) -> String {
        let list = |items: Vec<&str>| items.iter().map(|s| format!("\"{s}\"")).collect::<Vec<_>>().join(",");
        let module = self.module.as_ref().map_or("null".to_string(), |m| format!("\"{m}\""));
        let functions = self.functions.iter().map(|f| format!(
            "{{\"function\":\"{}\",\"symbol\":\"{}\",\"params\":[{}],\"param_types\":[{}],\"return_type\":\"{}\"}}",
            f.name, self.symbol(&f.name), list(f.params.iter().map(|p| p.0.as_str()).collect()),
            list(f.params.iter().map(|p| p.1.abi()).collect()), f.ret.abi())).collect::<Vec<_>>().join(",\n");
        format!("{{\"profile\":\"{PROFILE}\",\"unit\":\"{}\",\"module\":{module},\"abi\":\"cdecl\",\"effects\":[\"may_trap\"],\"functions\":[\n{functions}\n]}}\n", self.unit)
    }

    /// Semantic interface: what an Atto caller may rely on, with no C symbol or
    /// machine representation. Every empty list and `false` was checked, because
    /// [`interface`] rejects a unit that has the feature. What was not checked is
    /// listed under `not_covered`.
    ///
    /// The last line holds SHA-256 of [`SEMANTIC`], a zero byte, and every byte
    /// before that line. It identifies the interface. It does not authenticate it.
    pub fn attoi(&self) -> String {
        let module = self.module.as_ref().map_or("null".to_string(), |m| format!("\"{m}\""));
        let functions = self.functions.iter().map(|f| {
            let params = f.params.iter().map(|(n, t)| format!(
                "{{\"name\":\"{n}\",\"type\":\"{}\",\"ownership\":\"copy\",\"default\":null}}", t.atto()))
                .collect::<Vec<_>>().join(",");
            format!("{{\"name\":\"{}\",\"generics\":[],\"params\":[{params}],\"result\":\"{}\",\"throws\":[],\"suspends\":false,\"may_trap\":true}}",
                f.name, f.ret.atto())
        }).collect::<Vec<_>>().join(",\n");
        let mut out = format!("{{\"format\":\"{SEMANTIC}\",\"unit\":\"{}\",\"module\":{module},\"capabilities\":[],\
            \"not_covered\":[\"package_identity\",\"body_dependencies\",\"trap_conditions\"],\"functions\":[\n{functions}\n],\n", self.unit);
        let digest = crate::sha256::hex_digest(format!("{SEMANTIC}\0{out}").as_bytes());
        out += &format!("\"api_sha256\":\"{digest}\"}}\n");
        out
    }
}
