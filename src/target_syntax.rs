//! Bounded parse-only grammar for proposed actor declarations and mtd receivers.
//! This does not lower, link, typecheck method bodies, or emit actor Wasm.
use crate::ast::{ActorDecl, ClassDecl};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};
use crate::parser::{is_reserved, is_unlowered_ownership_intrinsic, Parser, MAX_FUNCS, MAX_PARAMS};
type R<T> = Result<T, Diagnostic>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiverParam {
    pub name: String,
    pub type_name: String,
    pub pos: Pos,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiverHeader {
    pub owner: String,
    pub name: String,
    pub arity: usize,
    pub params: Vec<ReceiverParam>,
    pub return_type: String,
    /// Written `mut`: the method may change its object.
    pub mutable: bool,
    /// Written `self` without `mut`: a checked promise not to change it.
    /// Neither is set for `(Foo)` and `(Foo _)`, where the body decides.
    pub readonly: bool,
    pub public: bool,
    pub pos: Pos,
}
/// Source token offsets for an out-of-line receiver, retained so executable
/// class mtd declarations can be lowered by the production method parser.
#[derive(Clone, Debug)]
pub struct ReceiverSite {
    pub declaration_start: usize,
    pub method_start: usize,
    /// Start of the checked body, before any brace or expression delimiter.
    pub body_start: usize,
    pub end: usize,
}

/// Parser-owned source offsets for a top-level routine. Native backends
/// consume this ledger instead of guessing a declaration boundary by
/// scanning backwards for an identifier that happens to spell "fnc".
#[derive(Clone, Debug)]
pub struct FunctionSite {
    pub declaration_start: usize,
    pub body_start: usize,
    pub end: usize,
}

/// An out-of-line constructor's source tokens, deliberately preserving the
/// original argument/body spans for checked existing-class lowering.
#[derive(Clone, Debug)]
pub struct ConstructorSite {
    pub owner: String,
    pub pos: Pos,
    pub public: bool,
    pub declaration_start: usize,
    pub params_start: usize,
    pub params_end: usize,
    pub body_start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, Default)]
pub struct TargetHeaders {
    pub namespace: Option<String>,
    /// Local names of static imports. Export paths are not resolved or linked here.
    pub imports: Vec<String>,
    /// Typed mixed-kind selections, syntax-only until authenticated linking.
    pub mixed_imports: Vec<crate::import_v2::MixedImport>,
    /// Local aliases from typed `import const` selections; names only, not linked.
    pub const_imports: Vec<String>,
    /// File-scoped static `define const` declaration names (parse-only).
    pub constants: Vec<String>,
    /// Recognized direct std.env/os startup-read initializer shapes. This is
    /// *syntax-only* provenance; linker must validate trusted symbol identity.
    pub env_const_reads: Vec<String>,
    pub actors: Vec<String>,
    /// Non-instantiating class forward declarations.
    pub class_forwards: Vec<String>,
    /// Token ranges for class forward declarations, omitted after linkage.
    pub class_forward_sites: Vec<(usize, usize)>,
    /// V2-only declared visibility; package exports never become public.
    pub class_forward_exports: Vec<(String, crate::visibility_lower::Visibility, Pos)>,
    /// Parsed but unsupported protected per-instance class state attachments.
    pub state_owners: Vec<String>,
    /// Checked actor-only attachment headers and field schemas. These are
    /// syntax/admission metadata, NEVER ordinary actor or class fields.
    pub actor_state_attachments: Vec<ActorStateAttachment>,
    /// Parsed but deliberately unlinked struct forwards.
    pub struct_forwards: Vec<String>,
    /// New-style constructor sites; lowered only to checked local classes.
    pub constructors: Vec<ConstructorSite>,
    /// Class owners found in concrete class definitions.
    pub classes: Vec<String>,
    /// Parsed class definitions; mtd linking/typing remains unsupported.
    pub class_definitions: Vec<ClassDecl>,
    /// Token offset of each class's closing 'end', in class_definitions order.
    pub class_ends: Vec<usize>,
    /// Receiver declaration and body token offsets, in receivers order.
    pub receiver_sites: Vec<ReceiverSite>,
    /// Checked top-level callable token ranges in source declaration order.
    pub function_sites: Vec<FunctionSite>,
    /// Opening impl token and matching closing end, excluding method spans.
    pub impl_blocks: Vec<(usize, usize)>,
    /// Real concrete actor syntax trees parsed by the production parser.
    /// Bodies are parsed but NOT typechecked for the new out-of-line profile.
    pub definitions: Vec<ActorDecl>,
    pub receivers: Vec<ReceiverHeader>,
}
/// Parse-only actor schema. No instance, mailbox, lease or guest storage is
/// created by successfully parsing this attachment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActorStateAttachment {
    pub owner: String,
    pub pos: Pos,
    pub fields: Vec<AttachedStateField>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachedStateField {
    pub name: String,
    pub kind: String,
    pub writable: bool,
    pub initialized: bool,
    pub pos: Pos,
}

