//! Random programs about enums with fields and `Option`s and `Result`s in each other, and what they must answer.
//!
//! Every function returns such a value, and the reply is a number that depends on every part of it.
use super::random_programs::Random;
use std::fmt::Write;

#[derive(Clone, PartialEq)]
enum Ty {
    Int,
    Bool,
    Enum(usize),
    Option(Box<Ty>),
}

/// The fields of each variant.
type Enum = Vec<Vec<Ty>>;

#[derive(Clone, PartialEq, Debug)]
enum Data {
    Int(i64),
    Bool(bool),
    /// The case and its content. `None` is 0 and `Some` is 1.
    Case(usize, Vec<Data>),
}

enum Value {
    Int(i64),
    Bool(bool),
    Variable(usize),
    Field(String),
    Variant(usize, usize, Vec<Value>),
    None,
    Some(Box<Value>),
    Call(usize, Vec<Value>),
    UnwrapOr(Box<Value>, Box<Value>),
    Unwrap(Box<Value>),
    IsSome(Box<Value>),
    Choose(Box<Value>, Box<Value>, Box<Value>),
    Add(Box<Value>, Box<Value>),
    /// Throws if the second is 0.
    Divide(Box<Value>, Box<Value>),
    Same(bool, Box<Value>, Box<Value>),
    Less(Box<Value>, Box<Value>),
}

enum Statement {
    Declare(usize, Ty, Value),
    Assign(usize, Value),
    If(Value, Vec<Statement>, Vec<Statement>),
    /// An enum: which variants have an arm of their own, and what the others do.
    Match(usize, Value, Vec<(usize, Vec<Statement>)>, Option<Vec<Statement>>),
    /// The variable, the value, and the arms with and without it.
    Open(usize, Value, Vec<Statement>, Vec<Statement>),
    /// The same with what `trap!` gives.
    Trap(usize, Value, Vec<Statement>, Vec<Statement>),
    Repeat(usize, i64, Vec<Statement>),
    Try(Vec<Statement>, Vec<Statement>),
    Finally(Vec<Statement>, Vec<Statement>),
    Throw,
    Return(Value),
}

struct Function {
    parameters: Vec<Ty>,
    result: Ty,
    body: Vec<Statement>,
    variables: usize,
}

pub struct Program {
    enums: Vec<Enum>,
    functions: Vec<Function>,
}

struct Scope<'a> {
    random: &'a mut Random,
    enums: &'a [Enum],
    functions: &'a [Function],
    variables: usize,
    /// Number, type, and whether it may change.
    visible: Vec<(usize, Ty, bool)>,
    /// The fields that an arm has bound, by variant.
    fields: Vec<(usize, usize)>,
    result: Ty,
    loops: usize,
    /// Inside a `finally`, which cannot return.
    cleanup: bool,
    /// What belongs behind the statement just made.
    next: Vec<Statement>,
}

fn field(id: usize, variant: usize, at: usize) -> String {
    format!("p{id}_{variant}_{at}")
}

fn any_type(random: &mut Random, enums: usize, depth: usize) -> Ty {
    match random.below(8) {
        0 => Ty::Int,
        1 => Ty::Bool,
        2..=4 if depth > 0 => Ty::Option(Box::new(any_type(random, enums, depth - 1))),
        _ => Ty::Enum(random.below(enums)),
    }
}

/// Whether nothing can follow the statement.
fn leaves(statement: &Statement) -> bool {
    let ends = |code: &[Statement]| code.last().is_some_and(leaves);
    match statement {
        Statement::Throw | Statement::Return(_) => true,
        Statement::If(_, yes, no) | Statement::Open(_, _, yes, no) | Statement::Trap(_, _, yes, no) | Statement::Try(yes, no) => {
            ends(yes) && ends(no)
        }
        Statement::Match(_, _, arms, other) => arms.iter().all(|(_, arm)| ends(arm)) && other.as_ref().is_none_or(|other| ends(other)),
        Statement::Finally(body, cleanup) => ends(body) || ends(cleanup),
        _ => false,
    }
}

