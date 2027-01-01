//! Type arguments that a call leaves out (atto-spec generic-callables-v1,
//! "Binding and inference").
//!
//! Copies are made before any type is known, so such a call first becomes an
//! open site. The checker reads the arguments of every site it reaches, and the
//! program is then checked again with the answers in place of the sites. The
//! pass that is kept has only calls with type arguments, so a call means the
//! same whether they were written or not.
use super::*;
use generics::{TypeParameter, UNIT, placed};

/// The declaration a call is in, and its place among the open calls there.
pub(super) type Site = (usize, String, usize);
pub(super) type Answers = HashMap<Site, Vec<TypeSyntax>>;
/// A unit and the name of a declaration in it.
type Named = (usize, String);
/// A chain of calls that each wait for the one before needs one pass per link.
pub(super) const MAX_PASSES: usize = 64;

const OPEN: &str = "$infer";
/// The name of each type without parts, as a type argument spells it.
const SIMPLE: &[&str] = &[
    "int",
    "bool",
    "String",
    "Bytes",
    "NioListener",
    "NioConnection",
    "NioReader",
    "NioWriter",
    "HttpExchange",
    "HttpHandler",
    "HttpServer",
    "HttpRequest",
    "HttpResponse",
    "Error",
    "IoError",
    "RequestError",
    "ReplyError",
    "SelectCase",
    "SelectPlan",
    "SelectResult",
];

/// What the checker needs to know about the generic declarations.
#[derive(Default)]
pub(super) struct Templates {
    pub(super) functions: HashMap<(usize, String, usize), RawFunction>,
    /// The generic class or interface behind each copy, and its arguments.
    pub(super) origins: HashMap<Named, (Named, Vec<TypeSyntax>)>,
    pub(super) sites: Vec<(Site, (usize, String, usize))>,
    /// Arguments of `T: Eq` parameters, with the declaration that asks.
    pub(super) equalities: Vec<(String, TypeSyntax)>,
}

/// The callee of a call that waits for its type arguments.
pub(super) fn open_callee(callee: Expr, site: usize) -> Expr {
    let mark = TypeSyntax {
        name: vec![OPEN.into(), site.to_string()],
        args: Vec::new(),
        lifetime: None,
    };
    Expr::Generic(Box::new(callee), vec![mark])
}
pub(super) fn open_site(callee: &Expr) -> Option<(&Expr, usize)> {
    let Expr::Generic(callee, arguments) = callee else {
        return None;
    };
    match arguments.as_slice() {
        [mark] if mark.name.first().is_some_and(|name| name == OPEN) => {
            Some((callee, mark.name.get(1)?.parse().ok()?))
        }
        _ => None,
    }
}

/// The type parameters of one call and what its arguments say about them.
struct Known<'a> {
    owner: usize,
    parameters: &'a [TypeParameter],
    types: HashMap<&'a str, Ty>,
}
impl<'a> Known<'a> {
    fn parameter(&self, ty: &TypeSyntax) -> Option<&'a str> {
        match ty.name.as_slice() {
            [name] if ty.args.is_empty() => self
                .parameters
                .iter()
                .find(|parameter| parameter.name == *name)
                .map(|parameter| parameter.name.as_str()),
            _ => None,
        }
    }
}