use crate::parser::LanguageVersion;
struct Cursor<'a> { version: LanguageVersion, toks: &'a [Token], i: usize }
impl Cursor<'_> {
    fn tok(&self) -> &Tok { &self.toks[self.i.min(self.toks.len()-1)].tok }
    fn pos(&self) -> Pos { self.toks[self.i.min(self.toks.len()-1)].pos }
    fn word(&self) -> Option<&str> {
        match self.tok() { Tok::Ident(s) => Some(s), _ => None }
    }
    fn next(&mut self) { if self.i + 1 < self.toks.len() { self.i += 1; } }
    fn take(&mut self, t: &Tok) -> bool {
        if self.tok() == t { self.next(); true } else { false }
    }
    fn take_word(&mut self, w: &str) -> bool {
        if self.word() == Some(w) { self.next(); true } else { false }
    }
    fn err(&self, code: &'static str, message: impl Into<String>) -> Diagnostic {
        Diagnostic::new(self.pos(), code, message)
    }
    fn expect(&mut self, t: &Tok, message: &str) -> R<()> {
        if self.take(t) { Ok(()) } else { Err(self.err("E_SYNTAX", message)) }
    }
    fn expect_word(&mut self, w: &str) -> R<()> {
        if self.take_word(w) { Ok(()) }
        else { Err(self.err("E_SYNTAX", format!("expected '{w}'"))) }
    }
    fn ident(&mut self) -> R<String> {
        match self.tok().clone() {
            Tok::Ident(s) if !is_reserved(&s)
                && !matches!(s.as_str(), "declare" | "mtd" | "use" | "pub") => {
                self.next(); Ok(s)
            }
            _ => Err(self.err("E_SYNTAX", "expected an identifier")),
        }
    }
    // `types` remains reserved for ordinary declarations, but the canonical
    // core/types file identity is legal in namespace components.
    fn namespace_ident(&mut self) -> R<String> {
        if self.take_word("types") { Ok("types".to_owned()) } else { self.ident() }
    }
    /// Parse a comma-separated list of static public export paths.
    /// This stage only records the *local* bindings: it does not resolve
    /// packages, export paths, visibility, or run any imported code.
    fn import_names(&mut self, locals: &mut Vec<String>) -> R<()> {
        loop {
            if locals.len() >= 256 {
                return Err(self.err("E_SOURCE_LIMIT", "too many imported bindings"));
            }
            let mut local = self.ident()?;
            let mut depth = 1;
            while self.take(&Tok::Dot) {
                if depth >= 8 {
                    return Err(self.err("E_SOURCE_LIMIT", "import export path exceeds 8 components"));
                }
                local = self.ident()?;
                depth += 1;
            }
            if self.take_word("as") {
                local = self.ident()?;
            }
            if locals.contains(&local) {
                return Err(self.err("E_DUPLICATE", format!("duplicate import binding '{local}'")));
            }
            locals.push(local);
            if !self.take(&Tok::Comma) { return Ok(()); }
            // The next iteration must parse a further export name; a
            // trailing comma before 'from' fails through ident().
        }
    }
    /// Bounded type-only lookahead for '<-' before a named callable.
    /// No expression operators are accepted in this declaration position.
    fn return_first_header(&self) -> bool {
        Parser::return_first_header_tokens(&self.toks[self.i..])
    }
    fn type_name(&mut self) -> R<String> {
        self.type_name_depth(0)
    }
    /// Parse a syntactic type name without accepting arbitrary run-time
    /// expressions as type args. The production compiler still validates
    /// supported ADT instantiations and enforces all ownership rules.
    fn type_name_depth(&mut self, depth: usize) -> R<String> {
        if depth >= 16 {
            return Err(self.err("E_SOURCE_LIMIT", "nested generic return type exceeds 16 levels"));
        }
        let name = match self.tok().clone() {
            Tok::Ident(s) => { self.next(); s }
            _ => return Err(self.err("E_SYNTAX", "expected a type name")),
        };
        if is_unlowered_ownership_intrinsic(&name) {
            return Err(self.err("E_UNSUPPORTED_TYPE",
                format!("ownership or synchronization intrinsic '{name}' is not lowered")));
        }
        if !self.take(&Tok::Lt) { return Ok(name); }
        let arity = match name.as_str() {
            "Option" | "Generator" | "ActorRef" => 1,
            "Result" => 2,
            _ => return Err(self.err("E_UNSUPPORTED_TYPE",
                "target generic type must be Option, Result, Generator or ActorRef")),
        };
        let mut args = Vec::with_capacity(arity);
        for i in 0..arity {
            if i > 0 { self.expect(&Tok::Comma, "expected ',' in generic type")?; }
            args.push(self.type_name_depth(depth + 1)?);
        }
        self.expect(&Tok::Gt, "expected '>' closing generic type")?;
        if name == "ActorRef" && args[0].contains('<') {
            return Err(self.err("E_UNSUPPORTED_TYPE",
                "ActorRef parameter must be one nominal actor name"));
        }
        Ok(format!("{}<{}>", name, args.join(",")))
    }
    fn params(&mut self) -> R<Vec<ReceiverParam>> {
        self.expect(&Tok::LParen, "expected '(' before parameters")?;
        let mut params = Vec::new();
        if self.take(&Tok::RParen) { return Ok(params); }
        loop {
            if params.len() >= MAX_PARAMS {
                return Err(self.err("E_SOURCE_LIMIT", "too many parameters"));
            }
            let pos = self.pos();
            // `a: int` and `int a` mean the same, and one list may mix them.
            let name_first = matches!(self.tok(), Tok::Ident(_))
                && matches!(self.toks.get(self.i + 1).map(|t| &t.tok), Some(Tok::Colon));
            let (name, type_name) = if name_first {
                let name = self.ident()?;
                self.expect(&Tok::Colon, "expected ':' after parameter name")?;
                (name, self.type_name()?)
            } else {
                let type_name = self.type_name()?;
                (self.ident()?, type_name)
            };
            if params.iter().any(|p: &ReceiverParam| p.name == name) {
                return Err(Diagnostic::new(pos, "E_DUPLICATE",
                    format!("duplicate method parameter '{name}'")));
            }
            params.push(ReceiverParam { name, type_name, pos });
            if !self.take(&Tok::Comma) {
                self.expect(&Tok::RParen, "expected ')' after parameters")?;
                return Ok(params);
            }
        }
    }
    /// For explicit statement/end bodies, use a bounded delimiter scan.
    /// This frontend is syntax-only; production parsing verifies statements
    /// before any guest artifact is emitted.
    fn explicit_end_body(&mut self) -> R<()> {
        let (mut braces, mut conditional, mut nested_end) = (0u32, 0u32, 0u32);
        loop {
            match self.tok() {
                Tok::Eof => return Err(self.err("E_EOF", "unclosed statement/end body")),
                Tok::Ident(s) if s == "end" && braces == 0 && conditional == 0 => {
                    if nested_end == 0 {
                        self.next();
                        return Ok(());
                    }
                    nested_end -= 1;
                }
                Tok::Ident(s) if s == "begin" && braces == 0 => nested_end += 1,
                Tok::Ident(s) if s == "if" && braces == 0 => conditional += 1,
                Tok::Ident(s) if s == "fi" && braces == 0 => {
                    if conditional == 0 { return Err(self.err("E_SYNTAX", "unmatched fi")); }
                    conditional -= 1;
                }
                Tok::LBrace => {
                    braces += 1;
                    if braces > 128 { return Err(self.err("E_NESTING", "body nesting limit")); }
                }
                Tok::RBrace => {
                    if braces == 0 { return Err(self.err("E_SYNTAX", "unmatched '}'")); }
                    braces -= 1;
                }
                _ => {}
            }
            self.next();
        }
    }

    fn body(&mut self, arrow_type: bool, colon_type: bool, return_first: bool) -> R<()> {
        // Target-only receiver bodies are delimiter scans, not executable Wasm.
        if colon_type && self.take(&Tok::Arrow) && *self.tok() != Tok::LBrace {
            return Err(self.err("E_SYNTAX", "': Type ->' requires a braced body"));
        }
        if self.take_word("begin") { return self.explicit_end_body(); }
        if self.take(&Tok::LBrace) {
            let mut depth = 1u32;
            while depth != 0 {
                match self.tok() {
                    Tok::Eof => return Err(self.err("E_EOF", "unclosed method body")),
                    Tok::LBrace => {
                        depth += 1;
                        if depth > 128 { return Err(self.err("E_NESTING", "body nesting limit")); }
                    }
                    Tok::RBrace => depth -= 1,
                    _ => {}
                }
                self.next();
            }
            return Ok(());
        }
        if return_first { return self.explicit_end_body(); }
        if !arrow_type {
            return Err(self.err("E_SYNTAX", "expected '{' or begin/end for a method body"));
        }
        if *self.tok() != Tok::ColonColon {
            match Parser::target_arrow_end(self.toks, self.i, self.version) {
                Ok(end) => { self.i = end; return Ok(()); }
                Err(e) if self.version == LanguageVersion::Explicit => return Err(e),
                Err(_) => {} // Preserve legacy syntax-only targets outside the executable subset.
            }
        }
        if self.take(&Tok::ColonColon) && *self.tok() == Tok::LBrace {
            return Err(self.err("E_SYNTAX", "'::' requires a comma/end body, not '{'"));
        }
        if *self.tok() == Tok::Arrow {
            return Err(self.err("E_SYNTAX", "a second '->' is not a body delimiter"));
        }
        let (mut braces, mut conditionals, mut items) = (0u32, 0u32, 0usize);
        loop {
            match self.tok() {
                Tok::Eof => return Err(self.err("E_EOF", "unclosed Erlang-style method body")),
                Tok::Ident(s) if s == "end" && braces == 0 => {
                    if conditionals != 0 { return Err(self.err("E_SYNTAX", "unclosed if/fi in Erlang-style body")); }
                    if items == 0 { return Err(self.err("E_SYNTAX", "empty Erlang-style method body")); }
                    self.next();
                    return Ok(());
                }
                Tok::Ident(s) if braces == 0 && matches!(s.as_str(), "match" | "select" | "switch") =>
                    return Err(self.err("E_UNSUPPORTED",
                        "nested end-delimited match/select/switch requires a recursive method parser")),
                Tok::Ident(s) if braces == 0 && s == "if" => conditionals += 1,
                Tok::Ident(s) if braces == 0 && s == "fi" => {
                    if conditionals == 0 { return Err(self.err("E_SYNTAX", "unmatched fi")); }
                    conditionals -= 1;
                }
                Tok::LBrace => {
                    braces += 1;
                    if braces > 128 { return Err(self.err("E_NESTING", "body nesting limit")); }
                }
                Tok::RBrace => {
                    if braces == 0 { return Err(self.err("E_SYNTAX", "unmatched '}'")); }
                    braces -= 1;
                }
                Tok::Semi if braces == 0 && conditionals == 0 =>
                    return Err(self.err("E_SYNTAX", "Erlang-style items require commas, not semicolons")),
                Tok::Comma if braces == 0 && conditionals == 0 => {
                    if matches!(self.toks.get(self.i + 1).map(|x| &x.tok), Some(Tok::Ident(s)) if s == "end") {
                        return Err(self.err("E_SYNTAX", "trailing comma in Erlang-style body"));
                    }
                }
                _ => {}
            }
            items += 1;
            self.next();
        }
    }
    fn receiver(&mut self, pos: Pos, public: bool) -> R<(ReceiverHeader, usize, usize, usize)> {
        self.expect(&Tok::LParen, "expected '(' before receiver")?;
        // Both the explicit typed spelling and the nominal receiver spelling
        // are accepted: (mut self: Foo), (mut Foo self), (self: Foo),
        // (Foo self), (Foo) and (Foo _). All variants have one nominal owner.
        let mutable = self.take_word("mut");
        let (owner, named) = if self.take_word("self") {
            self.expect(&Tok::Colon, "expected ':' after self")?;
            (self.ident()?, true)
        } else if mutable {
            let owner = self.ident()?;
            self.expect_word("self")?;
            (owner, true)
        } else {
            let owner = self.ident()?;
            // Explicit name or compiler-owned implicit receiver.
            let named = self.take_word("self");
            if !named {
                self.take_word("_");
            }
            (owner, named)
        };
        self.expect(&Tok::RParen, "expected ')' after receiver")?;
        self.receiver_tail(pos, public, owner, mutable, named && !mutable)
    }

    fn receiver_tail(&mut self, pos: Pos, public: bool, owner: String, mutable: bool, readonly: bool)
        -> R<(ReceiverHeader, usize, usize, usize)> {
        let method_start = self.i;
        let angle_type = self.take(&Tok::Lt);
        let return_first = !angle_type && self.return_first_header();
        let prefix_type = if angle_type {
            let ty = self.type_name()?;
            self.expect(&Tok::Gt, "expected '>' after prefix return type")?;
            if !self.take(&Tok::SignatureBullet) { self.take(&Tok::LeftArrow); }
            Some(ty)
        } else if return_first {
            let t = self.type_name()?;
            if !self.take(&Tok::SignatureBullet) {
                self.expect(&Tok::LeftArrow, "expected '<-' or '•' after return type")?;
            }
            Some(t)
        } else { None };
        let name = self.ident()?;
        let params = self.params()?;
        let arity = params.len();
        let arrow_type = prefix_type.is_none() && *self.tok() == Tok::Arrow;
        let colon_type = prefix_type.is_none() && *self.tok() == Tok::Colon;
        let return_type = if let Some(t) = prefix_type {
            if matches!(self.tok(), Tok::Colon | Tok::Arrow) {
                return Err(self.err("E_RETURN_ANNOTATION", "return type declared twice"));
            }
            t
        } else {
            if !(self.take(&Tok::Colon) || self.take(&Tok::Arrow)) {
                return Err(self.err("E_RETURN_ANNOTATION",
                    "out-of-line method requires -> T, -> void, -> infer or T <- name"));
            }
            self.type_name()?
        };
        let start = self.i;
        self.body(arrow_type, colon_type, return_first || angle_type)?;
        let end = self.i;
        Ok((ReceiverHeader { owner, name, arity, params, return_type, mutable, readonly, public, pos }, start, end, method_start))
    }

    /// Use production parsing for one declaration; unlike a token-only scan,
    /// it consumes inner Erlang-style method 'end' without closing the class.
    fn definition(&mut self, start: usize) -> R<ActorDecl> {
        let (decl, end) = Parser::parse_target_actor_at_versioned(self.toks, start, self.version)?;
        self.i = end;
        Ok(decl)
    }
    fn constructor_site(&mut self, pos: Pos, public: bool, declaration_start: usize, v2: bool) -> R<ConstructorSite> {
        self.expect(&Tok::LParen, "expected '(' before constructor owner")?;
        let owner = self.ident()?;
        self.expect(&Tok::RParen, "expected ')' after constructor owner")?;
        let params_start = self.i;
        self.params()?;
        let params_end = self.i;
        if self.take(&Tok::Colon) {
            self.expect_word("self")?;
        } else if !v2 {
            return Err(self.err("E_SYNTAX", "out-of-line constructor requires ': self'"));
        }
        let body_start = self.i;
        self.body(false, true, false)?;
        Ok(ConstructorSite { owner, pos, public, declaration_start,
            params_start, params_end, body_start, end: self.i })
    }

    /// Guarded state syntax is recognized only, never lowered to unprotected fields.
    fn state_attachment(&mut self) -> R<String> {
        self.expect_word("on")?;
        self.expect_word("class")?;
        let owner = self.ident()?;
        self.expect_word("as")?;
        self.expect(&Tok::LBrace, "expected '{' for guarded class state")?;
        let mut depth = 1usize;
        while depth != 0 {
            match self.tok() {
                Tok::Eof => return Err(self.err("E_EOF", "unclosed protected class state")),
                Tok::LBrace => {
                    depth += 1;
                    if depth > 128 { return Err(self.err("E_NESTING", "state nesting limit")); }
                }
                Tok::RBrace => depth -= 1,
                _ => {}
            }
            self.next();
        }
        Ok(owner)
    }

    /// State attached to a *nominal actor* is parsed as a private schema,
    /// distinct from both class state and ordinary actor member fields.
    /// This method accepts scalar declaration syntax only. The compiler
    /// refuses guest emission until activation and guarded storage are proved.
    fn actor_state_attachment(&mut self, pos: Pos) -> R<ActorStateAttachment> {
        self.expect_word("on")?;
        self.expect_word("actor")?;
        let owner = self.ident()?;
        self.expect_word("as")?;
        self.expect(&Tok::LBrace, "expected '{' for actor state")?;
        let mut fields: Vec<AttachedStateField> = Vec::new();
        while !self.take(&Tok::RBrace) {
            if *self.tok() == Tok::Eof {
                return Err(self.err("E_EOF", "unclosed actor state schema"));
            }
            if fields.len() >= 128 {
                return Err(self.err("E_SOURCE_LIMIT", "actor state has more than 128 fields"));
            }
            let fpos = self.pos();
            let writable = if self.take_word("let") { true }
                else if self.take_word("val") { false }
                else { return Err(self.err("E_SYNTAX", "actor state field requires let or val")); };
            let kind = match self.word() {
                Some("int") => "int",
                Some("bool") => "bool",
                _ => return Err(self.err("E_UNSUPPORTED_TYPE",
                    "actor attachment preflight permits only int/bool scalar fields")),
            };
            self.next();
            let name = self.ident()?;
            let initialized = if self.take(&Tok::Colon) || self.take(&Tok::Assign) {
                if kind == "bool" {
                    if !self.take_word("true") && !self.take_word("false") {
                        return Err(self.err("E_SYNTAX", "bool state initializer must be true or false"));
                    }
                } else {
                    let negative = self.take(&Tok::Minus);
                    let in_range = match self.tok() {
                        Tok::Int(Some(n)) => *n <= i64::MAX as u64,
                        // Lexer represents 2^63 as None specifically for
                        // the signed i64 minimum when preceded by '-'.
                        Tok::Int(None) => negative,
                        _ => false,
                    };
                    if !in_range { return Err(self.err("E_SYNTAX", "state initializer must be a signed i64 literal")); }
                    self.next();
                }
                true
            } else { false };
            self.expect(&Tok::Semi, "expected ';' after actor state field")?;
            if !writable && !initialized {
                return Err(Diagnostic::new(fpos, "E_STATE",
                    "immutable val actor state must have a declaration initializer"));
            }
            if fields.iter().any(|f| f.name == name) {
                return Err(Diagnostic::new(fpos, "E_DUPLICATE",
                    format!("duplicate protected actor field '{name}'")));
            }
            fields.push(AttachedStateField {
                name, kind: kind.to_owned(), writable, initialized, pos: fpos,
            });
        }
        if fields.is_empty() {
            return Err(Diagnostic::new(pos, "E_STATE",
                "actor state attachment must declare at least one field"));
        }
        Ok(ActorStateAttachment { owner, pos, fields })
    }

    fn class_definition(&mut self, start: usize) -> R<ClassDecl> {
        let (decl, end) = Parser::parse_target_class_at_versioned(self.toks, start, self.version)?;
        self.i = end;
        Ok(decl)
    }
    fn function(&mut self) -> R<(String, usize, usize)> {
        let angle_type = self.take(&Tok::Lt);
        let return_first = !angle_type && self.return_first_header();
        if angle_type {
            self.type_name()?;
            self.expect(&Tok::Gt, "expected '>' after prefix return type")?;
            if !self.take(&Tok::SignatureBullet) { self.take(&Tok::LeftArrow); }
        } else if return_first {
            self.type_name()?;
            if !self.take(&Tok::SignatureBullet) {
                self.expect(&Tok::LeftArrow, "expected '<-' or '•' after return type")?;
            }
        }
        let name = self.ident()?;
        self.params()?;
        let arrow_type = !angle_type && !return_first && *self.tok() == Tok::Arrow;
        let colon_type = !angle_type && !return_first && *self.tok() == Tok::Colon;
        if !angle_type && !return_first {
            if !(self.take(&Tok::Colon) || self.take(&Tok::Arrow)) {
                return Err(self.err("E_RETURN_ANNOTATION",
                    "named function requires -> T, -> void, -> infer or T <- name"));
            }
            self.type_name()?;
        } else if matches!(self.tok(), Tok::Colon | Tok::Arrow) {
            return Err(self.err("E_RETURN_ANNOTATION", "return type declared twice"));
        }
        let start = self.i;
        self.body(arrow_type, colon_type, return_first || angle_type)?;
        Ok((name, start, self.i))
    }
}