impl Scope<'_> {
    /// A name for it, unless only the name itself may hold the value.
    fn another(&mut self, ty: &Ty) -> Option<Value> {
        if matches!(ty, Ty::Option(_)) { None } else { self.known(ty) }
    }

    fn known(&mut self, ty: &Ty) -> Option<Value> {
        let mut known: Vec<Value> = (self.visible.iter())
            .filter(|(_, known, _)| known == ty)
            .map(|(index, ..)| Value::Variable(*index))
            .collect();
        for (id, variant) in &self.fields {
            let fields = self.enums[*id][*variant].iter().enumerate();
            known.extend(
                fields
                    .filter(|(_, known)| *known == ty)
                    .map(|(at, _)| Value::Field(field(*id, *variant, at))),
            );
        }
        (!known.is_empty()).then(|| known.swap_remove(self.random.below(known.len())))
    }

    fn call(&mut self, ty: &Ty, depth: usize) -> Option<Value> {
        let fitting: Vec<usize> = (0..self.functions.len())
            .filter(|index| self.functions[*index].result == *ty)
            .collect();
        if fitting.is_empty() {
            return None;
        }
        let index = fitting[self.random.below(fitting.len())];
        let functions = self.functions;
        let arguments = (functions[index].parameters.iter())
            .map(|ty| match (self.random.below(2), self.known(ty)) {
                (0, Some(known)) => known,
                _ => self.value(ty, depth),
            })
            .collect();
        Some(Value::Call(index, arguments))
    }

    /// A value whose type is clear without its surroundings.
    fn clear(&mut self, ty: &Ty, depth: usize) -> Option<Value> {
        let call = if depth > 0 && self.random.one_in(2) {
            self.call(ty, depth - 1)
        } else {
            None
        };
        call.or_else(|| self.known(ty))
    }

    /// One that cannot fail and calls nothing.
    fn plain(&mut self, ty: &Ty, depth: usize) -> Value {
        if let (true, Some(known)) = (self.random.one_in(2), self.another(ty)) {
            return known;
        }
        self.made(ty, depth, Self::plain)
    }

    /// One that throws quite often.
    fn doubtful(&mut self, ty: &Ty, depth: usize) -> Value {
        match ty {
            Ty::Int => {
                let by = self.random.below(3) as i64;
                Value::Divide(Box::new(self.plain(ty, depth)), Box::new(Value::Int(by)))
            }
            _ => self.made(ty, depth, Self::doubtful),
        }
    }

    fn made(&mut self, ty: &Ty, depth: usize, part: fn(&mut Self, &Ty, usize) -> Value) -> Value {
        match ty {
            Ty::Int => Value::Int(self.random.below(9) as i64),
            Ty::Bool => Value::Bool(self.random.one_in(2)),
            Ty::Option(_) if self.random.one_in(4) => Value::None,
            Ty::Option(content) => Value::Some(Box::new(part(self, content, depth.saturating_sub(1)))),
            Ty::Enum(id) => {
                let variant = self.random.below(self.enums[*id].len());
                let fields = &self.enums[*id][variant];
                let fields = fields.iter().map(|ty| part(self, ty, depth.saturating_sub(1))).collect();
                Value::Variant(*id, variant, fields)
            }
        }
    }

    fn value(&mut self, ty: &Ty, depth: usize) -> Value {
        if depth == 0 {
            return self.plain(ty, 0);
        }
        let d = depth - 1;
        let option = Ty::Option(Box::new(ty.clone()));
        let found = match self.random.below(10) {
            0 | 1 => self.call(ty, d),
            2 if !matches!(ty, Ty::Option(_)) => self
                .clear(&option, d)
                .map(|sum| Value::UnwrapOr(Box::new(sum), Box::new(self.value(ty, d)))),
            3 if !matches!(ty, Ty::Option(_)) && self.random.one_in(4) => self.clear(&option, d).map(|sum| Value::Unwrap(Box::new(sum))),
            4 => {
                let condition = Box::new(self.condition());
                Some(Value::Choose(condition, Box::new(self.plain(ty, d)), Box::new(self.plain(ty, d))))
            }
            5 | 6 => self.another(ty),
            7 | 8 if *ty == Ty::Int => {
                let (left, right) = (Box::new(self.value(ty, d)), Box::new(self.value(ty, d)));
                Some(if self.random.one_in(4) {
                    Value::Divide(left, right)
                } else {
                    Value::Add(left, right)
                })
            }
            7 | 8 if *ty == Ty::Bool => Some(self.condition()),
            _ => None,
        };
        found.unwrap_or_else(|| self.made(ty, depth, Self::value))
    }

    /// One that a conditional value can use too.
    fn condition(&mut self) -> Value {
        let id = self.random.below(self.enums.len());
        let content = any_type(self.random, self.enums.len(), 1);
        match (self.random.below(4), self.known(&Ty::Enum(id))) {
            (0 | 1, Some(known)) => Value::Same(self.random.one_in(2), Box::new(known), Box::new(self.plain(&Ty::Enum(id), 1))),
            (2, _) => match self.known(&Ty::Option(Box::new(content))) {
                Some(known) => Value::IsSome(Box::new(known)),
                None => self.condition(),
            },
            _ => Value::Less(Box::new(self.plain(&Ty::Int, 0)), Box::new(self.plain(&Ty::Int, 0))),
        }
    }

    fn declare(&mut self, ty: &Ty, changes: bool) -> usize {
        self.visible.push((self.variables, ty.clone(), changes));
        self.variables += 1;
        self.variables - 1
    }

    fn block(&mut self, depth: usize) -> Vec<Statement> {
        let outer = self.visible.len();
        let mut code = Vec::new();
        for _ in 0..1 + self.random.below(3) {
            let statement = self.statement(depth);
            code.push(statement);
            code.append(&mut self.next);
            if code.last().is_some_and(leaves) {
                break;
            }
        }
        self.visible.truncate(outer);
        code
    }

    /// The variables of such a type that may be set.
    fn changing(&self, fits: impl Fn(&Ty) -> bool) -> Vec<usize> {
        let fitting = self
            .visible
            .iter()
            .filter(|(_, ty, changes)| *changes && !matches!(ty, Ty::Option(_)) && fits(ty));
        fitting.map(|(index, ..)| *index).collect()
    }

    fn arms(&mut self, content: &Ty, depth: usize) -> (usize, Vec<Statement>, Vec<Statement>) {
        let outer = self.visible.len();
        let variable = self.declare(content, false);
        let with = self.block(depth);
        self.visible.truncate(outer);
        (variable, with, self.block(depth))
    }

    fn statement(&mut self, depth: usize) -> Statement {
        let ty = any_type(self.random, self.enums.len(), 2);
        let id = self.random.below(self.enums.len());
        let deeper = depth.saturating_sub(1);
        match self.random.below(16) {
            0..=2 => {
                // Often another name for what may change later.
                let changing = self.changing(|known| *known == ty);
                let value = match changing.first() {
                    Some(index) if self.random.one_in(2) => {
                        // Another name for the value, which has to stay when the first one changes.
                        let other = self.made(&ty, 1, Self::plain);
                        self.next.push(Statement::Assign(*index, other));
                        Value::Variable(*index)
                    }
                    _ => self.value(&ty, 2),
                };
                Statement::Declare(self.declare(&ty, true), ty, value)
            }
            3..=5 => {
                let changing: Vec<_> = self
                    .visible
                    .iter()
                    .filter(|(_, ty, changes)| *changes && !matches!(ty, Ty::Option(_)))
                    .cloned()
                    .collect();
                if changing.is_empty() {
                    return self.statement(depth);
                }
                let (index, ty, _) = &changing[self.random.below(changing.len())];
                match self.value(ty, 2) {
                    // A variable cannot be set from itself.
                    Value::Variable(same) if same == *index => self.statement(depth),
                    value => Statement::Assign(*index, value),
                }
            }
            6 if depth > 0 && self.random.one_in(2) => {
                // Opens the value that the condition asks for, where it is there and where it is not.
                let content = Ty::Enum(id);
                let Some(Value::Variable(sum)) = self.known(&Ty::Option(Box::new(content.clone()))) else {
                    return self.statement(depth);
                };
                let mut arm = || {
                    let outer = self.visible.len();
                    let opened = Value::Unwrap(Box::new(Value::Variable(sum)));
                    let mut code = vec![Statement::Declare(self.declare(&content, true), content.clone(), opened)];
                    code.extend(self.block(deeper));
                    self.visible.truncate(outer);
                    code
                };
                let (with, without) = (arm(), arm());
                Statement::If(Value::IsSome(Box::new(Value::Variable(sum))), with, without)
            }
            6 if depth > 0 => Statement::If(self.condition(), self.block(deeper), self.block(deeper)),
            7..=9 if depth > 0 => {
                let Some(value) = self.clear(&Ty::Enum(id), 2) else {
                    return self.statement(depth);
                };
                // A field keeps its name, so an arm inside the same arm could not tell them apart.
                let open: Vec<usize> = (0..self.enums[id].len())
                    .filter(|variant| !self.fields.contains(&(id, *variant)))
                    .collect();
                let all = open.len() == self.enums[id].len() && self.random.one_in(2);
                let mut arms = Vec::new();
                for variant in open {
                    if all || self.random.one_in(2) {
                        self.fields.push((id, variant));
                        arms.push((variant, self.block(deeper)));
                        self.fields.pop();
                    }
                }
                let other = (arms.len() < self.enums[id].len()).then(|| self.block(deeper));
                if arms.is_empty() {
                    return self.statement(depth);
                }
                Statement::Match(id, value, arms, other)
            }
            10 | 11 if depth > 0 => {
                let Some(value) = self.clear(&Ty::Option(Box::new(ty.clone())), 2) else {
                    return self.statement(depth);
                };
                let (variable, with, without) = self.arms(&ty, deeper);
                Statement::Open(variable, value, with, without)
            }
            12 if depth > 0 => {
                let Some(value) = self.call(&ty, 1) else {
                    return self.statement(depth);
                };
                // It takes an `Option` apart as well.
                let content = if let Ty::Option(content) = ty { *content } else { ty };
                let (variable, with, without) = self.arms(&content, deeper);
                Statement::Trap(variable, value, with, without)
            }
            13 if depth > 0 && self.loops == 0 => {
                self.loops += 1;
                let counter = self.declare(&Ty::Int, false);
                let body = self.block(deeper);
                self.loops -= 1;
                self.visible.pop();
                Statement::Repeat(counter, self.random.below(4) as i64, body)
            }
            14 if depth > 0 && self.random.one_in(3) => {
                let body = self.block(deeper);
                let outer = std::mem::replace(&mut self.cleanup, true);
                let after = self.block(deeper);
                self.cleanup = outer;
                Statement::Finally(body, after)
            }
            14 if depth > 0 => {
                // Often an error while only a part of the new value is known.
                let changing = self.changing(|known| *known == Ty::Enum(id));
                if !changing.is_empty() && self.random.one_in(2) {
                    let index = changing[self.random.below(changing.len())];
                    let value = self.made(&Ty::Enum(id), 2, Self::doubtful);
                    let catch = if self.result == Ty::Enum(id) && !self.cleanup {
                        vec![Statement::Return(Value::Variable(index))]
                    } else {
                        self.block(deeper)
                    };
                    return Statement::Try(vec![Statement::Assign(index, value)], catch);
                }
                let mut body = self.block(deeper);
                if !body.last().is_some_and(leaves) && self.random.one_in(2) {
                    body.push(Statement::Throw);
                }
                Statement::Try(body, self.block(deeper))
            }
            15 if self.random.one_in(3) => Statement::Throw,
            15 if !self.cleanup => {
                let result = self.result.clone();
                Statement::Return(self.value(&result, 2))
            }
            _ => self.statement(depth),
        }
    }
}