impl Declarations {
    /// The head of a type with parts, and the parts in written order.
    fn parts(&self, ty: Ty) -> Option<(&'static str, Vec<Ty>)> {
        Some(match ty {
            Ty::Array(at) => ("Array", vec![self.array_types.borrow()[at]]),
            Ty::Option(at) => ("Option", vec![self.option_types.borrow()[at]]),
            Ty::Result(at) => {
                let (success, failure) = self.result_types.borrow()[at];
                ("Result", vec![success, failure])
            }
            Ty::Future(at) => ("Future", vec![self.future_types.borrow()[at]]),
            Ty::Channel(at) => ("Channel", vec![self.channel_types.borrow()[at]]),
            Ty::Shared(class) => ("Shared", vec![Ty::Class(class)]),
            Ty::Product(at) => {
                let (element, count) = self.product_types.borrow()[at];
                ("$product", vec![element; count])
            }
            Ty::Function(at) => ("$fnc", self.function_parts(at)),
            _ => return None,
        })
    }
    /// The place of a class, an interface or an enum.
    fn declared(&self, ty: Ty) -> Option<(usize, String)> {
        let named = |names: &HashMap<(usize, String), usize>, at| {
            names
                .iter()
                .find(|(_, index)| **index == at)
                .map(|(key, _)| key.clone())
        };
        match ty {
            Ty::Class(class) => {
                let class = &self.classes[class];
                let plain = class.store.is_none() && class.rows.is_none();
                plain.then(|| (class.unit, class.name.clone()))
            }
            Ty::Interface(interface) => named(&self.interface_names, interface),
            Ty::Enum(at) | Ty::Data(at) => named(&self.enum_names, at),
            _ => None,
        }
    }
    /// `ty` as a type argument. `None` for a type that has no written form.
    fn written(&self, ty: Ty) -> Option<TypeSyntax> {
        let (name, args) = match self.parts(ty) {
            Some((head, parts)) => (
                head,
                parts
                    .into_iter()
                    .map(|part| self.written(part))
                    .collect::<Option<_>>()?,
            ),
            None => match SIMPLE.iter().find(|name| primitive_type(name) == Some(ty)) {
                Some(name) => (*name, Vec::new()),
                None => return self.declared(ty).map(|(unit, name)| placed(unit, name)),
            },
        };
        Some(TypeSyntax {
            name: vec![name.to_owned()],
            args,
            lifetime: None,
        })
    }
    fn generic_named(&self, unit: usize, path: &[String]) -> Option<(usize, String)> {
        match path {
            [name] => Some((unit, name.clone())),
            [module, name] => Some((*self.units[unit].imports.get(module)?, name.clone())),
            _ => None,
        }
    }
    /// The arguments with which `ty` is a copy of `generic`, or implements one.
    fn arguments_of(&self, ty: Ty, generic: &(usize, String)) -> Option<Vec<Ty>> {
        let interfaces = (0..self.interfaces.len())
            .filter(|interface| self.is_interface(ty, *interface))
            .map(Ty::Interface);
        let mut found = std::iter::once(ty).chain(interfaces).filter_map(|ty| {
            let (origin, arguments) = self.templates.origins.get(&self.declared(ty)?)?;
            (origin == generic).then_some(arguments)
        });
        let arguments = found.next()?;
        // A class with `Read<int>` and `Read<String>` says nothing about `T`.
        if found.next().is_some() {
            return None;
        }
        arguments
            .iter()
            .map(|ty| self.resolve_type(0, ty).ok())
            .collect()
    }
    /// Reads the type parameters in `pattern` off the type of its argument. The
    /// first answer stays; the ordinary check reports an argument against it.
    fn learn(&self, known: &mut Known<'_>, pattern: &TypeSyntax, ty: Ty) {
        if let Some(name) = known.parameter(pattern) {
            let ty = match ty {
                Ty::Row(class) => Ty::Class(class),
                ty => ty,
            };
            if ty != Ty::Void {
                known.types.entry(name).or_insert(ty);
            }
            return;
        }
        if pattern.args.is_empty() {
            return;
        }
        let parts = match self.parts(ty) {
            Some((head, parts)) if pattern.name == [head] => Some(parts),
            _ => self
                .generic_named(known.owner, &pattern.name)
                .and_then(|generic| self.arguments_of(ty, &generic)),
        };
        let Some(parts) = parts.filter(|parts| parts.len() == pattern.args.len()) else {
            return;
        };
        for (pattern, part) in pattern.args.iter().zip(parts) {
            self.learn(known, pattern, part);
        }
    }
    /// `pattern` with the known type arguments in place, where all are known.
    fn close(&self, known: &Known<'_>, pattern: &TypeSyntax) -> Option<Ty> {
        let syntax = self.close_syntax(known, pattern)?;
        self.resolve_type(known.owner, &syntax).ok()
    }
    fn close_syntax(&self, known: &Known<'_>, pattern: &TypeSyntax) -> Option<TypeSyntax> {
        if let Some(name) = known.parameter(pattern) {
            return self.written(*known.types.get(name)?);
        }
        let args = pattern
            .args
            .iter()
            .map(|ty| self.close_syntax(known, ty))
            .collect::<Option<Vec<_>>>()?;
        let syntax = TypeSyntax {
            name: pattern.name.clone(),
            args,
            lifetime: None,
        };
        let generic = match pattern.name.first() {
            Some(name) if name != UNIT && !syntax.args.is_empty() => {
                self.generic_named(known.owner, &pattern.name)
            }
            _ => None,
        };
        let same = |given: &[TypeSyntax]| {
            given.len() == syntax.args.len()
                && given.iter().zip(&syntax.args).all(|(given, wanted)| {
                    matches!(
                        (self.resolve_type(0, given), self.resolve_type(known.owner, wanted)),
                        (Ok(given), Ok(wanted)) if given == wanted
                    )
                })
        };
        let copy = self
            .templates
            .origins
            .iter()
            .find(|(_, (origin, given))| Some(origin) == generic.as_ref() && same(given));
        Some(match copy {
            Some(((unit, name), _)) => placed(*unit, name.clone()),
            None => syntax,
        })
    }
    /// `T: Eq` takes the types that `eq` compares by value.
    pub(super) fn check_equalities(&self) -> Result<(), String> {
        for (name, ty) in &self.templates.equalities {
            let equal = ty.args.is_empty()
                && matches!(
                    self.resolve_type(0, ty)?,
                    Ty::Int | Ty::Bool | Ty::Text | Ty::Enum(_) | Ty::Data(_)
                );
            if !equal {
                return Err(error(format!(
                    "E_EQUALITY: {name} needs a type with equality, and {} has none",
                    ty.name.last().map_or("it", String::as_str)
                )));
            }
        }
        Ok(())
    }
}