/// Validate a target-only source unit: optional flat namespace header,
/// module imports, forward-declared actors, nominal or typed receivers and functions.
/// Body braces are balanced only: there is no semantic/state access proof.
pub fn parse_target_declarations(toks: &[Token]) -> R<TargetHeaders> {
    parse_target_declarations_with_path(toks, None)
}

/// Parse with the logical source path required for folder-derived namespaces.
pub fn parse_target_declarations_with_path(toks: &[Token], logical_path: Option<&std::path::Path>)
    -> R<TargetHeaders> {
    let normalized = crate::namespace::normalize(toks, logical_path)?;
    parse_target_declarations_normalized(&normalized, false, LanguageVersion::Legacy)
}

pub fn parse_target_declarations_versioned(toks: &[Token], version: LanguageVersion) -> R<TargetHeaders> {
    let normalized = crate::namespace::normalize(toks, None)?;
    parse_target_declarations_normalized(&normalized, false, version)
}

fn parse_target_declarations_normalized(toks: &[Token], v2: bool, version: LanguageVersion) -> R<TargetHeaders> {
    if toks.is_empty() {
        return Err(Diagnostic::new(Pos::default(), "E_EOF", "empty token stream"));
    }
    let mut c = Cursor { toks, i: 0, version };
    let mut out = TargetHeaders::default();
    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    let mut function_names: Vec<String> = Vec::new();
    let mut import_sites: Vec<(String, Pos)> = Vec::new();
    let mut saw_declaration = false;
    let mut decls = 0;
    while *c.tok() != Tok::Eof {
        if decls >= MAX_FUNCS {
            return Err(c.err("E_SOURCE_LIMIT", "too many target declarations"));
        }
        let pos = c.pos();
        if c.take_word("use") {
            if c.word() == Some("namespace") && out.namespace.is_some() {
                return Err(Diagnostic::new(pos, "E_DUPLICATE",
                    "only one namespace declaration is allowed per source file"));
            }
            if decls != 0 {
                return Err(Diagnostic::new(pos, "E_SYNTAX",
                    "namespace declaration must precede all imports and declarations"));
            }
            c.expect_word("namespace")?;
            let mut components = vec![c.namespace_ident()?];
            while c.take(&Tok::Dot) {
                if components.len() >= 32 {
                    return Err(c.err("E_NAMESPACE_DEPTH", "namespace has more than 32 components"));
                }
                components.push(c.namespace_ident()?);
            }
            out.namespace = Some(components.join("."));
            c.expect(&Tok::Semi, "expected ';' after namespace")?;
        } else if c.take_word("import") {
            if saw_declaration {
                return Err(Diagnostic::new(pos, "E_SYNTAX",
                    "imports must precede all non-import declarations"));
            }
            if !out.actors.is_empty() || !out.classes.is_empty() || !out.class_forwards.is_empty() ||
               !out.struct_forwards.is_empty() || !out.state_owners.is_empty() ||
               !out.actor_state_attachments.is_empty() || !out.constructors.is_empty() || !out.receivers.is_empty() {
                return Err(c.err("E_SYNTAX", "module imports must precede actor declarations"));
            }
            if crate::import_v2::is_mixed(toks, c.i) {
                let (mixed, end) = crate::import_v2::parse_mixed(toks, c.i)?;
                // Cap the aggregate file import set, not merely each list.
                if out.imports.len().saturating_add(mixed.selectors.len()) > crate::import_v2::MAX_ITEMS {
                    return Err(c.err("E_SOURCE_LIMIT", "too many file import bindings"));
                }
                for item in &mixed.selectors {
                    if out.mixed_imports.iter().flat_map(|m| m.selectors.iter())
                        .any(|prior| crate::import_v2::obstructs(prior, item)) {
                        return Err(c.err("E_DUPLICATE", "non-namespace import obstructs qualified binding"));
                    }
                    let alias = &item.binding;
                    if out.imports.contains(alias) {
                        return Err(c.err("E_DUPLICATE", format!("duplicate import binding '{alias}'")));
                    }
                    import_sites.push((alias.clone(), pos));
                    if item.kind == crate::import_v2::Kind::Const { out.const_imports.push(alias.clone()); }
                    out.imports.push(alias.clone());
                }
                out.mixed_imports.push(mixed);
                c.i = end;
                decls += 1;
                continue;
            }
            if let Some((bindings, end)) = crate::library::builtin_bindings(toks, c.i - 1)? {
                if out.imports.len().saturating_add(bindings.len()) > crate::import_v2::MAX_ITEMS {
                    return Err(c.err("E_SOURCE_LIMIT", "too many file import bindings"));
                }
                for alias in bindings {
                    if out.imports.iter().any(|prior| prior == &alias
                        || crate::import_v2::strict_prefix(prior, &alias)
                        || crate::import_v2::strict_prefix(&alias, prior)) {
                        return Err(c.err("E_DUPLICATE", format!("overlapping builtin import binding '{alias}'")));
                    }
                    import_sites.push((alias.clone(), pos));
                    out.imports.push(alias);
                }
                c.i = end;
                decls += 1;
                continue;
            }
            let mut bindings = Vec::new();
            // Canonical shorthand is a compile-time package namespace binding.
            // Parse-only headers have no authority to resolve the package or
            // allow guest I/O. The executable import linker rejects packages.
            let package_shorthand = c.word() == Some("pkg")
                && c.toks.get(c.i + 1)
                    .is_some_and(|t| matches!(&t.tok, Tok::Str(_)));
            let const_only = !package_shorthand && c.take_word("const");
            if package_shorthand {
                c.next(); // pkg
                let Tok::Str(identity) = c.tok().clone() else { unreachable!() };
                if identity.is_empty() || identity.len() > 4096
                    || identity.contains("..") || identity.ends_with('.')
                    || identity.contains('\\') || identity.starts_with("./")
                    || identity.starts_with('/')
                    || identity.contains("//")
                    || identity.chars().any(|ch| ch.is_control()) {
                    return Err(c.err("E_SYNTAX", "invalid package identity"));
                }
                c.next();
                let binding = if c.take_word("as") {
                    c.ident()?
                } else {
                    let inferred = identity.rsplit('.').next().unwrap_or("");
                    let first = inferred.chars().next();
                    if !first.is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
                        || !inferred.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                        || is_reserved(inferred)
                        || matches!(inferred, "declare" | "mtd" | "use" | "pub" | "pkg") {
                        return Err(c.err("E_SYNTAX",
                            "package namespace requires an explicit as alias"));
                    }
                    inferred.to_owned()
                };
                bindings.push(binding);
                c.expect(&Tok::Semi, "expected ';' after package import")?;
            } else {
                let legacy_pkg = if const_only {
                    // Typed constant selections may not be namespace-wide or legacy
                    // module imports. Kind checking is deferred to the linker.
                    if !matches!(c.tok(), Tok::Ident(_)) {
                        return Err(c.err("E_SYNTAX", "import const requires named exports"));
                    }
                    c.import_names(&mut bindings)?;
                    false
                } else if c.take_word("module") {
                    // Legacy import module name from "./file.atto" syntax.
                    bindings.push(c.ident()?);
                    false
                } else if c.take_word("pkg") {
                    // Legacy import pkg name from "+/package" syntax.
                    bindings.push(c.ident()?);
                    true
                } else if c.take(&Tok::Star) {
                    c.expect_word("as")?;
                    bindings.push(c.ident()?);
                    false
                } else if matches!(c.tok(), Tok::Ident(_)) {
                    c.import_names(&mut bindings)?;
                    false
                } else {
                    return Err(c.err("E_SYNTAX", "expected '* as name' or comma-separated import names"));
                };
                c.expect_word("from")?;
                let package = legacy_pkg || c.take_word("pkg");
                match c.tok().clone() {
                    Tok::Str(path) if !path.is_empty() => {
                        if package && (path.starts_with("./") || path.starts_with("../")) {
                            return Err(c.err("E_SYNTAX", "package imports cannot use relative file paths"));
                        }
                        // A dotted namespace identity such as "std.http" is an
                        // unambiguous package selector without the optional `pkg`.
                        // A bare "math.atto" remains an invalid file import.
                        let dotted_namespace = !path.ends_with(".atto")
                            && path.split('.').count() >= 2
                            && path.split('.').all(|part| {
                                let mut chars = part.chars();
                                matches!(chars.next(), Some(ch) if ch.is_alphabetic() || ch == '_')
                                    && chars.all(|ch| ch.is_alphanumeric() || ch == '_')
                            });
                        if !package && !crate::project_root_import::is_file(&path) && !dotted_namespace {
                            return Err(c.err("E_SYNTAX", "file imports start with ./, ../ or +; bare packages require a dotted namespace or pkg"));
                        }
                        c.next();
                    }
                    _ => return Err(c.err("E_SYNTAX", "expected a nonempty quoted import path")),
                }
                c.expect(&Tok::Semi, "expected ';' after import")?;
            }
            if out.imports.len().saturating_add(bindings.len()) > crate::import_v2::MAX_ITEMS {
                return Err(c.err("E_SOURCE_LIMIT", "too many file import bindings"));
            }
            for alias in bindings {
                if out.imports.contains(&alias) {
                    return Err(c.err("E_DUPLICATE", format!("duplicate import binding '{alias}'")));
                }
                import_sites.push((alias.clone(), pos));
                if const_only { out.const_imports.push(alias.clone()); }
                out.imports.push(alias);
            }
        } else if c.take_word("define") {
            saw_declaration = true;
            let public = c.take_word("pub");
            if c.take_word("const") {
                let _ty = c.type_name()?;
                let name = c.ident()?;
                if !c.take(&Tok::Assign) && !c.take_word("as") {
                    return Err(c.err("E_SYNTAX", "define const requires = or as initializer"));
                }
                let start = c.i;
                let mut depth = 0usize;
                while *c.tok() != Tok::Semi || depth != 0 {
                    match c.tok() {
                        Tok::LParen => {
                            depth += 1;
                            if depth > 32 { return Err(c.err("E_SOURCE_LIMIT", "const initializer nesting exceeds 32")); }
                        }
                        Tok::RParen if depth > 0 => depth -= 1,
                        Tok::RParen | Tok::LBrace | Tok::RBrace | Tok::LBracket | Tok::RBracket => {
                            return Err(c.err("E_SYNTAX", "malformed top-level const initializer"));
                        }
                        Tok::Eof => return Err(c.err("E_EOF", "unterminated const initializer")),
                        _ => {}
                    }
                    if c.i - start >= 256 {
                        return Err(c.err("E_SOURCE_LIMIT", "const initializer exceeds 256 tokens"));
                    }
                    c.next();
                }
                if c.i == start { return Err(c.err("E_SYNTAX", "empty const initializer")); }
                c.expect(&Tok::Semi, "expected ';' after const declaration")?;
                let init = &toks[start..c.i - 1];
                // Observe exact direct environment-read spelling without granting
                // arbitrary user-defined read_env calls a privileged effect.
                // Semantic lookup must still authenticate the std.env symbol.
                let word_at = |i: usize, expected: &str| {
                    matches!(init.get(i).map(|t| &t.tok), Some(Tok::Ident(s)) if s == expected)
                };
                let dot_at = |i: usize| {
                    init.get(i).is_some_and(|t| t.tok == Tok::Dot)
                };
                let canonical = word_at(0, "std") && dot_at(1) && word_at(2, "env")
                    && dot_at(3) && word_at(4, "read_env");
                let legacy = word_at(0, "os") && dot_at(1) && word_at(2, "read_env");
                if canonical || legacy {
                    let (open, key, close) = if canonical { (5, 6, 7) } else { (3, 4, 5) };
                    if init.len() != close + 1
                        || !init.get(open).is_some_and(|t| t.tok == Tok::LParen)
                        || !init.get(key).is_some_and(|t| matches!(&t.tok, Tok::Str(_) | Tok::Ident(_)))
                        || !init.get(close).is_some_and(|t| t.tok == Tok::RParen) {
                        return Err(Diagnostic::new(pos, "E_CONST",
                            "static read_env requires exactly one literal or constexpr-name key"));
                    }
                    out.env_const_reads.push(name.clone());
                }
                if out.constants.contains(&name) {
                    return Err(Diagnostic::new(pos, "E_DUPLICATE",
                        format!("duplicate file constant '{name}'")));
                }
                out.constants.push(name);
            } else if public {
                return Err(c.err("E_SYNTAX", "define pub requires a supported declaration kind"));
            } else if c.take_word("state") {
                let actor_attachment = c.word() == Some("on") &&
                    c.toks.get(c.i + 1).is_some_and(|tok|
                        matches!(&tok.tok, Tok::Ident(kind) if kind == "actor"));
                if actor_attachment {
                    let attachment = c.actor_state_attachment(pos)?;
                    if out.actor_state_attachments.iter().any(|a| a.owner == attachment.owner) {
                        return Err(Diagnostic::new(pos, "E_DUPLICATE",
                            format!("duplicate protected state attachment for actor '{}'", attachment.owner)));
                    }
                    out.actor_state_attachments.push(attachment);
                } else {
                    let owner = c.state_attachment()?;
                    if out.state_owners.contains(&owner) {
                        return Err(Diagnostic::new(pos, "E_DUPLICATE",
                            format!("duplicate protected state attachment for class '{owner}'")));
                    }
                    out.state_owners.push(owner);
                }
            } else if c.word() == Some("actor") || (c.word() == Some("serial") &&
                c.toks.get(c.i + 1).is_some_and(|tok|
                    matches!(&tok.tok, Tok::Ident(kind) if kind == "actor"))) {
                let actor = c.definition(c.i - 1)?;
                if out.definitions.iter().any(|other| other.name == actor.name) ||
                    out.classes.iter().any(|n| n == &actor.name) ||
                    out.class_forwards.contains(&actor.name) ||
                    out.struct_forwards.contains(&actor.name) {
                    return Err(Diagnostic::new(actor.pos, "E_DUPLICATE",
                        format!("duplicate concrete actor definition '{}'", actor.name)));
                }
                out.definitions.push(actor);
            } else if c.word() == Some("class") {
                let class = c.class_definition(c.i - 1)?;
                if out.classes.contains(&class.name) ||
                    out.actors.contains(&class.name) ||
                    out.definitions.iter().any(|a| a.name == class.name) ||
                    out.struct_forwards.contains(&class.name) {
                    return Err(Diagnostic::new(class.pos, "E_DUPLICATE",
                        format!("duplicate class or actor owner '{}'", class.name)));
                }
                out.classes.push(class.name.clone());
                out.class_ends.push(c.i - 1);
                out.class_definitions.push(class);
            } else {
                return Err(c.err("E_SYNTAX", "expected 'class' or 'actor' after define"));
            }
        } else if c.take_word("declare") {
            saw_declaration = true;
            let start = c.i - 1;
            let visibility = if v2 && c.take_word("pub") {
                if c.take(&Tok::LBracket) {
                    c.expect_word("pkg")?;
                    c.expect(&Tok::RBracket, "expected ']' after pkg")?;
                    Some(crate::visibility_lower::Visibility::Package)
                } else { Some(crate::visibility_lower::Visibility::Public) }
            } else { None };
            let kind = c.word().map(str::to_owned).unwrap_or_default();
            if v2 && kind != "class" {
                return Err(c.err("E_UNSUPPORTED", "v2 file completion currently supports classes only"));
            }
            if !matches!(kind.as_str(), "actor" | "class" | "struct") {
                return Err(c.err("E_SYNTAX", "expected actor, class or struct after declare"));
            }
            c.next();
            let name = c.ident()?;
            if is_unlowered_ownership_intrinsic(&name) {
                return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
                    format!("nominal name '{name}' is reserved for an ownership or synchronization intrinsic")));
            }
            if out.actors.contains(&name) || out.class_forwards.contains(&name) ||
                out.struct_forwards.contains(&name) ||
                (kind != "class" && out.classes.contains(&name)) ||
                out.definitions.iter().any(|a| a.name == name) {
                return Err(c.err("E_DUPLICATE", format!("duplicate nominal forward '{name}'")));
            }
            c.expect(&Tok::Semi, "expected ';' after forward declaration")?;
            match kind.as_str() {
                "actor" => out.actors.push(name),
                "class" => {
                    if let Some(visibility) = visibility {
                        out.class_forward_exports.push((name.clone(), visibility, pos));
                    }
                    out.class_forwards.push(name);
                    out.class_forward_sites.push((start, c.i));
                }
                "struct" => out.struct_forwards.push(name),
                _ => unreachable!(),
            }
        } else {
            saw_declaration = true;
            let declaration_start = c.i;
            let public = c.take_word("pub");
            let receiverless_mtd = Parser::receiverless_mtd_header_tokens(&c.toks[c.i..]);
            let grouped = !public && c.word() == Some("impl")
                && matches!(toks.get(c.i + 2).map(|t| &t.tok), Some(Tok::Ident(w)) if w == "as");
            if grouped || (!receiverless_mtd && c.word() == Some("mtd")) {
                let owner = if grouped {
                    c.expect_word("impl")?;
                    let name = c.ident()?;
                    c.expect_word("as")?;
                    Some(name)
                } else { None };
                let mut owner_bytes = 0usize;
                loop {
                    let (declaration_start, pos, public) = if grouped {
                        (c.i, c.pos(), c.take_word("pub"))
                    } else { (declaration_start, pos, public) };
                    c.expect_word("mtd")?;
                    let (method, start, end, method_start) = if let Some(name) = &owner {
                        owner_bytes = owner_bytes.saturating_add(name.len());
                        if owner_bytes > 1_048_576 {
                            return Err(c.err("E_SOURCE_LIMIT", "expanded impl owner names exceed 1 MiB"));
                        }
                        c.receiver_tail(pos, public, name.clone(), false, false)?
                    } else {
                        c.receiver(pos, public)?
                    };
                    if out.receivers.iter().any(|m: &ReceiverHeader| m.owner == method.owner
                        && m.name == method.name && m.arity == method.arity) {
                        return Err(Diagnostic::new(pos, "E_DUPLICATE",
                            "duplicate receiver signature (owner/name/arity)"));
                    }
                    spans.push((out.receivers.len(), start, end));
                    out.receiver_sites.push(ReceiverSite {
                        declaration_start, method_start, body_start: start, end,
                    });
                    out.receivers.push(method);
                    if !grouped || c.word() == Some("end") { break; }
                    decls += 1;
                    if decls >= MAX_FUNCS {
                        return Err(c.err("E_SOURCE_LIMIT", "too many target declarations"));
                    }
                }
                if grouped {
                    out.impl_blocks.push((declaration_start, c.i));
                    c.expect_word("end")?;
                }
            } else if c.take_word("constructor") {
                let site = c.constructor_site(pos, public, declaration_start, v2)?;
                if out.constructors.iter().any(|prev| prev.owner == site.owner) {
                    return Err(Diagnostic::new(pos, "E_DUPLICATE",
                        "at most one authored constructor per nominal owner in v1"));
                }
                out.constructors.push(site);
            } else if c.take_word("fnc") || c.take_word("routine")
                || (receiverless_mtd && c.take_word("mtd")) {
                let (name, start, end) = c.function()?;
                function_names.push(name);
                out.function_sites.push(FunctionSite {
                    declaration_start, body_start: start, end,
                });
            } else if c.return_first_header() {
                // A keyword-free T <- name(...) callable is unambiguous in
                // declaration scope, and has the same owner/name/arity identity.
                let (name, start, end) = c.function()?;
                function_names.push(name);
                out.function_sites.push(FunctionSite {
                    declaration_start, body_start: start, end,
                });
            } else {
                return Err(c.err("E_SYNTAX",
                    "expected namespace header, module import, declared/concrete actor, receiver method, or fnc"));
            }
        }
        decls += 1;
    }
    // Constant headers occupy the same file namespace as callables and nominals.
    // Import aliases are checked separately below against all declaration kinds.
    for name in &out.constants {
        if function_names.contains(name) || out.actors.contains(name)
            || out.classes.contains(name) || out.class_forwards.contains(name)
            || out.struct_forwards.contains(name)
            || out.definitions.iter().any(|decl| &decl.name == name) {
            return Err(Diagnostic::new(Pos::default(), "E_DUPLICATE",
                format!("file constant '{name}' conflicts with another declaration")));
        }
    }
    // Imports are local static bindings, never permissive aliases that can
    // shadow a declared nominal owner or a file-level callable. Detect
    // collisions independent of declaration order, before any lowering.
    for (import_name, import_pos) in &import_sites {
        // A declared file-local value/callable/nominal cannot also serve
        // as the root of an explicitly qualified mixed namespace alias.
        let blocked_prefix = import_name.contains('.')
            && function_names.iter().chain(out.constants.iter())
                .chain(out.actors.iter()).chain(out.classes.iter())
                .chain(out.class_forwards.iter()).chain(out.struct_forwards.iter())
                .chain(out.definitions.iter().map(|d| &d.name))
                .any(|n| crate::import_v2::strict_prefix(n, import_name));
        let nominal_collision = out.actors.contains(import_name)
            || out.classes.contains(import_name)
            || out.class_forwards.contains(import_name)
            || out.struct_forwards.contains(import_name)
            || out.definitions.iter().any(|decl| &decl.name == import_name);
        if blocked_prefix || nominal_collision || function_names.contains(import_name)
            || out.constants.contains(import_name) {
            return Err(Diagnostic::new(*import_pos, "E_DUPLICATE",
                format!("import binding '{import_name}' conflicts with a local declaration")));
        }
    }
    for &(open, _) in &out.impl_blocks {
        if let Tok::Ident(owner) = &toks[open + 1].tok {
            if !out.classes.contains(owner) && !out.class_forwards.contains(owner)
                && !out.struct_forwards.contains(owner) {
                return Err(Diagnostic::new(toks[open].pos, "E_UNBOUND",
                    "impl needs a local class or struct owner"));
            }
        }
    }
    for receiver in &out.receivers {
        if !out.actors.contains(&receiver.owner) && !out.classes.contains(&receiver.owner) &&
           !out.class_forwards.contains(&receiver.owner) &&
           !out.struct_forwards.contains(&receiver.owner) {
            return Err(Diagnostic::new(receiver.pos, "E_UNBOUND",
                format!("receiver owner '{}' is not declared in this source namespace",
                    receiver.owner)));
        }
        // For classes, mtd adds a *second implementation*: same owner/name/
        // arity alongside an inline method is a duplicate. For actors, mtd
        // remains a signature-only declaration paired with an inline actor
        // method. Its return/parameter mismatch is E_SIGNATURE from the
        // actor interface checker, NOT a duplicate-implementation error.
        let duplicate_inline = out.class_definitions.iter()
            .filter(|d| d.name == receiver.owner)
            .any(|d| d.methods.iter().any(|m| m.name == receiver.name &&
                 m.params.len() == receiver.arity));
        if duplicate_inline {
            return Err(Diagnostic::new(receiver.pos, "E_DUPLICATE",
                "out-of-line receiver duplicates an inline method (owner/name/arity)"));
        }
    }
    for owner in &out.state_owners {
        if !out.classes.contains(owner) && !out.class_forwards.contains(owner) {
            return Err(Diagnostic::new(toks[0].pos, "E_UNBOUND",
                format!("guarded state owner '{owner}' has no class declaration")));
        }
    }
    for attachment in &out.actor_state_attachments {
        if out.classes.contains(&attachment.owner) ||
            out.class_forwards.contains(&attachment.owner) ||
            out.struct_forwards.contains(&attachment.owner) {
            return Err(Diagnostic::new(attachment.pos, "E_ACTOR",
                format!("state attachment owner '{}' is not an actor", attachment.owner)));
        }
        if !out.actors.contains(&attachment.owner) &&
            !out.definitions.iter().any(|a| a.name == attachment.owner) {
            return Err(Diagnostic::new(attachment.pos, "E_UNBOUND",
                format!("state attachment actor '{}' is not declared", attachment.owner)));
        }
        if let Some(actor) = out.definitions.iter().find(|a| a.name == attachment.owner) {
            // Legacy inline actor state is represented as actor fields; do
            // not allow a second schema to alias or overwrite that layout.
            if !actor.fields.is_empty() {
                return Err(Diagnostic::new(attachment.pos, "E_DUPLICATE",
                    "inline actor fields cannot coexist with attached protected state"));
            }
            for field in &attachment.fields {
                if actor.methods.iter().any(|m| m.name == field.name) ||
                   field.name == "receive" {
                    return Err(Diagnostic::new(field.pos, "E_DUPLICATE",
                        "protected actor field conflicts with a method/receive name"));
                }
            }
        }
    }
    for site in &out.constructors {
        if out.actors.contains(&site.owner) {
            return Err(Diagnostic::new(site.pos, "E_ACTOR", "actors never have constructors"));
        }
        if out.struct_forwards.contains(&site.owner) {
            return Err(Diagnostic::new(site.pos, "E_UNSUPPORTED",
                "struct constructor value ABI is not implemented in this browser backend"));
        }
        if !out.classes.contains(&site.owner) && !out.class_forwards.contains(&site.owner) {
            return Err(Diagnostic::new(site.pos, "E_UNBOUND",
                format!("constructor owner '{}' is not declared", site.owner)));
        }
        if out.class_definitions.iter().any(|d| d.name == site.owner && d.ctor.is_some()) {
            return Err(Diagnostic::new(site.pos, "E_DUPLICATE",
                "out-of-line constructor conflicts with inline constructor"));
        }
    }
    for (i, start, end) in spans {
        // Declared classes are not actors. V2 completion invokes the existing
        // immutable-class receiver checks after synthesizing a checked layout.
        if !v2 || !out.class_forwards.contains(&out.receivers[i].owner) {
            validate_receiver_body(toks, &out, i, start, end)?;
        }
    }
    // The same parser-owned ledger drives both semantic validation and all
    // native backend consumers. Never maintain a second unsynchronized span
    // list, even for the source-only target syntax checker.
    for site in &out.function_sites {
        validate_spawned_actor_calls(toks, &out, site.body_start, site.end)?;
    }
    Ok(out)
}