pub fn program(random: &mut Random) -> Program {
    let mut enums: Vec<Enum> = Vec::new();
    for at in 0..1 + random.below(3) {
        let fields = |random: &mut Random| {
            let one = |random: &mut Random| match random.below(5) {
                0 | 1 => Ty::Int,
                2 => Ty::Bool,
                _ if at > 0 => Ty::Enum(random.below(at)),
                _ => Ty::Int,
            };
            (0..random.below(3)).map(|_| one(random)).collect()
        };
        enums.push((0..2 + random.below(2)).map(|_| fields(random)).collect());
    }
    let mut functions: Vec<Function> = Vec::new();
    let count = 2 + random.below(3);
    for at in 0..count {
        let mut parameters: Vec<Ty> = (0..random.below(3)).map(|_| any_type(random, enums.len(), 2)).collect();
        // The actor calls the last one with the message.
        if at + 1 == count {
            parameters = vec![Ty::Int];
        }
        let result = any_type(random, enums.len(), 2);
        let mut scope = Scope {
            random,
            enums: &enums,
            functions: &functions,
            variables: 0,
            visible: Vec::new(),
            fields: Vec::new(),
            result: result.clone(),
            loops: 0,
            cleanup: false,
            next: Vec::new(),
        };
        for ty in &parameters {
            scope.declare(ty, false);
        }
        let mut body = Vec::new();
        for _ in 0..1 + scope.random.below(4) {
            let statement = scope.statement(2);
            if !leaves(&statement) {
                body.push(statement);
            }
            body.append(&mut scope.next);
        }
        let end = match (scope.random.one_in(2), scope.another(&result)) {
            (true, Some(_)) if !scope.changing(|ty| *ty == result).is_empty() => {
                Value::Variable(*scope.changing(|ty| *ty == result).last().expect("one"))
            }
            _ => scope.value(&result, 2),
        };
        body.push(Statement::Return(end));
        let variables = scope.variables;
        functions.push(Function {
            parameters,
            result,
            body,
            variables,
        });
    }
    Program { enums, functions }
}

