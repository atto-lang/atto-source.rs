//! Compile-time admission of an actor hot upgrade (atto-cbc21 HU02, HU03).
//!
//! `attoc --actor-state-manifest=PATH` records the state fields and mail type
//! of every actor in the emitted module. Compiling the next version with
//! `--upgrade-from=PATH` refuses to publish it unless each actor's state can be
//! derived from the old one:
//!   - a field with the same name and type is carried;
//!   - a new field starts from its int or bool literal initializer;
//!   - a removed, renamed or retyped field needs an explicit migrator and is
//!     refused. A rename is never inferred from spelling.
//!
//! The rules and diagnostic codes are those of atto-source.llvm #2508 and
//! atto-source.java #3953. The file format is separate, because an in-place
//! upgrade never crosses backends.
//!
//! The manifest is a compatibility record, NOT authority: nothing proves that it
//! describes the module that is running. This compiler has no live actor upgrade
//! yet; a runtime that adds one must keep its own check.
use crate::ast::{ActorKind, Expr, ExprKind, Type, UnOp};
use crate::check::TActor;
use crate::sha256::hex_digest;
use std::cell::{Cell, RefCell};

const HEADER: &str = "atto.actor.state-manifest.rs.v1";
pub const MAX_BYTES: usize = 1 << 20;