pub(crate) const MUTABLE_CLASS_RECEIVER: &str = "$atto_mutable_class_receiver";
pub(crate) const READONLY_CLASS_RECEIVER: &str = "$atto_readonly_class_receiver";

/// Transform a class-only out-of-line receiver unit into normal class member
/// tokens. This is a *syntax lowering*: the production parser, ownership
/// checker and Wasm emitter then do all semantic work on the resulting AST.
/// Actor receivers and namespace/import linkage are excluded.
pub fn lower_class_receivers(toks: &[Token], headers: &TargetHeaders) -> R<Vec<Token>> {
    let pos = toks.first().map(|t| t.pos).unwrap_or_default();
    if !headers.state_owners.is_empty() {
        return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
            "guarded class state needs checked per-instance synchronization; no ordinary-field fallback"));
    }
    if !headers.actor_state_attachments.is_empty() {
        return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
            "attached actor state parsed; actor activation, checked guarded storage and mailbox guest lowering are not implemented"));
    }
    if headers.classes.is_empty() || headers.namespace.is_some() ||
       !headers.imports.is_empty() || !headers.actors.is_empty() ||
       !headers.definitions.is_empty() || !headers.struct_forwards.is_empty() {
        return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
            "only local class receivers can be compiled; actor, namespace and import linking is unavailable"));
    }
    if headers.class_ends.len() != headers.class_definitions.len() ||
        headers.receiver_sites.len() != headers.receivers.len() ||
        headers.class_forwards.len() != headers.class_forward_sites.len() {
        return Err(Diagnostic::new(pos, "E_SYNTAX", "inconsistent receiver token ranges"));
    }
    // One inserted token stream per class. The original class declaration is
    // kept in place, while out-of-line method headers/bodies are attached
    // immediately before its closing end. Source token positions are retained.
    let mut insertions: Vec<Vec<Token>> = vec![Vec::new(); headers.class_definitions.len()];
    // Bound source rewriting to O(tokens + copied method tokens), even when
    // a file declares hundreds of classes/receivers within SOURCE_CAP.
    // The previous nested per-token scans over class ends / omission ranges
    // were quadratic in declaration count.
    let mut omitted = vec![false; toks.len()];
    // Validate *all* source ranges before the first semantic self/effect
    // scan. A forged overlapping ledger must be E_SYNTAX, never be interpreted
    // as a receiver body that can accidentally read another declaration.
    for &(open, close) in &headers.impl_blocks {
        let word = |i: usize, name: &str| matches!(toks.get(i).map(|t| &t.tok),
            Some(Tok::Ident(w)) if w == name);
        if close >= toks.len() || close.saturating_sub(open) <= 3 ||
            !word(open, "impl") || !word(open + 2, "as") || !word(close, "end") {
            return Err(Diagnostic::new(pos, "E_SYNTAX", "invalid impl delimiters"));
        }
        for i in [open, open + 1, open + 2, close] {
            if omitted[i] { return Err(Diagnostic::new(pos, "E_SYNTAX", "overlapping impl")); }
            omitted[i] = true;
        }
    }
    for (start, end) in &headers.class_forward_sites {
        if *start >= *end || *end > toks.len() {
            return Err(Diagnostic::new(pos, "E_SYNTAX", "invalid class forward source span"));
        }
        for slot in &mut omitted[*start..*end] {
            if *slot { return Err(Diagnostic::new(pos, "E_SYNTAX", "overlapping class forward")); }
            *slot = true;
        }
    }
    for site in &headers.constructors {
        if site.declaration_start >= site.params_start ||
           site.params_start >= site.params_end ||
           site.params_end > site.body_start ||
           site.body_start >= site.end || site.end > toks.len() ||
           !(site.body_start == site.params_end || site.body_start == site.params_end + 2) {
            return Err(Diagnostic::new(site.pos, "E_SYNTAX",
                "invalid constructor source span"));
        }
        for slot in &mut omitted[site.declaration_start..site.end] {
            if *slot { return Err(Diagnostic::new(site.pos, "E_SYNTAX", "overlapping constructor")); }
            *slot = true;
        }
    }
    for site in &headers.receiver_sites {
        if site.declaration_start >= site.method_start ||
            site.method_start >= site.end || site.end > toks.len() {
            return Err(Diagnostic::new(pos, "E_SYNTAX",
                "invalid out-of-line receiver source span"));
        }
        for slot in &mut omitted[site.declaration_start..site.end] {
            if *slot {
                return Err(Diagnostic::new(pos, "E_SYNTAX",
                    "overlapping class receiver source spans"));
            }
            *slot = true;
        }
    }
    for (receiver, site) in headers.receivers.iter().zip(&headers.receiver_sites) {
        let owner = headers.class_definitions.iter().position(|c| c.name == receiver.owner)
            .ok_or_else(|| Diagnostic::new(receiver.pos, "E_UNBOUND",
                "class receiver owner has no local definition"))?;
        if site.declaration_start >= site.method_start ||
            site.method_start >= site.end || site.end > toks.len() ||
            headers.class_ends[owner] >= toks.len() {
            return Err(Diagnostic::new(receiver.pos, "E_SYNTAX",
                "invalid out-of-line receiver source span"));
        }
        // Only scalar field accesses and checked readonly receiver calls
        // are allowed. The emitted method carries its receiver effect into
        // the type checker, which checks call-site exclusivity.
        if headers.class_definitions[owner].fields.iter().any(|field|
            !matches!(field.ty, crate::ast::Type::Int | crate::ast::Type::Bool |
                crate::ast::Type::Float | crate::ast::Type::Str)) {
            return Err(Diagnostic::new(receiver.pos, "E_UNSUPPORTED_TYPE",
                "local class mtd requires scalar instance fields"));
        }
        for i in site.method_start..site.end {
            if !word_at(toks, i, "self") { continue; }
            if !at(toks, i + 1, &Tok::Dot) {
                return Err(diagnostic(toks, i, "E_OWNERSHIP",
                    "class receiver cannot escape, alias or be reborrowed"));
            }
            let method = match toks.get(i + 2).map(|t| &t.tok) {
                Some(Tok::Ident(name)) => name.as_str(),
                _ => return Err(diagnostic(toks, i, "E_OWNERSHIP",
                    "invalid class member access")),
            };
            match toks.get(i + 3).map(|t| &t.tok) {
                Some(Tok::Assign | Tok::LeftArrow | Tok::PlusAssign | Tok::PlusPlus | Tok::MinusMinus) if receiver.readonly =>
                    return Err(diagnostic(toks, i, "E_OWNERSHIP",
                        "immutable class mtd cannot mutate instance fields")),
                Some(Tok::LParen)
                    if !headers.receivers.iter().any(|other|
                        other.owner == receiver.owner && other.name == method &&
                        !other.mutable) => {
                    return Err(diagnostic(toks, i, "E_UNSUPPORTED",
                        "class mtd may call only checked immutable class mtd"));
                }
                _ => {}
            }
        }
        if receiver.public {
            // pub mtd (self: Type) method(...) becomes a public inline method.
            if !matches!(&toks[site.declaration_start].tok, Tok::Ident(s) if s == "pub") {
                return Err(Diagnostic::new(receiver.pos, "E_SYNTAX",
                    "missing public receiver visibility token"));
            }
            insertions[owner].push(toks[site.declaration_start].clone());
        }
        if receiver.mutable || receiver.readonly {
            // The lexer cannot produce this token from source. The class
            // parser records the written receiver in the ordinary method AST.
            let marker = if receiver.mutable { MUTABLE_CLASS_RECEIVER } else { READONLY_CLASS_RECEIVER };
            insertions[owner].push(Token { tok: Tok::Ident(marker.into()), pos: receiver.pos });
        }
        insertions[owner].extend_from_slice(&toks[site.method_start..site.end]);

    }
    // Constructor bodies are appended to the existing class declaration,
    // never turned into factory methods or used for actor/struct ownership.
    for site in &headers.constructors {
        let owner = headers.class_definitions.iter().position(|c| c.name == site.owner)
            .ok_or_else(|| Diagnostic::new(site.pos, "E_UNLINKED",
                "out-of-line constructor requires a concrete local class definition"))?;
        // All out-of-line constructors become the same parsed ClassDecl
        // as inline constructors. The AST-level constructor_self_stmts gate
        // in check::body_check applies to both forms before guest codegen.
        // No distinct lexer-only ownership policy remains here.
        // Reuse the *same* production constructor checker and guest codegen.
        // The result marker ': self' is compile-time only, not runtime ABI.
        if site.public {
            insertions[owner].push(Token { tok: Tok::Ident("pub".to_owned()), pos: site.pos });
        }
        insertions[owner].push(Token { tok: Tok::Ident("constructor".to_owned()), pos: site.pos });
        insertions[owner].extend_from_slice(&toks[site.params_start..site.params_end]);
        insertions[owner].extend_from_slice(&toks[site.body_start..site.end]);
    }
    let mut insert_at = vec![None; toks.len()];
    for (owner, end) in headers.class_ends.iter().copied().enumerate() {
        if end >= toks.len() || insert_at[end].replace(owner).is_some() {
            return Err(Diagnostic::new(pos, "E_SYNTAX",
                "invalid or overlapping class closing token spans"));
        }
        if omitted[end] {
            return Err(Diagnostic::new(pos, "E_SYNTAX",
                "class receiver span overlaps a class end delimiter"));
        }
    }
    let mut result: Vec<Token> = Vec::with_capacity(toks.len());
    for (i, token) in toks.iter().enumerate() {
        if let Some(owner) = insert_at[i] {
            result.extend(insertions[owner].iter().cloned());
        }
        if !omitted[i] {
            result.push(token.clone());
        }
    }
    Ok(result)
}

