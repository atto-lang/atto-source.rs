//! Files of one namespace are one scope: a name that a file does not declare
//! can be a top-level declaration of another file, without an import
//! (atto-spec 2026-12-31-same-namespace-access). Each lookup table gets a second
//! entry for such a name, so a lookup by file and name needs no other step.
use super::*;

/// The declarations that a file imports one by one, by local name: the unit that
/// declares each and its name there.
#[derive(Clone, Default)]
pub(super) struct Named {
    pub(super) types: HashMap<String, (usize, String)>,
    pub(super) functions: HashMap<String, (usize, String)>,
    /// Every file that the imports name.
    pub(super) files: Vec<usize>,
}
impl Named {
    fn contains(&self, name: &str) -> bool {
        self.types.contains_key(name) || self.functions.contains_key(name)
    }
}

/// Binds `import class Foo as Bar from ...` and the like in `user`.
pub(super) fn import_one(
    user: &mut RawUnit,
    other: &RawUnit,
    index: usize,
    import: &LinkedUnit,
) -> Result<(), String> {
    let (name, local) = (&import.exported_name, &import.local_name);
    // The keyword and visibility of each declaration with this name.
    let mut found: Vec<(&str, Visibility)> = Vec::new();
    if import.kind == LinkedImportKind::Function {
        let functions = other.functions.iter().filter(|f| f.name == *name);
        found.extend(functions.map(|function| ("fnc", function.public)));
    } else {
        found.extend(other.type_keyword(name));
    }
    let keyword = match import.kind {
        LinkedImportKind::Type(keyword) => keyword,
        _ => "fnc",
    };
    let from = Reach {
        scope: import.importer_scope.clone(),
        package: import.importer_package.clone(),
        ..Reach::default()
    };
    let mut target = (index, name.clone());
    let mut forwarded = false;
    if found.is_empty()
        && let Some(line) = other.reexport_for(name, keyword == "fnc", &from)?
    {
        found.push((line.kind, Visibility::Public));
        target = line.target.clone().unwrap_or(target);
        forwarded = true;
    }
    match found.first() {
        Some((actual, _)) if *actual != keyword => {
            return Err(error(format!(
                "E_IMPORT_KIND: {name} is not a {keyword}; write `import {actual}`"
            )));
        }
        Some(_) => {}
        None => {
            return Err(error(format!(
                "E_IMPORT: the file declares no {keyword} {name}"
            )));
        }
    }
    if !forwarded
        && !other.reach.shares(name, &from)
        && !found
            .iter()
            .any(|(_, public)| other.reach.opens(*public, &from))
    {
        return Err(error(format!("private {keyword} {name}")));
    }
    let declared = user.type_keyword(local).is_some()
        || user
            .functions
            .iter()
            .any(|function| function.name == *local);
    if declared || local == "main" || generics::is_type_word(local) {
        return Err(error(format!(
            "E_DUPLICATE_NAME: the file cannot import {local}, which it already declares or which is reserved"
        )));
    }
    let names = match import.kind {
        LinkedImportKind::Function => &mut user.named.functions,
        _ => &mut user.named.types,
    };
    match names.insert(local.clone(), target) {
        None => Ok(()),
        Some(_) => Err(error("duplicate import binding")),
    }
}

impl RawUnit {
    /// The keyword that declares the type `name`, and whether it is public.
    pub(super) fn type_keyword(&self, name: &str) -> Option<(&'static str, Visibility)> {
        let class = self.classes.iter().find(|class| class.name == name);
        let interface = self.interfaces.iter().find(|other| other.name == name);
        let actor = self.actors.iter().find(|actor| actor.name == name);
        let mut enums = self.enums.iter().map(enums::RawEnum::export);
        let failure = self.errors.iter().find(|class| class.name() == name);
        let alias = self.aliases.iter().find(|(alias, _, _)| alias == name);
        class
            .map(|class| {
                (
                    if class.value_type { "struct" } else { "class" },
                    class.public,
                )
            })
            .or_else(|| interface.map(|interface| ("interface", interface.public)))
            .or_else(|| actor.map(|actor| ("actor", actor.public)))
            .or_else(|| failure.map(|class| ("class", class.public())))
            .or_else(|| {
                enums
                    .find(|item| item.0 == name)
                    .map(|(_, public)| ("enum", public))
            })
            .or_else(|| alias.map(|(_, _, public)| ("type", *public)))
    }
    /// Whether this is the module `name`.
    pub(super) fn is_module(&self, name: &str) -> bool {
        self.module.as_ref().is_some_and(|(own, _)| own == name)
    }
    /// Whether the file declares a class, interface, enum, actor or error `name`.
    pub(super) fn declares_type(&self, name: &str) -> bool {
        self.classes.iter().any(|class| class.name == name)
            || self.interfaces.iter().any(|other| other.name == name)
            || self.enums.iter().any(|other| other.export().0 == name)
            || self.actors.iter().any(|actor| actor.name == name)
            || self.errors.iter().any(|other| other.name() == name)
    }
    /// Whether `user` may use the type `name` of this file.
    pub(super) fn admits_type(&self, name: &str, user: &Reach) -> bool {
        let public = self.type_keyword(name).map(|(_, public)| public);
        self.reach
            .admits(name, public.unwrap_or(Visibility::Private), user)
    }
}

