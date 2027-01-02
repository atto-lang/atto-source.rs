//! The build configuration that `#[cfg(...)]` reads, and the evaluation of its conditions.
//!
//! Every value comes from the caller of the compiler. Nothing is read from the environment. A
//! setting that is unknown, or that the caller did not give, is an error and never `false`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::RwLock;

use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};

type R<T> = Result<T, Diagnostic>;

const OPERATING_SYSTEMS: &[&str] = &["linux", "macos", "freebsd", "windows"];
const ARCHITECTURES: &[&str] = &["wasm32", "x86_64", "aarch64", "riscv64"];
const BACKENDS: &[&str] = &["wasm", "js", "llvm", "cranelift", "java", "graal", "dotnet", "c"];
const MAX_DEPTH: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildConfig {
    pub test: bool,
    /// `release` holds, and `debug` does not. It changes no generated code.
    pub release: bool,
    /// One of [`OPERATING_SYSTEMS`], when the caller names it.
    pub os: Option<&'static str>,
    /// Every declared feature, and whether it is on.
    pub features: BTreeMap<String, bool>,
    javascript: bool,
}

thread_local! { static SCOPED: RefCell<Option<BuildConfig>> = const { RefCell::new(None) }; }
static DEFAULT: RwLock<Option<BuildConfig>> = RwLock::new(None);

/// The known spelling of an operating system, for [`BuildConfig::os`].
pub fn operating_system(name: &str) -> Option<&'static str> {
    OPERATING_SYSTEMS.iter().find(|known| **known == name).copied()
}

/// The configuration of every compile in this process that [`with`] does not replace.
pub fn set(config: BuildConfig) {
    *DEFAULT.write().unwrap_or_else(|e| e.into_inner()) = Some(config);
}

/// Runs `f` with this configuration on this thread, and restores the former one.
pub fn with<T>(config: BuildConfig, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<BuildConfig>);
    impl Drop for Restore {
        fn drop(&mut self) { SCOPED.with(|s| *s.borrow_mut() = self.0.take()); }
    }
    let _restore = Restore(SCOPED.with(|s| s.borrow_mut().replace(config)));
    f()
}

pub(crate) fn with_javascript<T>(f: impl FnOnce() -> T) -> T {
    with(BuildConfig { javascript: true, ..current() }, f)
}

pub fn current() -> BuildConfig {
    SCOPED.with(|s| s.borrow().clone())
        .or_else(|| DEFAULT.read().unwrap_or_else(|e| e.into_inner()).clone())
        .unwrap_or_default()
}

impl BuildConfig {
    /// A text that differs whenever a condition could have another result.
    pub(crate) fn key(&self) -> String { format!("{self:?}") }

    /// Evaluates the condition in `t`, which holds nothing else. `at` is used when `t` is empty.
    pub(crate) fn holds(&self, t: &[Token], at: Pos) -> R<bool> {
        let mut p = Condition { config: self, t, i: 0, at };
        let value = p.any(0)?;
        if p.i < t.len() { return Err(p.syntax("expected '&&', '||' or the end of this condition")); }
        Ok(value)
    }
}

fn error(pos: Pos, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, code, message)
}

/// Both sides of `&&` and `||` are always read, so a wrong name is found on either side.
struct Condition<'a> { config: &'a BuildConfig, t: &'a [Token], i: usize, at: Pos }