// The source text.

fn name(ty: &Ty) -> String {
    match ty {
        Ty::Int => "int".into(),
        Ty::Bool => "bool".into(),
        Ty::Enum(id) => format!("E{id}"),
        Ty::Option(content) => format!("Option<{}>", name(content)),
    }
}

fn text(value: &Value) -> String {
    let list = |values: &[Value]| values.iter().map(text).collect::<Vec<_>>().join(", ");
    match value {
        Value::Int(number) => number.to_string(),
        Value::Bool(truth) => truth.to_string(),
        Value::Variable(index) => format!("v{index}"),
        Value::Field(name) => name.clone(),
        Value::Variant(id, variant, fields) if fields.is_empty() => format!("E{id}.V{variant}"),
        Value::Variant(id, variant, fields) => {
            // Not in the order of the declaration.
            let parts = fields
                .iter()
                .enumerate()
                .rev()
                .map(|(at, value)| format!("{}: {}", field(*id, *variant, at), text(value)));
            format!("E{id}.V{variant} {{ {} }}", parts.collect::<Vec<_>>().join(", "))
        }
        Value::None => "None".into(),
        Value::Some(content) => format!("Some({})", text(content)),
        Value::Call(function, arguments) => format!("g{function}({})", list(arguments)),
        Value::UnwrapOr(sum, other) => format!("{}.unwrap_or({})", text(sum), text(other)),
        Value::Unwrap(sum) => format!("{}.unwrap()", text(sum)),
        Value::IsSome(sum) => format!("{}.is_some()", text(sum)),
        Value::Choose(condition, yes, no) => format!("(if {} then {} else {} fi)", text(condition), text(yes), text(no)),
        Value::Add(left, right) => format!("({} + {})", text(left), text(right)),
        Value::Divide(left, right) => format!("Integer.div_trunc({}, {})", text(left), text(right)),
        Value::Same(same, left, right) => format!("({} {} {})", text(left), if *same { "==" } else { "!=" }, text(right)),
        Value::Less(left, right) => format!("({} < {})", text(left), text(right)),
    }
}