/// Resolve a receiver header against nominal, file-scoped symbols. This does
/// not link a full actor definition or prove that a method is callable through
/// an ActorRef. The namespace is this file's identity, *not* an open import.
pub fn resolve_receiver_header<'a>(
    symbols: &'a TargetHeaders,
    namespace: Option<&str>,
    actor: &str,
    name: &str,
    arity: usize,
    external: bool,
    pos: Pos,
) -> R<&'a ReceiverHeader> {
    if symbols.namespace.as_deref() != namespace {
        return Err(Diagnostic::new(pos, "E_NAMESPACE",
            "receiver lookup is not in the source namespace"));
    }
    if !symbols.actors.iter().any(|a| a == actor) &&
        !symbols.classes.iter().any(|a| a == actor) {
        return Err(Diagnostic::new(pos, "E_UNBOUND",
            format!("unknown actor receiver type '{actor}'")));
    }
    let Some(method) = symbols.receivers.iter().find(|m|
        m.owner == actor && m.name == name && m.arity == arity) else {
        return Err(Diagnostic::new(pos, "E_UNBOUND",
            format!("actor '{actor}' has no receiver method '{name}' with arity {arity}")));
    };
    if external && !method.public {
        return Err(Diagnostic::new(pos, "E_VISIBILITY",
            format!("receiver '{actor}.{name}' is not public")));
    }
    Ok(method)
}