impl Condition<'_> {
    fn pos(&self) -> Pos { self.t.get(self.i).or(self.t.last()).map_or(self.at, |t| t.pos) }

    fn syntax(&self, message: &str) -> Diagnostic { error(self.pos(), "E_ATTRIBUTE_SYNTAX", message) }

    fn word(&self, at: usize) -> Option<&str> {
        match self.t.get(at).map(|t| &t.tok) { Some(Tok::Ident(s)) => Some(s), _ => None }
    }

    fn is(&self, at: usize, tok: &Tok) -> bool { self.t.get(at).is_some_and(|t| t.tok == *tok) }

    fn eat(&mut self, tok: &Tok) -> bool {
        let found = self.is(self.i, tok);
        self.i += usize::from(found);
        found
    }

    /// `&&` and `||` are two tokens, and have a word as another spelling.
    fn operator(&mut self, half: &Tok, name: &str) -> bool {
        let length = if self.word(self.i) == Some(name) { 1 }
            else if self.is(self.i, half) && self.is(self.i + 1, half) && self.joined() { 2 } else { 0 };
        self.i += length;
        length > 0
    }

    /// Whether nothing stands between this token and the next one, as in `&&`.
    fn joined(&self) -> bool {
        let (a, b) = (self.t[self.i].pos, self.t[self.i + 1].pos);
        a.line == b.line && a.col + 1 == b.col
    }

    fn any(&mut self, depth: usize) -> R<bool> {
        let mut value = self.all(depth)?;
        while self.operator(&Tok::Pipe, "or") { value |= self.all(depth)?; }
        Ok(value)
    }

    fn all(&mut self, depth: usize) -> R<bool> {
        let mut value = self.one(depth)?;
        while self.operator(&Tok::Amp, "and") { value &= self.one(depth)?; }
        Ok(value)
    }

    fn one(&mut self, depth: usize) -> R<bool> {
        if depth > MAX_DEPTH { return Err(error(self.pos(), "E_SOURCE_LIMIT", "this condition is nested too deeply")); }
        if self.eat(&Tok::Bang) { return Ok(!self.one(depth + 1)?); }
        if self.word(self.i) == Some("not") { self.i += 1; return Ok(!self.one(depth + 1)?); }
        if self.eat(&Tok::LParen) {
            let value = self.any(depth + 1)?;
            return if self.eat(&Tok::RParen) { Ok(value) } else { Err(self.syntax("expected ')' in this condition")) };
        }
        self.setting()
    }

    fn setting(&mut self) -> R<bool> {
        let pos = self.pos();
        let Some(name) = self.word(self.i).map(str::to_owned) else {
            return Err(self.syntax("expected a build setting, such as 'test' or 'target.os == #linux'"));
        };
        self.i += 1;
        match name.as_str() {
            "test" => Ok(self.config.test),
            "release" => Ok(self.config.release),
            "debug" => Ok(!self.config.release),
            "feature" => self.feature(),
            "target" => self.target(pos),
            _ => Err(error(pos, "E_CFG_UNKNOWN", format!(
                "'{name}' is not a build setting; the settings are test, debug, release, feature and target"))),
        }
    }

    /// `feature: "networking"`.
    fn feature(&mut self) -> R<bool> {
        if !self.eat(&Tok::Colon) { return Err(self.syntax("write a feature as: feature: \"networking\"")); }
        let pos = self.pos();
        let Some(Tok::Str(name)) = self.t.get(self.i).map(|t| &t.tok) else {
            return Err(error(pos, "E_CFG_TYPE", "the name of a feature is a string"));
        };
        self.i += 1;
        self.config.features.get(name).copied().ok_or_else(|| error(pos, "E_CFG_UNKNOWN", format!(
            "this build declares no feature '{name}'; add --feature={name} or --feature={name}=off")))
    }

    /// `target.os == #linux`.
    fn target(&mut self, pos: Pos) -> R<bool> {
        let field = if self.eat(&Tok::Dot) { self.word(self.i).map(str::to_owned) } else { None };
        let Some(field) = field else { return Err(self.syntax("expected target.os, target.arch or target.backend")) };
        self.i += 1;
        let (known, actual) = match field.as_str() {
            "os" => (OPERATING_SYSTEMS, self.config.os),
            "arch" => (ARCHITECTURES, (!self.config.javascript).then_some("wasm32")),
            "backend" => (BACKENDS, Some(if self.config.javascript { "js" } else { "wasm" })),
            _ => return Err(error(pos, "E_CFG_UNKNOWN", format!(
                "'target.{field}' is not a build setting; there are target.os, target.arch and target.backend"))),
        };
        let equal = if self.eat(&Tok::EqEq) { true } else if self.eat(&Tok::NotEq) { false } else {
            match self.word(self.i) {
                Some("eq") => { self.i += 1; true }
                Some("neq") => { self.i += 1; false }
                _ => return Err(self.syntax("compare a target setting with a symbol, such as target.os == #linux")),
            }
        };
        let at = self.pos();
        let Some(value) = self.word(self.i).and_then(|w| w.strip_prefix('#')).map(str::to_owned) else {
            return Err(error(at, "E_CFG_TYPE", format!("'target.{field}' is compared with a symbol, such as #{}", known[0])));
        };
        self.i += 1;
        if !known.contains(&value.as_str()) {
            return Err(error(at, "E_CFG_UNKNOWN", format!("'#{value}' is not a value of target.{field}; the values are #{}", known.join(", #"))));
        }
        let Some(actual) = actual else {
            return Err(error(pos, "E_CFG_UNKNOWN", if field == "os" {
                "this build does not name an operating system; add --target-os=linux, macos, freebsd or windows".to_owned()
            } else { format!("'target.{field}' has no value for this backend") }));
        };
        Ok((actual == value) == equal)
    }
}