impl Checker<'_> {
    /// Whether the name means something else here than the generic function.
    fn hides_function(&self, scope: &Scope, callee: &Expr, arity: usize) -> bool {
        let Expr::Name(name) = callee else {
            return false;
        };
        scope.contains_key(name)
            || self.signature.actor.is_some_and(|actor| {
                self.declarations.actors[actor]
                    .members
                    .iter()
                    .any(|(member, _)| member.name == *name && member.params.len() == arity)
            })
    }
    /// A call that waits for its type arguments. This pass is not kept, so the
    /// arguments are only read for their types.
    pub(super) fn open_call(
        &mut self,
        scope: &mut Scope,
        callee: &Expr,
        site: usize,
        args: &[Expr],
    ) -> Result<TypedValue, String> {
        if self.hides_function(scope, callee, args.len()) {
            return self.call(scope, callee, args, false);
        }
        let declarations = self.declarations;
        let (site, key) = &declarations.templates.sites[site];
        let function = &declarations.templates.functions[key];
        let mut known = Known {
            owner: key.0,
            parameters: &function.type_parameters,
            types: HashMap::new(),
        };
        let mut problem = None;
        let mut functions = Vec::new();
        for (position, arg) in args.iter().enumerate() {
            let (parameter, arg) = match arg {
                Expr::NamedArg(label, value) => (
                    function
                        .params
                        .iter()
                        .find(|parameter| parameter.name == *label)
                        .ok_or_else(|| error(format!("unknown named argument {label}")))?,
                    value.as_ref(),
                ),
                arg => (&function.params[position], arg),
            };
            let arg = bare(arg);
            // A lambda takes its parameter types from the other arguments.
            if function::is_function(&parameter.ty) && self.function_literal(scope, arg) {
                functions.push((&parameter.ty, arg));
                continue;
            }
            match self.expression(scope, arg) {
                Ok(value) => declarations.learn(&mut known, &parameter.ty, value.ty),
                Err(message) => problem = problem.or(Some(message)),
            }
        }
        for (pattern, arg) in functions {
            let params = pattern.args[1..]
                .iter()
                .map(|ty| declarations.close(&known, ty))
                .collect::<Option<Vec<_>>>();
            let result = declarations.close(&known, &pattern.args[0]);
            match self.literal_type(scope, arg, pattern.args.len() - 1, params, result) {
                Ok(Some(ty)) => declarations.learn(&mut known, pattern, ty),
                Ok(None) => {}
                Err(message) => problem = problem.or(Some(message)),
            }
        }
        let mut answer = Vec::new();
        for parameter in &function.type_parameters {
            let ty = known
                .types
                .get(parameter.name.as_str())
                .and_then(|ty| declarations.written(*ty))
                .ok_or_else(|| {
                    let reason = problem
                        .as_ref()
                        .map_or(String::new(), |message| format!(" ({message})"));
                    error(format!(
                        "E_GENERIC: write the type arguments of {}; {} does not follow from the arguments{reason}",
                        key.1, parameter.name
                    ))
                })?;
            answer.push(ty);
        }
        declarations.found.borrow_mut().insert(site.clone(), answer);
        // Going on finds the other open calls of this body in the same pass.
        let ty = declarations
            .close(&known, &function.result)
            .ok_or_else(|| error(format!("the result of {} has no copy yet", key.1)))?;
        Ok(if ty.owner() {
            TypedValue::owned(ty, Value::Int(0))
        } else {
            TypedValue::plain(ty, Value::Int(0))
        })
    }
}
/// The argument without the words that lend, move or copy it.
fn bare(mut arg: &Expr) -> &Expr {
    while let Expr::Prefix(op, inner) = arg
        && matches!(
            op.as_str(),
            "borrow!" | "borrow! mut" | "mut" | "take!" | "copy!"
        )
    {
        arg = inner;
    }
    arg
}
