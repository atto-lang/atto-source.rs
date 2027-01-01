//! `type Name = T;`, also written `define type Name as T;`: a second name for a
//! type (atto-spec opaque-newtypes-bounds-const-generics-v1). Every use is
//! replaced before generic declarations are copied, so later passes never see
//! an alias. It can be used in the file that declares it.
use super::*;
use generics::{Node, walk_unit};

impl Parser {
    /// The declaration after `type`.
    pub(super) fn type_alias(&mut self, equals: &str) -> Result<(String, TypeSyntax), String> {
        let name = self.name()?;
        if self.peek() == "<" {
            return Err(error(
                "E_GENERIC: a generic type alias is not supported yet",
            ));
        }
        self.need(equals)?;
        let ty = self.ty(0)?;
        self.need(";")?;
        Ok((name, ty))
    }
}

/// Replaces every use of a type alias by the type it stands for.
pub(super) fn expand(units: &mut [RawUnit]) -> Result<(), String> {
    for unit in units {
        let mut aliases = HashMap::new();
        for (name, ty) in std::mem::take(&mut unit.aliases) {
            let declared = unit.classes.iter().any(|class| class.name == name)
                || unit.interfaces.iter().any(|other| other.name == name)
                || unit.enums.iter().any(|other| other.export().0 == name)
                || unit.actors.iter().any(|actor| actor.name == name)
                || unit.errors.iter().any(|other| other.name() == name);
            if declared || generics::is_type_word(&name) || aliases.contains_key(&name) {
                return Err(error(format!("E_DUPLICATE: type {name}")));
            }
            aliases.insert(name, ty);
        }
        if aliases.is_empty() {
            continue;
        }
        // An alias that nothing uses must still name a type without a cycle.
        for ty in aliases.values() {
            replace(&mut ty.clone(), &aliases, 0)?;
        }
        for ty in &mut unit.stores {
            replace(ty, &aliases, 0)?;
        }
        walk_unit(unit, &mut |node| match node {
            Node::Type(ty) => replace(ty, &aliases, 0),
            _ => Ok(()),
        })?;
    }
    Ok(())
}
fn replace(
    ty: &mut TypeSyntax,
    aliases: &HashMap<String, TypeSyntax>,
    depth: usize,
) -> Result<(), String> {
    if let [name] = ty.name.as_slice()
        && let Some(target) = aliases.get(name)
    {
        if depth == aliases.len() {
            return Err(error(format!("E_TYPE: type {name} refers to itself")));
        }
        if !ty.args.is_empty() {
            return Err(error(format!("E_GENERIC: {name} takes no type arguments")));
        }
        *ty = target.clone();
        return replace(ty, aliases, depth + 1);
    }
    ty.args
        .iter_mut()
        .try_for_each(|ty| replace(ty, aliases, depth))
}