impl Program {
    fn block(&self, code: &[Statement], depth: usize, out: &mut String) {
        for statement in code {
            self.statement(statement, depth, out);
        }
    }

    fn pattern(&self, id: usize, variant: usize) -> String {
        let fields: Vec<String> = (0..self.enums[id][variant].len()).map(|at| field(id, variant, at)).collect();
        if fields.is_empty() {
            format!("V{variant}")
        } else {
            format!("V{variant} {{ {} }}", fields.join(", "))
        }
    }

    fn statement(&self, statement: &Statement, depth: usize, out: &mut String) {
        let pad = "  ".repeat(depth);
        let mut two = |before: String, first: &[Statement], between: &str, second: &[Statement], after: &str| {
            let _ = writeln!(out, "{pad}{before}");
            self.block(first, depth + 1, out);
            let _ = writeln!(out, "{pad}{between}");
            self.block(second, depth + 1, out);
            let _ = writeln!(out, "{pad}{after}");
        };
        match statement {
            Statement::If(condition, yes, no) => two(format!("if {} {{", text(condition)), yes, "} else {", no, "}"),
            Statement::Open(variable, value, with, without) => {
                let before = format!("do match {} over on Some(v{variable}) -> {{", text(value));
                two(before, with, "} on None -> {", without, "} end")
            }
            Statement::Trap(variable, value, with, without) => {
                let before = format!("do match (trap! {}) over on Ok(v{variable}) -> {{", text(value));
                two(before, with, "} on Err(_) -> {", without, "} end")
            }
            Statement::Try(body, catch) => two("try {".into(), body, &format!("}} catch (e{depth}) {{"), catch, "}"),
            Statement::Finally(body, after) => two("try {".into(), body, "} finally {", after, "}"),
            Statement::Declare(index, ty, value) => {
                let _ = writeln!(out, "{pad}let {} v{index} = {};", name(ty), text(value));
            }
            Statement::Assign(index, value) => {
                let _ = writeln!(out, "{pad}set v{index} <- {};", text(value));
            }
            Statement::Match(id, value, arms, other) => {
                let _ = writeln!(out, "{pad}do match {} over", text(value));
                for (variant, arm) in arms {
                    let _ = writeln!(out, "{pad}  on {} -> {{", self.pattern(*id, *variant));
                    self.block(arm, depth + 2, out);
                    let _ = writeln!(out, "{pad}  }}");
                }
                if let Some(other) = other {
                    let _ = writeln!(out, "{pad}  on _ -> {{");
                    self.block(other, depth + 2, out);
                    let _ = writeln!(out, "{pad}  }}");
                }
                let _ = writeln!(out, "{pad}end");
            }
            Statement::Repeat(index, rounds, body) => {
                let _ = writeln!(out, "{pad}for (let int v{index} = 0; v{index} < {rounds}; v{index}++) {{");
                self.block(body, depth + 1, out);
                let _ = writeln!(out, "{pad}}}");
            }
            Statement::Throw => *out += &format!("{pad}throw! new Error(\"no\");\n"),
            Statement::Return(value) => {
                let _ = writeln!(out, "{pad}return {};", text(value));
            }
        }
    }