/// One state field, as the checker resolved it.
#[derive(Clone, Debug)]
pub struct StateField {
    pub name: String,
    pub ty: Type,
    /// The initializer is an int or bool literal, so a new field can take it.
    pub literal: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActorState {
    pub name: String,
    pub kind: String,
    pub mail: String,
    pub fields: Vec<FieldState>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldState {
    pub name: String,
    pub ty: String,
    /// Known only for the version being compiled; not written to a manifest.
    pub literal: bool,
}

/// An int or bool literal, or a negated int literal. `1 + 1` is not one: the
/// other backends do not fold it either.
pub(crate) fn literal_initializer(init: &Expr) -> bool {
    match &init.kind {
        ExprKind::Int(_) | ExprKind::Bool(_) => true,
        ExprKind::Unary(UnOp::Neg, value) => matches!(value.kind, ExprKind::Int(_)),
        _ => false,
    }
}

type Emitted = (String, Result<Vec<ActorState>, String>);
thread_local! { static SINK: RefCell<Option<Emitted>> = const { RefCell::new(None) }; }
thread_local! { static ENABLED: Cell<bool> = const { Cell::new(false) }; }

/// Start recording on this thread.
pub fn begin() {
    ENABLED.set(true);
    SINK.with(|s| *s.borrow_mut() = None);
}

/// Called where a checked program becomes the final module.
pub(crate) fn emitted(actors: &[TActor], module: &[u8]) {
    if ENABLED.get() {
        SINK.with(|s| *s.borrow_mut() = Some((hex_digest(module), describe(actors))));
    }
}

/// Actors of exactly `module`. A compile path that never reported this module
/// is an error, so no mode can skip the check silently.
pub fn finish(module: &[u8]) -> Result<Vec<ActorState>, String> {
    ENABLED.set(false);
    match SINK.with(|s| s.borrow_mut().take()) {
        Some((digest, actors)) if digest == hex_digest(module) => actors,
        _ => Err("E_UPGRADE_UNSUPPORTED: this compile profile does not record actor state".into()),
    }
}

fn describe(actors: &[TActor]) -> Result<Vec<ActorState>, String> {
    let scalar = |actor: &str, what: &str, ty: Type| match ty {
        // `Type::name` is not a unique identity for the other types.
        Type::Int | Type::Bool | Type::Float | Type::Str => Ok(ty.name().to_string()),
        _ => Err(format!("E_UPGRADE_UNSUPPORTED: actor {actor}: {what} has no scalar state identity")),
    };
    actors.iter().map(|a| Ok(ActorState {
        name: a.name.clone(),
        kind: if a.kind == ActorKind::Serial { "serial" } else { "default" }.into(),
        mail: scalar(&a.name, "mail payload", a.payload)?,
        fields: a.state.iter().map(|f| Ok(FieldState {
            name: f.name.clone(),
            ty: scalar(&a.name, &format!("field '{}'", f.name), f.ty)?,
            literal: f.literal,
        })).collect::<Result<_, String>>()?,
    })).collect()
}

/// One record per line, LF endings:
/// `actor <Name> <default|serial> <mail type>`, `field <name> <type>`, then
/// `end <SHA-256 of everything above>`, which catches an edited file.
pub fn render(actors: &[ActorState]) -> String {
    let mut out = format!("{HEADER}\n");
    for a in actors {
        out += &format!("actor {} {} {}\n", a.name, a.kind, a.mail);
        for f in &a.fields { out += &format!("field {} {}\n", f.name, f.ty); }
    }
    let digest = hex_digest(out.as_bytes());
    out + &format!("end {digest}\n")
}

pub fn parse(text: &str) -> Result<Vec<ActorState>, String> {
    let invalid = |why: String| format!("E_UPGRADE_MANIFEST_INVALID: {why}");
    if text.len() > MAX_BYTES { return Err(invalid("larger than 1 MiB".into())); }
    let end = text.rfind("end ").ok_or_else(|| invalid("truncated".into()))?;
    let (body, tail) = text.split_at(end);
    if tail != format!("end {}\n", hex_digest(body.as_bytes())) {
        return Err(invalid("contents do not match their digest".into()));
    }
    let mut lines = body.lines();
    if lines.next() != Some(HEADER) { return Err(invalid("unknown format".into())); }
    let mut actors: Vec<ActorState> = Vec::new();
    for (index, line) in lines.enumerate() {
        let bad = || invalid(format!("bad record at line {}", index + 2));
        match line.split(' ').collect::<Vec<_>>()[..] {
            ["actor", name, kind, mail] if !actors.iter().any(|a| a.name == name) =>
                actors.push(ActorState { name: name.into(), kind: kind.into(), mail: mail.into(), fields: Vec::new() }),
            ["field", name, ty] => {
                let fields = &mut actors.last_mut().ok_or_else(bad)?.fields;
                if fields.iter().any(|f| f.name == name) { return Err(bad()); }
                fields.push(FieldState { name: name.into(), ty: ty.into(), literal: false });
            }
            _ => return Err(bad()),
        }
    }
    Ok(actors)
}

/// Every reason why `to` cannot replace `from` in place; empty means that each
/// migration is derivable. Actors that are new in `to` are fine.
pub fn refusals(from: &[ActorState], to: &[ActorState]) -> Vec<String> {
    let mut out = Vec::new();
    for old in from {
        let mut refuse = |code: &str, why: String| out.push(format!("{code}: actor {}: {why}", old.name));
        let Some(now) = to.iter().find(|a| a.name == old.name) else {
            refuse("E_UPGRADE_ACTOR_REMOVED", "not defined by this version".into());
            continue;
        };
        if old.mail != now.mail {
            refuse("E_UPGRADE_SEAM_INCOMPATIBLE",
                format!("message protocol changed from {} to {}", old.mail, now.mail));
        }
        if old.kind != now.kind {
            refuse("E_UPGRADE_SEAM_INCOMPATIBLE",
                format!("actor kind changed from {} to {}", old.kind, now.kind));
        }
        for field in &old.fields {
            match now.fields.iter().find(|f| f.name == field.name) {
                None => refuse("E_UPGRADE_MIGRATE_MISSING", format!(
                    "field '{}' was removed or renamed, which needs an explicit migrator", field.name)),
                Some(f) if f.ty != field.ty => refuse("E_UPGRADE_MIGRATE_MISSING", format!(
                    "field '{}' changed type from {} to {}, which needs an explicit migrator",
                    field.name, field.ty, f.ty)),
                Some(_) => {}
            }
        }
        for field in &now.fields {
            if !field.literal && !old.fields.iter().any(|f| f.name == field.name) {
                refuse("E_UPGRADE_FIELD_UNSOURCED", format!(
                    "new field '{}' has no int or bool literal initializer to start from", field.name));
            }
        }
    }
    out
}
