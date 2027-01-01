//! Generic classes and functions, compiled as one concrete copy per use
//! (atto-spec generic-callables-v1). The pass runs after linking and before any
//! declaration is resolved, so the checker only ever sees concrete types.
//!
//! A type argument is resolved where it is written. Inside a copy it is kept as
//! `$unit.<index>.<name>`, which names the same declaration from every file.
//! A call may leave its type arguments out; `inference` then finds them.
use super::*;
use inference::{Answers, Site, Templates};

const MAX_COPIES: usize = 256;
/// `f<T>` calling `f<Pair<T, T>>` doubles the name of each copy.
const MAX_COPY_NAME: usize = 1024;
pub(super) const UNIT: &str = "$unit";

/// `T`, or `T: Eq` for a type whose values `eq` can compare.
#[derive(Clone)]
pub(super) struct TypeParameter {
    pub(super) name: String,
    pub(super) equality: bool,
}
impl TypeParameter {
    /// Whether the receiver of a method names the parameters of its class. It
    /// may leave out a limit, but not add one.
    pub(super) fn repeats(receiver: &[Self], class: &[Self]) -> bool {
        receiver.len() == class.len()
            && receiver
                .iter()
                .zip(class)
                .all(|(own, of)| own.name == of.name && (of.equality || !own.equality))
    }
}

/// Types that `resolve_type` handles before any declaration.
const RESERVED: &[&str] = &[
    "ActorMail",
    "ActorRef",
    "ActorSlot",
    "ActorTargets",
    "ActorTargetsBuilder",
    "Array",
    "Borrow",
    "Channel",
    "Future",
    "InvertedArray",
    "Option",
    "Result",
    "Shared",
    "TryWriteResult",
];

/// Whether `name` already means a type everywhere.
pub(super) fn is_type_word(name: &str) -> bool {
    RESERVED.contains(&name)
        || primitive_type(name).is_some()
        || crate::frontend::primitive_spelling::is_type_name(name)
}

impl Parser {
    /// `<T, U: Eq>` after a declared name.
    pub(super) fn type_parameters(&mut self) -> Result<Vec<TypeParameter>, String> {
        let mut names: Vec<TypeParameter> = Vec::new();
        if !self.eat("<") {
            return Ok(names);
        }
        loop {
            let name = self.name()?;
            if is_type_word(&name) {
                return Err(error(format!("E_GENERIC: {name} is already a type")));
            }
            if names.iter().any(|known| known.name == name) {
                return Err(error(format!("E_GENERIC: duplicate type parameter {name}")));
            }
            let equality = self.eat(":");
            if equality && !self.eat("Eq") {
                return Err(error(format!(
                    "E_GENERIC: Eq is the only limit of a type parameter yet, found {}",
                    self.peek()
                )));
            }
            names.push(TypeParameter { name, equality });
            if names.len() > 4 {
                return Err(error("type parameter limit"));
            }
            if self.peek() == "=" {
                return Err(error(
                    "E_GENERIC: defaults of type parameters are not supported yet",
                ));
            }
            if !self.eat(",") {
                break;
            }
        }
        self.need(">")?;
        self.cover_refuse("generic declarations");
        Ok(names)
    }
    /// Builders are made per written `ActorTargets<T>`, before copies exist.
    pub(super) fn no_targets_since(&self, count: usize) -> Result<(), String> {
        if self.targets.len() == count {
            return Ok(());
        }
        Err(error(
            "E_GENERIC: ActorTargets is not supported in a generic declaration yet",
        ))
    }
    /// The type arguments of `name<int>(...)`. Without a closing `>` directly
    /// before `(`, the `<` is a comparison and nothing is read.
    pub(super) fn call_type_arguments(&mut self, callee: &Expr) -> Option<Vec<TypeSyntax>> {
        if self.peek() != "<" || !matches!(callee, Expr::Name(_) | Expr::Member(..)) {
            return None;
        }
        let (at, targets) = (self.at, self.targets.len());
        self.at += 1;
        let mut arguments = Vec::new();
        while let Ok(ty) = self.ty(0) {
            arguments.push(ty);
            if arguments.len() < 4 && self.eat(",") {
                continue;
            }
            if self.eat(">") && self.peek() == "(" {
                return Some(arguments);
            }
            break;
        }
        self.at = at;
        self.targets.truncate(targets);
        None
    }
}