    /// A function that makes a number of a value of this type, after those it needs. `known` has the names so far.
    fn number(&self, ty: &Ty, known: &mut Vec<String>, out: &mut String) -> String {
        let own = format!("n_{}", name(ty).replace(['<', '>'], "_"));
        if matches!(ty, Ty::Int | Ty::Bool) || known.contains(&own) {
            return own;
        }
        let mut arms = String::new();
        let mut sum = |ordinal: usize, parts: Vec<(String, &Ty)>, out: &mut String| {
            let mut total = (ordinal + 1).to_string();
            for (at, (part, ty)) in parts.iter().enumerate() {
                let part = match ty {
                    Ty::Int => part.clone(),
                    Ty::Bool => format!("(if {part} then 1 else 0 fi)"),
                    ty => format!("{}({part})", self.number(ty, known, out)),
                };
                total = format!("{total} + {} * Integer.mod({part}, 10007)", 7 * at + 5);
            }
            total
        };
        match ty {
            Ty::Enum(id) => {
                for (variant, fields) in self.enums[*id].iter().enumerate() {
                    let parts = fields.iter().enumerate().map(|(at, ty)| (field(*id, variant, at), ty)).collect();
                    let sum = sum(variant, parts, out);
                    let _ = writeln!(arms, "    on {} -> {{ return {sum}; }}", self.pattern(*id, variant));
                }
            }
            Ty::Option(content) => {
                let sum = sum(1, vec![("x".into(), content)], out);
                let _ = writeln!(arms, "    on Some(x) -> {{ return {sum}; }}\n    on None -> {{ return 1; }}");
            }
            _ => unreachable!(),
        }
        let _ = writeln!(out, "fnc {own}({} v): int {{\n  do match v over\n{arms}  end\n}}", name(ty));
        known.push(own.clone());
        own
    }