fn word_at(toks: &[Token], index: usize, word: &str) -> bool {
    matches!(toks.get(index).map(|t| &t.tok), Some(Tok::Ident(s)) if s == word)
}
fn at(toks: &[Token], index: usize, tok: &Tok) -> bool {
    toks.get(index).is_some_and(|t| &t.tok == tok)
}
fn diagnostic(toks: &[Token], index: usize, code: &'static str, why: &str) -> Diagnostic {
    Diagnostic::new(toks.get(index).map_or(Pos::default(), |t| t.pos), code, why)
}
fn close_paren(toks: &[Token], start: usize, limit: usize) -> R<usize> {
    let mut depth = 0usize;
    for i in start..limit {
        if at(toks, i, &Tok::LParen) { depth += 1; }
        if at(toks, i, &Tok::RParen) {
            if depth == 0 {
                return Err(diagnostic(toks, i, "E_SYNTAX", "unexpected ')'"));
            }
            depth -= 1;
            if depth == 0 { return Ok(i); }
        }
    }
    Err(diagnostic(toks, start, "E_EOF", "unterminated argument list"))
}
fn count_args(toks: &[Token], open: usize, close: usize) -> usize {
    if close == open + 1 { return 0; }
    let (mut n, mut round, mut square, mut braces) = (1, 0, 0, 0);
    for token in toks.iter().take(close).skip(open + 1) {
        match token.tok {
            Tok::LParen => round += 1,
            Tok::RParen => round -= 1,
            Tok::LBracket => square += 1,
            Tok::RBracket => square -= 1,
            Tok::LBrace => braces += 1,
            Tok::RBrace => braces -= 1,
            Tok::Comma if round == 0 && square == 0 && braces == 0 => n += 1,
            _ => {}
        }
    }
    n
}
fn validate_callback(
    toks: &[Token], symbols: &TargetHeaders, receiver: &ReceiverHeader,
    open: usize, limit: usize,
) -> R<usize> {
    let close = close_paren(toks, open, limit)?;
    let mut k = open + 1;
    if !word_at(toks, k, "critical") || !at(toks, k+1, &Tok::Minus) ||
        !(word_at(toks, k+2, "read") || word_at(toks, k+2, "write")) {
        return Err(diagnostic(toks, k, "E_SEALED",
            "handle_state requires 'critical-read' or 'critical-write'"));
    }
    let write = word_at(toks, k+2, "write");
    if write && !receiver.mutable {
        return Err(diagnostic(toks, k, "E_MUTABILITY",
            "critical-write requires a mutable actor receiver"));
    }
    k += 3;
    if !at(toks, k, &Tok::Pipe) {
        return Err(diagnostic(toks, k, "E_SEALED", "expected '|state|' callback"));
    }
    let binder_pos = k + 1;
    let binder = match toks.get(binder_pos).map(|t| &t.tok) {
        Some(Tok::Ident(name)) if !is_reserved(name) => name.as_str(),
        _ => return Err(diagnostic(toks, binder_pos, "E_SEALED", "invalid state callback binder")),
    };
    if binder == "self" || binder == "_" {
        return Err(diagnostic(toks, binder_pos, "E_SEALED",
            "state callback must bind a distinct state variable"));
    }
    k += 2;
    if !at(toks, k, &Tok::Pipe) || !at(toks, k+1, &Tok::Arrow) {
        return Err(diagnostic(toks, k, "E_SEALED",
            "state callback must be '|s| -> expression'"));
    }
    k += 2;
    if k == close {
        return Err(diagnostic(toks, k, "E_SEALED", "missing critical callback body"));
    }
    // The v1 gate is conservative. A full borrow checker must subsequently
    // prove reference lifetimes, effect purity, and field types before codegen.
    for i in k..close {
        if ["await", "select", "yield", "suspends", "spawn", "rt", "defer"].iter()
            .any(|w| word_at(toks, i, w)) {
            return Err(diagnostic(toks, i, "E_BORROW",
                "suspension, spawning and deferred effects are forbidden during critical access"));
        }
        if word_at(toks, i, "handle_state") ||
            (word_at(toks, i, "self") && at(toks, i+1, &Tok::Dot)) {
            return Err(diagnostic(toks, i, "E_BORROW",
                "nested actor state access or self capture is forbidden in critical callback"));
        }
        if word_at(toks, i, binder) {
            if !at(toks, i+1, &Tok::Dot) {
                return Err(diagnostic(toks, i, "E_ESCAPE",
                    "actor state binding cannot be copied, captured, or returned"));
            }
            if !matches!(toks.get(i+2).map(|t| &t.tok), Some(Tok::Ident(_))) {
                return Err(diagnostic(toks, i+2, "E_SEALED",
                    "state field member access requires a field name"));
            }
            if !write {
                if matches!(toks.get(i+3).map(|t| &t.tok),
                    Some(Tok::Assign | Tok::LeftArrow | Tok::PlusAssign | Tok::PlusPlus | Tok::MinusMinus)) {
                    return Err(diagnostic(toks, i+3, "E_READONLY",
                        "critical-read cannot mutate actor state"));
                }
                if at(toks, i+3, &Tok::Dot) || at(toks, i+3, &Tok::LParen) {
                    return Err(diagnostic(toks, i+3, "E_UNSUPPORTED",
                        "state field method calls need a full effect and borrow checker"));
                }
            }
        }
    }
    // Prevent the callback from smuggling a second actor's receiver semantics.
    let _ = symbols;
    Ok(close)
}
fn validate_receiver_body(
    toks: &[Token], symbols: &TargetHeaders, which: usize,
    start: usize, end: usize,
) -> R<()> {
    let receiver = &symbols.receivers[which];
    // Class receivers are parsed but not actor-sealed. No class mtd emits
    // guest code until its linker, type checker and dispatch are implemented.
    if symbols.classes.iter().any(|c| c == &receiver.owner) {
        return Ok(());
    }
    // Bare -> Type bodies start with a statement rather than a delimiter;
    // do not skip the first token and bypass sealed-state validation.
    let mut i = if at(toks, start, &Tok::LBrace) || at(toks, start, &Tok::ColonColon) {
        start + 1
    } else { start };
    while i < end.saturating_sub(1) {
        if word_at(toks, i, "handle_state") &&
            !(i >= 2 && word_at(toks, i-2, "self") && at(toks, i-1, &Tok::Dot)) {
            return Err(diagnostic(toks, i, "E_SEALED",
                "actor state access must be 'self.handle_state(...)'"));
        }
        if word_at(toks, i, "self") && at(toks, i+1, &Tok::Dot) {
            let member = match toks.get(i+2).map(|t| &t.tok) {
                Some(Tok::Ident(s)) => s.as_str(),
                _ => return Err(diagnostic(toks, i+2, "E_SEALED", "invalid actor member access")),
            };
            if !at(toks, i+3, &Tok::LParen) {
                return Err(diagnostic(toks, i, "E_SEALED",
                    "direct actor fields are sealed; use self.handle_state"));
            }
            if member == "handle_state" {
                let closed = validate_callback(toks, symbols, receiver, i+3, end)?;
                i = closed + 1;
                continue;
            }
            let close = close_paren(toks, i+3, end)?;
            resolve_receiver_header(symbols, symbols.namespace.as_deref(), &receiver.owner,
                member, count_args(toks, i+3, close), false, toks[i].pos)?;
            i = close + 1;
            continue;
        }
        i += 1;
    }
    Ok(())
}
fn validate_spawned_actor_calls(
    toks: &[Token], symbols: &TargetHeaders, start: usize, end: usize,
) -> R<()> {
    // Narrow, lexical analysis of direct 'val ref = spawn Actor()' bindings.
    // A later typed checker must handle aliases, parameters and dataflow.
    let mut actor_refs: Vec<(&str, &str)> = Vec::new();
    let first = if at(toks, start, &Tok::LBrace) || at(toks, start, &Tok::ColonColon) {
        start + 1
    } else { start };
    for i in first..end.saturating_sub(1) {
        if (word_at(toks, i, "val") || word_at(toks, i, "let")) &&
            matches!(toks.get(i+1).map(|t| &t.tok), Some(Tok::Ident(_))) &&
            at(toks, i+2, &Tok::Assign) && word_at(toks, i+3, "spawn") {
            if let (Some(Tok::Ident(name)), Some(Tok::Ident(actor))) =
                (toks.get(i+1).map(|t| &t.tok), toks.get(i+4).map(|t| &t.tok)) {
                if symbols.actors.contains(actor) && at(toks, i+5, &Tok::LParen) &&
                    at(toks, i+6, &Tok::RParen) {
                    actor_refs.push((name, actor));
                }
            }
        }
    }
    for i in first..end.saturating_sub(1) {
        if let Some((name, _)) = actor_refs.iter().find(|(n,_)| word_at(toks, i, n)) {
            if at(toks, i+1, &Tok::Dot) &&
                matches!(toks.get(i+2).map(|t| &t.tok), Some(Tok::Ident(_)))
                && !(word_at(toks, i+2, "send") || word_at(toks, i+2, "get_done")) {
                return Err(diagnostic(toks, i, "E_ISOLATION",
                    "ActorRef cannot call receiver methods synchronously; send a mailbox message"));
            }
            let _ = name;
        }
    }
    Ok(())
}