/// A type or call reached by `walk`. The outermost type is given; an expression
/// is given before its parts.
pub(super) enum Node<'a> {
    Type(&'a mut TypeSyntax),
    Expr(&'a mut Expr),
    /// The target of an assignment, before its parts.
    Place(&'a mut Expr),
}
pub(super) type Visit<'a> = dyn FnMut(Node<'_>) -> Result<(), String> + 'a;

pub(super) fn walk_parameters(
    parameters: &mut [Parameter],
    visit: &mut Visit<'_>,
) -> Result<(), String> {
    parameters
        .iter_mut()
        .try_for_each(|parameter| visit(Node::Type(&mut parameter.ty)))
}
fn walk_function(function: &mut RawFunction, visit: &mut Visit<'_>) -> Result<(), String> {
    walk_parameters(&mut function.params, visit)?;
    visit(Node::Type(&mut function.result))?;
    walk_body(&mut function.body, visit)
}
pub(super) fn walk_fields(fields: &mut [RawField], visit: &mut Visit<'_>) -> Result<(), String> {
    for field in fields {
        visit(Node::Type(&mut field.ty))?;
        if let Some(init) = &mut field.init {
            walk_expr(init, visit)?;
        }
    }
    Ok(())
}
fn walk_class(class: &mut RawClass, visit: &mut Visit<'_>) -> Result<(), String> {
    walk_fields(&mut class.fields, visit)?;
    for method in &mut class.methods {
        walk_function(method, visit)?;
    }
    if let Some(constructor) = &mut class.constructor {
        walk_parameters(&mut constructor.params, visit)?;
        walk_body(&mut constructor.body, visit)?;
    }
    class
        .implements
        .iter_mut()
        .try_for_each(|ty| visit(Node::Type(ty)))
}
fn walk_interface(interface: &mut RawInterface, visit: &mut Visit<'_>) -> Result<(), String> {
    for method in &mut interface.methods {
        walk_parameters(&mut method.params, visit)?;
        visit(Node::Type(&mut method.result))?;
    }
    interface
        .parents
        .iter_mut()
        .try_for_each(|ty| visit(Node::Type(ty)))
}
fn walk_actor(actor: &mut RawActor, visit: &mut Visit<'_>) -> Result<(), String> {
    for (input, output) in actor.contract.iter_mut().chain(&mut actor.pipe_contract) {
        visit(Node::Type(input))?;
        visit(Node::Type(output))?;
    }
    walk_fields(&mut actor.fields, visit)?;
    walk_function(&mut actor.receive, visit)?;
    let hooks = actor
        .init
        .iter_mut()
        .chain(&mut actor.on_start)
        .chain(&mut actor.retire)
        .chain(&mut actor.members);
    for (hook, _) in hooks {
        walk_function(hook, visit)?;
    }
    for block in &mut actor.migrations {
        block.walk(visit)?;
    }
    Ok(())
}
pub(super) fn walk_unit(unit: &mut RawUnit, visit: &mut Visit<'_>) -> Result<(), String> {
    for class in &mut unit.classes {
        walk_class(class, visit)?;
    }
    for class in &mut unit.errors {
        class.walk(visit)?;
    }
    for interface in &mut unit.interfaces {
        walk_interface(interface, visit)?;
    }
    for actor in &mut unit.actors {
        walk_actor(actor, visit)?;
    }
    for function in &mut unit.functions {
        walk_function(function, visit)?;
    }
    for ty in unit.enums.iter_mut().flat_map(enums::RawEnum::types_mut) {
        visit(Node::Type(ty))?;
    }
    unit.targets
        .iter_mut()
        .try_for_each(|ty| visit(Node::Type(ty)))
}
pub(super) fn walk_body(body: &mut [Stmt], visit: &mut Visit<'_>) -> Result<(), String> {
    body.iter_mut()
        .try_for_each(|statement| walk_statement(statement, visit))
}
fn walk_statement(statement: &mut Stmt, visit: &mut Visit<'_>) -> Result<(), String> {
    match statement {
        Stmt::Let(_, ty, value, _) => {
            if let Some(ty) = ty {
                visit(Node::Type(ty))?;
            }
            walk_expr(value, visit)
        }
        Stmt::TupleLet(_, value, _)
        | Stmt::InitField(_, value)
        | Stmt::Panic(value)
        | Stmt::Throw(value)
        | Stmt::Raise(value)
        | Stmt::Eval(value) => walk_expr(value, visit),
        Stmt::Set(place, value) => {
            visit(Node::Place(place))?;
            walk_expr(place, visit)?;
            walk_expr(value, visit)
        }
        Stmt::WriteChannel(place, value) => {
            walk_expr(place, visit)?;
            walk_expr(value, visit)
        }
        Stmt::For(init, condition, step, body) => {
            walk_statement(init, visit)?;
            walk_expr(condition, visit)?;
            walk_body(step, visit)?;
            walk_body(body, visit)
        }
        Stmt::ForEach(_, _, values, body) => {
            walk_expr(values, visit)?;
            walk_body(body, visit)
        }
        Stmt::Loop(body) => walk_body(body, visit),
        Stmt::Break | Stmt::Continue | Stmt::Cooperate | Stmt::Cover(_) => Ok(()),
        Stmt::ActorMatch(value, arms) => {
            walk_expr(value, visit)?;
            for (ty, _, body) in arms {
                visit(Node::Type(ty))?;
                walk_body(body, visit)?;
            }
            Ok(())
        }
        Stmt::TryWriteMatch(value, arms) => {
            walk_expr(value, visit)?;
            arms.iter_mut()
                .try_for_each(|(_, _, body)| walk_body(body, visit))
        }
        Stmt::EnumMatch(value, arms) => {
            walk_expr(value, visit)?;
            for (pattern, body) in arms {
                if let Some(guard) = pattern.guard_mut() {
                    walk_expr(guard, visit)?;
                }
                walk_body(body, visit)?;
            }
            Ok(())
        }
        Stmt::Try(body, _, catch) => {
            walk_body(body, visit)?;
            walk_body(catch, visit)
        }
        Stmt::Protect(body, cleanup) => {
            walk_body(body, visit)?;
            for (_, ty, value) in &mut cleanup.captures {
                visit(Node::Type(ty))?;
                walk_expr(value, visit)?;
            }
            walk_body(&mut cleanup.body, visit)
        }
        Stmt::Return(value) => value
            .iter_mut()
            .try_for_each(|value| walk_expr(value, visit)),
        Stmt::If(condition, yes, no) => {
            walk_expr(condition, visit)?;
            walk_body(yes, visit)?;
            walk_body(no, visit)
        }
    }
}
pub(super) fn walk_expr(expr: &mut Expr, visit: &mut Visit<'_>) -> Result<(), String> {
    visit(Node::Expr(expr))?;
    match expr {
        Expr::Int(_)
        | Expr::Bool(_)
        | Expr::Text(_)
        | Expr::Name(_)
        | Expr::Sleep(_)
        | Expr::Symbol(_)
        | Expr::Caught(_, None) => Ok(()),
        Expr::IsError(_, ty) | Expr::Caught(_, Some(ty)) => visit(Node::Type(ty)),
        Expr::Member(value, _)
        | Expr::Prefix(_, value)
        | Expr::Lambda(_, _, value)
        | Expr::NamedArg(_, value)
        | Expr::Cover(_, value)
        | Expr::SelectPlan(value)
        | Expr::Early(value) => walk_expr(value, visit),
        Expr::Function(lambda) => {
            for (ty, _) in &mut lambda.params {
                if let Some(ty) = ty {
                    visit(Node::Type(ty))?;
                }
            }
            if let Some(ty) = &mut lambda.result {
                visit(Node::Type(ty))?;
            }
            walk_body(&mut lambda.body, visit)
        }
        Expr::Index(left, right)
        | Expr::Binary(_, left, right)
        | Expr::TryChannelWrite(left, right) => {
            walk_expr(left, visit)?;
            walk_expr(right, visit)
        }
        Expr::Call(callee, arguments) => {
            walk_expr(callee, visit)?;
            arguments
                .iter_mut()
                .try_for_each(|value| walk_expr(value, visit))
        }
        Expr::Generic(callee, arguments) => {
            for ty in arguments {
                visit(Node::Type(ty))?;
            }
            walk_expr(callee, visit)
        }
        Expr::New(ty, arguments) | Expr::Spawn(ty, arguments, _, _) => {
            visit(Node::Type(ty))?;
            arguments
                .iter_mut()
                .try_for_each(|value| walk_expr(value, visit))
        }
        Expr::Choose(test, yes, no) => {
            walk_expr(test, visit)?;
            walk_expr(yes, visit)?;
            walk_expr(no, visit)
        }
        Expr::StateGuard(_, _, body, result) => {
            walk_body(body, visit)?;
            result
                .iter_mut()
                .try_for_each(|value| walk_expr(value, visit))
        }
        Expr::PipeBuffer(ty, value) | Expr::ChannelNew(ty, value) => {
            visit(Node::Type(ty))?;
            walk_expr(value, visit)
        }
        Expr::Task(ty, body) => {
            visit(Node::Type(ty))?;
            walk_body(body, visit)
        }
        Expr::List(values) => values
            .iter_mut()
            .try_for_each(|value| walk_expr(value, visit)),
        Expr::SelectStatic(ty, arms) => {
            visit(Node::Type(ty))?;
            for arm in arms {
                walk_expr(&mut arm.endpoint, visit)?;
                if let Some(ty) = &mut arm.annotation {
                    visit(Node::Type(ty))?;
                }
                walk_expr(&mut arm.arm, visit)?;
            }
            Ok(())
        }
        Expr::Variant(value, fields) => {
            walk_expr(value, visit)?;
            fields
                .iter_mut()
                .try_for_each(|(_, value)| walk_expr(value, visit))
        }
        Expr::Type(ty) => visit(Node::Type(ty)),
        Expr::Match(ty, value, arms) => {
            if let Some(ty) = ty {
                visit(Node::Type(ty))?;
            }
            walk_expr(value, visit)?;
            for (pattern, value) in arms {
                if let Some(guard) = pattern.guard_mut() {
                    walk_expr(guard, visit)?;
                }
                walk_expr(value, visit)?;
            }
            Ok(())
        }
    }
}

enum Copy {
    Class(RawClass),
    Interface(RawInterface),
    Function(RawFunction),
}
#[derive(Default)]
struct Expander {
    /// Imports of each unit, by local name.
    imports: Vec<HashMap<String, usize>>,
    reach: Vec<Reach>,
    /// Classes, interfaces and enums that are not generic, and whether each is
    /// public.
    types: HashMap<(usize, String), bool>,
    actors: HashSet<(usize, String)>,
    classes: HashMap<(usize, String), RawClass>,
    interfaces: HashMap<(usize, String), RawInterface>,
    /// By unit, name and parameter count, like every other function.
    functions: HashMap<(usize, String, usize), RawFunction>,
    made: HashSet<(usize, String, Option<usize>)>,
    templates: Templates,
    /// What the checker found for calls without type arguments.
    answers: Answers,
    /// The next call of this kind in the declaration that is read now.
    site: Site,
    /// Copies whose own types and calls are still to be expanded.
    queue: VecDeque<(usize, Copy)>,
}

/// Replaces every generic use in `units` by a concrete copy. A call without
/// type arguments that has no answer yet stays an open site.
pub(super) fn expand(units: &mut [RawUnit], answers: &Answers) -> Result<Templates, String> {
    let mut expander = Expander {
        answers: answers.clone(),
        ..Expander::default()
    };
    for (index, unit) in units.iter_mut().enumerate() {
        expander.declare(index, unit)?;
    }
    for (index, unit) in units.iter_mut().enumerate() {
        expander.site = (index, String::new(), 0);
        walk_unit(unit, &mut |node| expander.node(index, node))?;
    }
    while let Some((index, copy)) = expander.queue.pop_front() {
        match copy {
            Copy::Class(mut class) => {
                expander.site = (index, class.name.clone(), 0);
                walk_class(&mut class, &mut |node| expander.node(index, node))?;
                units[index].classes.push(class);
            }
            Copy::Interface(mut interface) => {
                walk_interface(&mut interface, &mut |node| expander.node(index, node))?;
                units[index].interfaces.push(interface);
            }
            Copy::Function(mut function) => {
                let arity = function.params.len();
                expander.site = (index, format!("{}/{arity}", function.name), 0);
                walk_function(&mut function, &mut |node| expander.node(index, node))?;
                units[index].functions.push(function);
            }
        }
    }
    let mut templates = expander.templates;
    templates.functions = expander.functions;
    Ok(templates)
}

impl Expander {
    /// Moves the generic declarations out of `unit` and records its types.
    fn declare(&mut self, index: usize, unit: &mut RawUnit) -> Result<(), String> {
        self.imports.push(unit.imports.clone());
        self.reach.push(unit.reach.clone());
        let key = |name: &str| (index, name.to_owned());
        let (generic_interfaces, plain): (Vec<_>, Vec<_>) = std::mem::take(&mut unit.interfaces)
            .into_iter()
            .partition(|interface| !interface.type_parameters.is_empty());
        for interface in &plain {
            self.types.insert(key(&interface.name), interface.public);
        }
        unit.interfaces = plain;
        for item in &unit.enums {
            let (name, public) = item.export();
            self.types.insert(key(name), public);
        }
        for actor in &unit.actors {
            self.actors.insert(key(&actor.name));
        }
        let (generic, plain): (Vec<_>, Vec<_>) = std::mem::take(&mut unit.classes)
            .into_iter()
            .partition(|class| !class.type_parameters.is_empty());
        for class in &plain {
            self.types.insert(key(&class.name), class.public);
        }
        unit.classes = plain;
        let mut parameters = Vec::new();
        for class in generic {
            let key = key(&class.name);
            if RESERVED.contains(&class.name.as_str())
                || self.types.contains_key(&key)
                || self.actors.contains(&key)
                || self.classes.contains_key(&key)
            {
                return Err(error(format!("E_DUPLICATE: generic class {}", class.name)));
            }
            parameters.extend(class.type_parameters.iter().cloned());
            self.classes.insert(key, class);
        }
        for interface in generic_interfaces {
            let key = key(&interface.name);
            if RESERVED.contains(&interface.name.as_str())
                || self.types.contains_key(&key)
                || self.actors.contains(&key)
                || self.classes.contains_key(&key)
                || self.interfaces.contains_key(&key)
            {
                return Err(error(format!(
                    "E_DUPLICATE: generic interface {}",
                    interface.name
                )));
            }
            parameters.extend(interface.type_parameters.iter().cloned());
            self.interfaces.insert(key, interface);
        }
        let (generic, plain): (Vec<_>, Vec<_>) = std::mem::take(&mut unit.functions)
            .into_iter()
            .partition(|function| !function.type_parameters.is_empty());
        for function in generic {
            let key = (index, function.name.clone(), function.params.len());
            if plain
                .iter()
                .any(|other| other.name == function.name && other.params.len() == key.2)
                || self.functions.contains_key(&key)
            {
                return Err(error(format!(
                    "E_DUPLICATE: generic function {}",
                    function.name
                )));
            }
            parameters.extend(function.type_parameters.iter().cloned());
            self.functions.insert(key, function);
        }
        unit.functions = plain;
        for TypeParameter { name, .. } in parameters {
            let key = key(&name);
            if self.types.contains_key(&key)
                || self.actors.contains(&key)
                || self.classes.contains_key(&key)
                || self.interfaces.contains_key(&key)
            {
                return Err(error(format!(
                    "E_GENERIC: type parameter {name} is also a declared type"
                )));
            }
        }
        Ok(())
    }
    fn node(&mut self, unit: usize, node: Node<'_>) -> Result<(), String> {
        match node {
            Node::Type(ty) => self.ty(unit, ty),
            Node::Expr(Expr::Call(callee, arguments)) => self.callee(unit, callee, arguments.len()),
            Node::Expr(_) | Node::Place(_) => Ok(()),
        }
    }
    /// The unit and name of `name` or `import.name`, as written in `unit`.
    fn place(&self, unit: usize, path: &[String]) -> Option<(usize, String)> {
        match path {
            [name] => Some((unit, name.clone())),
            [module, name] => Some((*self.imports[unit].get(module)?, name.clone())),
            _ => None,
        }
    }
    fn reaches(&self, owner: usize, name: &str, unit: usize) -> bool {
        owner == unit || self.reach[owner].shares(name, &self.reach[unit])
    }
    /// Replaces the generic classes and interfaces named in `ty` by their copies.
    fn ty(&mut self, unit: usize, ty: &mut TypeSyntax) -> Result<(), String> {
        if ty.name.first().is_some_and(|name| name == UNIT) {
            return Ok(());
        }
        for argument in &mut ty.args {
            self.ty(unit, argument)?;
        }
        let Some(key) = self.place(unit, &ty.name) else {
            return Ok(());
        };
        if let Some(interface) = self.interfaces.get(&key) {
            if !self.reaches(key.0, &key.1, unit) && !interface.public {
                return Err(error(format!("private interface {}", interface.name)));
            }
            let mut interface = interface.clone();
            let (name, arguments) =
                self.bind(unit, &key.1, &interface.type_parameters, &ty.args)?;
            if self.is_new((key.0, name.clone(), None))? {
                self.remember(&key, &name, &interface.type_parameters, &arguments);
                interface.name.clone_from(&name);
                interface.type_parameters.clear();
                walk_interface(&mut interface, &mut |node| {
                    if let Node::Type(ty) = node {
                        substitute(ty, &arguments);
                    }
                    Ok(())
                })?;
                self.queue.push_back((key.0, Copy::Interface(interface)));
            }
            *ty = placed(key.0, name);
            return Ok(());
        }
        let Some(class) = self.classes.get(&key) else {
            return Ok(());
        };
        if !self.reaches(key.0, &key.1, unit) && !class.public {
            return Err(error(format!("private class {}", class.name)));
        }
        let mut class = class.clone();
        let (name, arguments) = self.bind(unit, &key.1, &class.type_parameters, &ty.args)?;
        if self.is_new((key.0, name.clone(), None))? {
            self.remember(&key, &name, &class.type_parameters, &arguments);
            class.name.clone_from(&name);
            class.type_parameters.clear();
            class.copy = true;
            for method in &mut class.methods {
                method.copy = true;
            }
            walk_class(&mut class, &mut |node| {
                if let Node::Type(ty) = node {
                    substitute(ty, &arguments);
                }
                Ok(())
            })?;
            self.queue.push_back((key.0, Copy::Class(class)));
        }
        *ty = placed(key.0, name);
        Ok(())
    }
    /// Turns `f<int>(...)` into a call of the copy of `f`.
    fn callee(&mut self, unit: usize, callee: &mut Expr, arity: usize) -> Result<(), String> {
        let mut written = None;
        if let Expr::Generic(target, arguments) = callee {
            written = Some(std::mem::take(arguments));
            let target = target.as_ref().clone();
            *callee = target;
        }
        let path = match callee {
            Expr::Name(name) => vec![name.clone()],
            Expr::Member(module, name) => match module.as_ref() {
                Expr::Name(module) => vec![module.clone(), name.clone()],
                _ if written.is_some() => return Err(error(GENERIC_METHOD)),
                _ => return Ok(()),
            },
            _ => return Ok(()),
        };
        let name = path.last().expect("a name");
        let function = self
            .place(unit, &path)
            .and_then(|(owner, name)| Some((owner, self.functions.get(&(owner, name, arity))?)));
        let Some((owner, function)) = function else {
            return match written {
                None => Ok(()),
                Some(_) if path.len() == 2 && !self.imports[unit].contains_key(&path[0]) => {
                    Err(error(GENERIC_METHOD))
                }
                Some(_) => Err(error(format!(
                    "E_GENERIC: no generic function {name} with {arity} parameters"
                ))),
            };
        };
        if !self.reaches(owner, name, unit) && !function.public {
            return Err(error("private imported function"));
        }
        let found = if written.is_none() {
            let site = self.site.clone();
            self.site.2 += 1;
            let Some(found) = self.answers.get(&site) else {
                self.templates
                    .sites
                    .push((site, (owner, name.clone(), arity)));
                let call = std::mem::replace(callee, Expr::Int(0));
                *callee = inference::open_callee(call, self.templates.sites.len() - 1);
                return Ok(());
            };
            Some(found.clone())
        } else {
            written
        };
        let mut arguments = found.unwrap_or_default();
        let mut function = function.clone();
        for ty in &mut arguments {
            self.ty(unit, ty)?;
        }
        let (copy, arguments) =
            self.bind(unit, &function.name, &function.type_parameters, &arguments)?;
        if self.is_new((owner, copy.clone(), Some(arity)))? {
            function.name.clone_from(&copy);
            function.type_parameters.clear();
            function.copy = true;
            walk_function(&mut function, &mut |node| {
                if let Node::Type(ty) = node {
                    substitute(ty, &arguments);
                }
                Ok(())
            })?;
            self.queue.push_back((owner, Copy::Function(function)));
        }
        if let Expr::Name(name) | Expr::Member(_, name) = callee {
            *name = copy;
        }
        Ok(())
    }
    fn remember(
        &mut self,
        generic: &(usize, String),
        copy: &str,
        parameters: &[TypeParameter],
        arguments: &HashMap<String, TypeSyntax>,
    ) {
        let given = parameters
            .iter()
            .map(|parameter| arguments[&parameter.name].clone())
            .collect();
        self.templates
            .origins
            .insert((generic.0, copy.to_owned()), (generic.clone(), given));
    }
    fn is_new(&mut self, key: (usize, String, Option<usize>)) -> Result<bool, String> {
        if self.made.contains(&key) {
            return Ok(false);
        }
        if self.made.len() == MAX_COPIES || key.1.len() > MAX_COPY_NAME {
            return Err(error(format!(
                "E_GENERIC_LIMIT: a program may use at most {MAX_COPIES} generic copies, each with a bounded name"
            )));
        }
        Ok(self.made.insert(key))
    }
    /// Resolves type arguments written in `unit`; returns the name of the copy.
    fn bind(
        &mut self,
        unit: usize,
        name: &str,
        parameters: &[TypeParameter],
        arguments: &[TypeSyntax],
    ) -> Result<(String, HashMap<String, TypeSyntax>), String> {
        if parameters.len() != arguments.len() {
            return Err(error(format!(
                "E_GENERIC: {name} takes {} type arguments, found {}",
                parameters.len(),
                arguments.len()
            )));
        }
        let arguments = arguments
            .iter()
            .map(|ty| self.resolved(unit, ty))
            .collect::<Result<Vec<_>, _>>()?;
        for (parameter, argument) in parameters.iter().zip(&arguments) {
            if parameter.equality {
                self.templates
                    .equalities
                    .push((name.to_owned(), argument.clone()));
            }
        }
        let shown: Vec<_> = arguments.iter().map(shown).collect();
        let name = format!("{name}<{}>", shown.join(", "));
        let names = parameters.iter().map(|parameter| parameter.name.clone());
        Ok((name, names.zip(arguments).collect()))
    }
    /// `ty` in a form that means the same in every unit.
    fn resolved(&self, unit: usize, ty: &TypeSyntax) -> Result<TypeSyntax, String> {
        if ty.lifetime.is_some() {
            return Err(error("E_LIFETIME: a type argument cannot be a loan"));
        }
        if ty.name.first().is_some_and(|name| name == UNIT) {
            return Ok(ty.clone());
        }
        if let [name] = ty.name.as_slice() {
            // Two spellings of one type must not make two copies.
            let name = match name.as_str() {
                "string" => "String",
                "boolean" => "bool",
                name => name,
            };
            if RESERVED.contains(&name) || name.starts_with('$') || primitive_type(name).is_some() {
                let args = ty.args.iter().map(|ty| self.resolved(unit, ty));
                return Ok(TypeSyntax {
                    name: vec![name.to_owned()],
                    args: args.collect::<Result<_, _>>()?,
                    lifetime: None,
                });
            }
        }
        let written = ty.name.join(".");
        let key = self
            .place(unit, &ty.name)
            .ok_or_else(|| error(format!("unknown type {written}")))?;
        if self.actors.contains(&key) {
            return Err(error("E_GENERIC: an actor cannot be a type argument yet"));
        }
        match self.types.get(&key) {
            Some(false) if key.0 != unit => Err(error(format!("private type {written}"))),
            Some(_) if ty.args.is_empty() => Ok(placed(key.0, key.1)),
            _ => Err(error(format!("unknown type {written}"))),
        }
    }
}
pub(super) const GENERIC_METHOD: &str = "E_GENERIC: generic methods are not supported yet";

pub(super) fn placed(unit: usize, name: String) -> TypeSyntax {
    TypeSyntax {
        name: vec![UNIT.into(), unit.to_string(), name],
        args: Vec::new(),
        lifetime: None,
    }
}
fn shown(ty: &TypeSyntax) -> String {
    let args: Vec<_> = ty.args.iter().map(shown).collect();
    match ty.name.as_slice() {
        [marker, unit, name] if marker == UNIT => format!("{name}@{unit}"),
        [name] if name == "$product" => format!("({})", args.join(", ")),
        [name] if name == "$union" => args.join(" | "),
        [name] if name == "$fnc" => format!("fnc({}) => {}", args[1..].join(", "), args[0]),
        name if args.is_empty() => name.join("."),
        name => format!("{}<{}>", name.join("."), args.join(", ")),
    }
}
fn substitute(ty: &mut TypeSyntax, arguments: &HashMap<String, TypeSyntax>) {
    if let ([name], true) = (ty.name.as_slice(), ty.args.is_empty())
        && let Some(argument) = arguments.get(name)
    {
        *ty = argument.clone();
        return;
    }
    for argument in &mut ty.args {
        substitute(argument, arguments);
    }
}