/// Whether `user` sees `name` of `owner` without an import. An import of the
/// same name is nearer. The entry of a program belongs to that program.
pub(super) fn sees(units: &[RawUnit], user: usize, owner: usize, name: &str) -> bool {
    user != owner
        && name != "main"
        && !name.starts_with('$')
        && units[owner].reach.shares(name, &units[user].reach)
        && !units[user].imports.contains_key(name)
        && !units[user].named.contains(name)
}

/// The unit that declares the type written `name` in `user`, and its name there;
/// `user` itself when no other file does.
pub(super) fn type_home(units: &[RawUnit], user: usize, name: &str) -> (usize, String) {
    if !units[user].declares_type(name) {
        if let Some(target) = units[user].named.types.get(name) {
            return target.clone();
        }
        let mut owners = 0..units.len();
        if let Some(owner) = owners
            .find(|owner| sees(units, user, *owner, name) && units[*owner].declares_type(name))
        {
            return (owner, name.to_owned());
        }
    }
    (user, name.to_owned())
}

/// The names a file offers to its namespace, for a dotted module its first part.
pub fn shared_names(source: &str) -> Result<Vec<String>, String> {
    let unit = Parser::new(source, &[])?.unit(false, true)?;
    let module = |unit: &RawUnit| {
        let (name, _) = unit.module.as_ref().filter(|_| !unit.internal_module)?;
        name.split('.').next().map(str::to_owned)
    };
    // A file that holds only one module is that module.
    if unit.module.is_some() {
        return Ok(module(&unit).into_iter().collect());
    }
    let mut names: Vec<String> = unit.file_modules.iter().filter_map(module).collect();
    names.extend(unit.functions.into_iter().map(|f| f.name));
    names.extend(unit.classes.into_iter().map(|class| class.name));
    names.extend(unit.interfaces.into_iter().map(|interface| interface.name));
    names.extend(unit.actors.into_iter().map(|actor| actor.name));
    names.extend(unit.errors.iter().map(|class| class.name().to_owned()));
    names.extend(unit.enums.iter().map(|item| item.export().0.to_owned()));
    names.extend(unit.aliases.into_iter().map(|(name, _, _)| name));
    names.retain(|name| name != "main" && !unit.reach.internal.contains(name));
    Ok(names)
}

/// The dotted modules each namespace shares, of every linked file. The parser
/// reads such a name as one word, so it has to know them first.
#[derive(Default)]
pub(super) struct DottedModules(Vec<(String, String)>);

impl DottedModules {
    pub(super) fn of(units: &[LinkedUnit]) -> Result<Self, String> {
        let mut found = Self::default();
        let mut files = HashSet::new();
        found.add(units, &mut files)?;
        Ok(found)
    }
    fn add<'a>(
        &mut self,
        units: &'a [LinkedUnit],
        files: &mut HashSet<&'a PathBuf>,
    ) -> Result<(), String> {
        for unit in units {
            if let (Some(path), Some(scope)) = (&unit.source_identity, &unit.scope)
                && files.insert(path)
            {
                let names = crate::module_names::shared_dotted(&lex(&unit.source)?);
                self.0
                    .extend(names.into_iter().map(|name| (scope.clone(), name)));
            }
            self.add(&unit.imports, files)?;
        }
        Ok(())
    }
    pub(super) fn seen_from(&self, scope: Option<&str>) -> impl Iterator<Item = &str> {
        let seen = self.0.iter().filter(move |(own, _)| scope == Some(own));
        seen.map(|(_, name)| name.as_str())
    }
}