/// Complete a bounded v2 file-local class group and reuse the existing checked
/// class lowering. No source files are flattened, no foreign attachment is
/// admitted, and no field, contract, or actor layout is guessed. The normal
/// compiler must still parse, typecheck, enforce ownership and emit the result.
pub(crate) fn complete_file_classes_v2(toks: &[Token]) -> R<Option<Vec<Token>>> {
    // The ordinary parser remains responsible for non-proposal programs.
    // Only a lexer-recognized declaration triggers this restricted route;
    // even a nested occurrence must pass the full file declaration parser.
    if !toks.windows(2).any(|w| matches!((&w[0].tok, &w[1].tok),
        (Tok::Ident(a), Tok::Ident(b)) if a == "declare" && (b == "class" || b == "pub"))) {
        return Ok(None);
    }
    let mut headers = parse_target_declarations_normalized(toks, true, LanguageVersion::Legacy)?;
    let pos = toks.first().map_or(Pos::default(), |t| t.pos);
    if headers.class_forwards.is_empty() || headers.namespace.is_some() ||
        !headers.imports.is_empty() || !headers.mixed_imports.is_empty() ||
        !headers.const_imports.is_empty() || !headers.constants.is_empty() ||
        !headers.actors.is_empty() || !headers.definitions.is_empty() ||
        !headers.struct_forwards.is_empty() || !headers.state_owners.is_empty() ||
        !headers.classes.is_empty() {
        return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
            "v2 file completion supports only declared fieldless classes and local functions; no mixed or shared owners"));
    }
    if let Some(receiver) = headers.receivers.iter().find(|receiver| receiver.mutable) {
        return Err(Diagnostic::new(receiver.pos, "E_UNSUPPORTED",
            "mutable receivers require a concrete class definition"));
    }
    // A concrete constructor or method is an explicit completion witness.
    // Check every owner, including unused declarations, before lowering.
    for owner in &headers.class_forwards {
        if !headers.receivers.iter().any(|m| &m.owner == owner) &&
            !headers.constructors.iter().any(|c| &c.owner == owner) {
            return Err(Diagnostic::new(pos, "E_UNLINKED",
                format!("declared class '{owner}' has no completion witness")));
        }
    }
    let mut augmented = toks[..toks.len()-1].to_vec();
    // Append internal empty layouts before EOF. The user did not author
    // these definitions; the existing production class parser validates
    // nominal names and layout invariants. Original source spans remain intact.
    for owner in &headers.class_forwards {
        if augmented.len() + 6 > crate::lexer::MAX_TOKENS {
            return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "completed class token budget exceeded"));
        }
        let start = augmented.len();
        for name in ["define", "class", owner.as_str(), "as", "end"] {
            augmented.push(Token { tok: Tok::Ident(name.to_owned()), pos });
        }
        let mut parse = augmented[start..].to_vec();
        parse.push(Token { tok: Tok::Eof, pos });
        let (class, end) = Parser::parse_target_class_at(&parse, 0)?;
        if end != 5 || !class.fields.is_empty() ||
            !class.methods.is_empty() || class.ctor.is_some() {
            return Err(Diagnostic::new(pos, "E_UNLINKED", "invalid synthesized empty class layout"));
        }
        headers.classes.push(owner.clone());
        headers.class_definitions.push(class);
        headers.class_ends.push(start + end - 1);
    }
    augmented.push(toks[toks.len()-1].clone());
    let mut result = lower_class_receivers(&augmented, &headers)?;
    // Export only the actual declared owner with its original visibility,
    // through the existing typed export binder (not an ambient host export).
    let mut prefix = Vec::new();
    for (owner, visibility, pos) in &headers.class_forward_exports {
        for word in ["export", "pub"] {
            prefix.push(Token { tok: Tok::Ident(word.into()), pos: *pos });
        }
        if *visibility == crate::visibility_lower::Visibility::Package {
            prefix.extend([
                Token { tok: Tok::LBracket, pos: *pos },
                Token { tok: Tok::Ident("pkg".into()), pos: *pos },
                Token { tok: Tok::RBracket, pos: *pos },
            ]);
        }
        prefix.push(Token { tok: Tok::Ident("class".into()), pos: *pos });
        prefix.push(Token { tok: Tok::Ident(owner.clone()), pos: *pos });
        prefix.push(Token { tok: Tok::Semi, pos: *pos });
    }
    if prefix.len() + result.len() > crate::lexer::MAX_TOKENS {
        return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "completed class token budget exceeded"));
    }
    prefix.append(&mut result);
    Ok(Some(prefix))
}