    pub fn source(&self) -> String {
        let mut out = String::new();
        for (id, variants) in self.enums.iter().enumerate() {
            let variants: Vec<String> = (variants.iter().enumerate())
                .map(|(variant, fields)| {
                    let fields: Vec<String> = (fields.iter().enumerate())
                        .map(|(at, ty)| format!("{}: {}", field(id, variant, at), name(ty)))
                        .collect();
                    if fields.is_empty() {
                        format!("V{variant}")
                    } else {
                        format!("V{variant} {{ {} }}", fields.join(", "))
                    }
                })
                .collect();
            let _ = writeln!(out, "define enum E{id} {{ {} }}", variants.join(", "));
        }
        out += "define class N implements UnaryRequest<R> as\n  pub val int n;\nend\ndefine class R as\n  pub val int r;\nend\n";
        for (at, function) in self.functions.iter().enumerate() {
            let parameters = function.parameters.iter().enumerate();
            let parameters: Vec<String> = parameters.map(|(index, ty)| format!("{} v{index}", name(ty))).collect();
            let _ = writeln!(out, "fnc g{at}({}): {} {{", parameters.join(", "), name(&function.result));
            self.block(&function.body, 1, &mut out);
            out += "}\n";
        }
        let last = self.functions.len() - 1;
        let result = &self.functions[last].result;
        let number = self.number(result, &mut Vec::new(), &mut out);
        let answer = match result {
            Ty::Int => "answer".into(),
            Ty::Bool => "(if answer then 1 else 0 fi)".into(),
            _ => format!("{number}(answer)"),
        };
        out += "define serial actor A receives N sends R as\n  state { let int f = 0; }\n";
        out += &format!(
            "  receive(ActorMail<N> mail): void {{\n    val {} answer = g{last}(mail.value.n);\n    mail.respond_with(new R({answer})).unwrap();\n    return;\n  }}\n",
            name(result)
        );
        out + "end\npub fnc main(): int { return 0; }\n"
    }

    /// The reply, or nothing if the turn fails.
    pub fn turn(&self, message: i64) -> Option<i64> {
        let result = self.call(self.functions.len() - 1, vec![Data::Int(message)]).ok()?;
        Some(number(&result, true))
    }

    fn call(&self, index: usize, mut arguments: Vec<Data>) -> Result<Data, Failure> {
        let function = &self.functions[index];
        arguments.resize(function.variables, Data::Int(0));
        let mut run = Run {
            program: self,
            variables: arguments,
            fields: Vec::new(),
        };
        run.block(&function.body).map(|returned| returned.expect("a return"))
    }
}

// What the program means.

/// The number that the functions above make.
fn number(data: &Data, whole: bool) -> i64 {
    match data {
        Data::Int(number) if whole => *number,
        Data::Int(number) => number.rem_euclid(10007),
        Data::Bool(truth) => i64::from(*truth),
        Data::Case(case, parts) => {
            let parts = parts.iter().enumerate();
            let all = *case as i64 + 1 + parts.map(|(at, part)| (7 * at as i64 + 5) * number(part, false)).sum::<i64>();
            if whole { all } else { all.rem_euclid(10007) }
        }
    }
}

/// Why there is no value or no next statement.
#[derive(PartialEq)]
enum Failure {
    Thrown,
    /// Nothing catches it: the turn ends.
    Fatal,
}

struct Run<'a> {
    program: &'a Program,
    variables: Vec<Data>,
    fields: Vec<(String, Data)>,
}