impl ModuleGraph {
    /// Binds the modules of each namespace in all its files, like an import.
    pub(super) fn share_modules(&mut self) {
        let shared = |unit: &RawUnit| {
            let (name, _) = unit.module.as_ref()?;
            (!unit.internal_module).then(|| (unit.reach.scope.clone(), name.clone()))
        };
        let modules: Vec<_> = self.units.iter().map(shared).collect();
        for (at, user) in self.units.iter_mut().enumerate() {
            for (index, module) in modules.iter().enumerate() {
                if let Some((scope, name)) = module
                    && index != at
                    && scope.is_some()
                    && *scope == user.reach.scope
                    && !user.declares_type(name)
                {
                    user.imports.entry(name.clone()).or_insert(index);
                }
            }
        }
    }
}

impl Checker<'_> {
    /// Whether a member of a declaration in `owner` is open to this function.
    /// Code of the declaring class does not need to ask.
    pub(super) fn opens(&self, public: Visibility, owner: usize) -> bool {
        let units = &self.declarations.units;
        units[owner]
            .reach
            .opens(public, &units[self.signature.unit].reach)
    }
    pub(super) fn opens_function(&self, index: usize) -> bool {
        let function = &self.declarations.functions[index];
        self.opens(function.public, function.unit)
    }
}

impl Declarations {
    /// Call once every class, interface, actor and enum has its number.
    pub(super) fn share_types(&mut self) {
        let Self {
            units,
            lent,
            class_names,
            interface_names,
            actor_names,
            enum_names,
            ..
        } = self;
        for names in [class_names, interface_names, actor_names, enum_names] {
            share(units, lent, names);
        }
    }
    /// Call once every error class has its number.
    pub(super) fn share_errors(&mut self) {
        share(&self.units, &mut self.lent, &mut self.error_names);
    }
    /// Call once every function has its number.
    pub(super) fn share_functions(&mut self) {
        // `None` when two files have such a function with other parameter types.
        // Like in one file, a call cannot choose between those yet.
        let mut found: HashMap<(usize, String, usize), Option<usize>> = HashMap::new();
        for ((owner, name, arity), id) in &self.function_names {
            for user in 0..self.units.len() {
                let key = (user, name.clone(), *arity);
                if sees(&self.units, user, *owner, name) && !self.function_names.contains_key(&key)
                {
                    found
                        .entry(key)
                        .and_modify(|known| *known = None)
                        .or_insert(Some(*id));
                }
            }
        }
        for (user, unit) in self.units.iter().enumerate() {
            for (local, (owner, name)) in &unit.named.functions {
                for ((unit, declared, arity), id) in &self.function_names {
                    let key = (user, local.clone(), *arity);
                    let function = &self.functions[*id];
                    if unit == owner
                        && declared == name
                        && !self.function_names.contains_key(&key)
                        && self.admits((*owner, name, Some(*arity)), user, function.public)
                    {
                        found.insert(key, Some(*id));
                    }
                }
            }
        }
        for (key, id) in found {
            let Some(id) = id else { continue };
            if self.units[key.0].reach.module {
                self.lent.insert((key.0, key.1.clone(), Some(key.2)));
            }
            self.function_names.insert(key, id);
        }
    }
    /// Whether `unit` may use the declaration that `owner.name` finds; `arity`
    /// is for a function. A module does not pass on the names it only sees.
    pub(super) fn admits(
        &self,
        (owner, name, arity): (usize, &str, Option<usize>),
        unit: usize,
        public: Visibility,
    ) -> bool {
        owner == unit
            || !self.lent.contains(&(owner, name.to_owned(), arity))
                && self.units[owner]
                    .reach
                    .admits(name, public, &self.units[unit].reach)
    }
}

/// Gives every file that sees a type of `names` its own entry for it.
fn share(
    units: &[RawUnit],
    lent: &mut HashSet<(usize, String, Option<usize>)>,
    names: &mut HashMap<(usize, String), usize>,
) {
    let declared: Vec<_> = names.iter().map(|(key, id)| (key.clone(), *id)).collect();
    for (user, unit) in units.iter().enumerate() {
        for (local, target) in &unit.named.types {
            if let Some(id) = names.get(target).copied()
                && !unit.declares_type(local)
            {
                names.insert((user, local.clone()), id);
                if unit.reach.module {
                    lent.insert((user, local.clone(), None));
                }
            }
        }
    }
    for ((owner, name), id) in declared {
        for user in 0..units.len() {
            if sees(units, user, owner, &name) && !units[user].declares_type(&name) {
                names.insert((user, name.clone()), id);
                if units[user].reach.module {
                    lent.insert((user, name.clone(), None));
                }
            }
        }
    }
}