impl Run<'_> {
    fn truth(&mut self, value: &Value) -> Result<bool, Failure> {
        Ok(self.value(value)? == Data::Bool(true))
    }

    fn int(&mut self, value: &Value) -> Result<i64, Failure> {
        match self.value(value)? {
            Data::Int(number) => Ok(number),
            other => unreachable!("{other:?}"),
        }
    }

    fn content(&mut self, value: &Value) -> Result<Option<Data>, Failure> {
        match self.value(value)? {
            Data::Case(_, mut content) => Ok(content.pop()),
            other => unreachable!("{other:?}"),
        }
    }

    fn value(&mut self, value: &Value) -> Result<Data, Failure> {
        Ok(match value {
            Value::Int(number) => Data::Int(*number),
            Value::Bool(truth) => Data::Bool(*truth),
            Value::Variable(index) => self.variables[*index].clone(),
            Value::Field(name) => self
                .fields
                .iter()
                .rev()
                .find(|(known, _)| known == name)
                .expect("a field")
                .1
                .clone(),
            Value::Variant(_, variant, fields) => {
                // As they are written.
                let mut found = fields.iter().rev().map(|field| self.value(field)).collect::<Result<Vec<_>, _>>()?;
                found.reverse();
                Data::Case(*variant, found)
            }
            Value::None => Data::Case(0, vec![]),
            Value::Some(content) => Data::Case(1, vec![self.value(content)?]),
            Value::Call(function, arguments) => {
                let arguments = arguments.iter().map(|argument| self.value(argument)).collect::<Result<_, _>>()?;
                self.program.call(*function, arguments)?
            }
            Value::UnwrapOr(sum, other) => {
                let found = self.content(sum)?;
                let other = self.value(other)?;
                found.unwrap_or(other)
            }
            Value::Unwrap(sum) => self.content(sum)?.ok_or(Failure::Thrown)?,
            Value::IsSome(sum) => Data::Bool(self.content(sum)?.is_some()),
            Value::Choose(condition, yes, no) => {
                let chosen = if self.truth(condition)? { yes } else { no };
                self.value(chosen)?
            }
            Value::Add(left, right) => {
                let (x, y) = (self.int(left)?, self.int(right)?);
                Data::Int(x.checked_add(y).ok_or(Failure::Thrown)?)
            }
            Value::Divide(left, right) => {
                let (x, y) = (self.int(left)?, self.int(right)?);
                Data::Int(x.checked_div(y).ok_or(Failure::Thrown)?)
            }
            Value::Same(same, left, right) => {
                let (x, y) = (self.value(left)?, self.value(right)?);
                Data::Bool((x == y) == *same)
            }
            Value::Less(left, right) => {
                let (x, y) = (self.int(left)?, self.int(right)?);
                Data::Bool(x < y)
            }
        })
    }

    /// What is returned, if the statements got to a `return`.
    fn block(&mut self, code: &[Statement]) -> Result<Option<Data>, Failure> {
        for statement in code {
            if let Some(returned) = self.statement(statement)? {
                return Ok(Some(returned));
            }
        }
        Ok(None)
    }

    fn arms(&mut self, variable: usize, found: Option<Data>, with: &[Statement], without: &[Statement]) -> Result<Option<Data>, Failure> {
        match found {
            Some(content) => {
                self.variables[variable] = content;
                self.block(with)
            }
            None => self.block(without),
        }
    }

    fn statement(&mut self, statement: &Statement) -> Result<Option<Data>, Failure> {
        match statement {
            Statement::Declare(index, _, value) | Statement::Assign(index, value) => {
                self.variables[*index] = self.value(value)?;
            }
            Statement::If(condition, yes, no) => {
                let chosen = if self.truth(condition)? { yes } else { no };
                return self.block(chosen);
            }
            Statement::Match(id, value, arms, other) => {
                let Data::Case(variant, parts) = self.value(value)? else {
                    unreachable!()
                };
                let Some((_, arm)) = arms.iter().find(|(known, _)| *known == variant) else {
                    return self.block(other.as_ref().expect("another arm"));
                };
                let outer = self.fields.len();
                let names = (0..parts.len()).map(|at| field(*id, variant, at));
                self.fields.extend(names.zip(parts));
                let end = self.block(arm);
                self.fields.truncate(outer);
                return end;
            }
            Statement::Open(variable, value, with, without) => {
                let found = self.content(value)?;
                return self.arms(*variable, found, with, without);
            }
            Statement::Trap(variable, value, with, without) => {
                let Value::Call(function, _) = value else { unreachable!() };
                let option = matches!(self.program.functions[*function].result, Ty::Option(_));
                let found = match self.value(value) {
                    Ok(Data::Case(_, mut content)) if option => content.pop(),
                    Ok(whole) => Some(whole),
                    Err(Failure::Thrown) => None,
                    Err(fatal) => return Err(fatal),
                };
                return self.arms(*variable, found, with, without);
            }
            Statement::Repeat(index, rounds, body) => {
                for round in 0..*rounds {
                    self.variables[*index] = Data::Int(round);
                    if let Some(returned) = self.block(body)? {
                        return Ok(Some(returned));
                    }
                }
            }
            Statement::Try(body, catch) => {
                let outer = self.fields.len();
                return match self.block(body) {
                    Err(Failure::Thrown) => {
                        self.fields.truncate(outer);
                        self.block(catch)
                    }
                    end => end,
                };
            }
            Statement::Finally(body, after) => {
                let outer = self.fields.len();
                let end = self.block(body);
                // A failure that nothing catches runs no cleanup.
                if matches!(end, Err(Failure::Fatal)) {
                    return end;
                }
                self.fields.truncate(outer);
                // Two errors at once end the turn of an actor.
                return match self.block(after) {
                    Err(Failure::Thrown) if end.is_err() => Err(Failure::Fatal),
                    Err(failure) => Err(failure),
                    Ok(_) => end,
                };
            }
            Statement::Throw => return Err(Failure::Thrown),
            Statement::Return(value) => return self.value(value).map(Some),
        }
        Ok(None)
    }
}
