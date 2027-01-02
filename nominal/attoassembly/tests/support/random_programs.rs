//! Random Atto actors as source text, and what they must answer according to the language.
//!
//! The evaluator works on the tree the text is made from. It knows nothing about the compiler or about AttoAssembly.
use std::fmt::Write;

pub struct Random(pub u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, count: usize) -> usize {
        (self.next() >> 11) as usize % count
    }
    pub fn one_in(&mut self, count: usize) -> bool {
        self.below(count) == 0
    }
}

/// An int or a bool, as its number.
#[derive(Clone)]
enum Value {
    Number(i64),
    Truth(bool),
    Variable(usize),
    Message,
    /// A state field, by position.
    State(usize),
    Arithmetic(&'static str, Box<Value>, Box<Value>),
    Compare(&'static str, Box<Value>, Box<Value>),
    Negate(Box<Value>),
    Not(Box<Value>),
    And(Box<Value>, Box<Value>),
    Or(Box<Value>, Box<Value>),
    Choose(Box<Value>, Box<Value>, Box<Value>),
    Call(usize, Vec<Value>, Vec<Maybe>),
    /// Changes a field and gives its new value.
    Write(usize, Box<Value>),
    /// Whether there is a value.
    Present(Box<Maybe>),
    /// The value, or this one.
    UnwrapOr(Box<Maybe>, Box<Value>),
    /// The value. Without one it throws.
    Unwrap(Box<Maybe>),
}

/// An `Option`, or what `trap!` gives.
#[derive(Clone)]
enum Maybe {
    Ok(Box<Value>),
    /// An error.
    Fail,
    Some(Box<Value>),
    None,
    Variable(usize),
    /// A call of a function that returns an `Option`.
    Call(usize, Vec<Value>, Vec<Maybe>),
    Trap(Box<Value>),
    Flatten(Box<Maybe>),
}

#[derive(Clone)]
enum Statement {
    Declare(usize, Value),
    Assign(usize, Value),
    DeclareMaybe(usize, Maybe),
    /// The variable for the value, and the two arms.
    Match(Maybe, usize, Vec<Statement>, Vec<Statement>),
    If(Value, Vec<Statement>, Vec<Statement>),
    /// The counter, how many rounds, and the body.
    Count(usize, i64, Vec<Statement>),
    /// The counter, which the program declares before and advances itself.
    While(usize, i64, Vec<Statement>),
    Store(usize, Value),
    /// Statements and their cleanup, written with `defer` or `finally`.
    Guard(bool, Vec<Statement>, Vec<Statement>),
    /// Statements, and what runs if they throw.
    Try(Vec<Statement>, Vec<Statement>),
    Throw,
    Break,
    Continue,
    Return(Value),
    ReturnMaybe(Maybe),
    /// Ends the turn with a reply.
    Reply(Value),
    Panic,
}

struct Function {
    /// Whether each parameter is a bool.
    parameters: Vec<bool>,
    /// The parameters after them are an `Option`, of a bool or not.
    maybes: Vec<bool>,
    result: bool,
    /// It returns an `Option` of that, or a `Result`.
    maybe: bool,
    outcome: bool,
    body: Vec<Statement>,
    /// Calls itself last, with the first parameter counting down.
    again: Option<(Vec<Value>, Vec<Maybe>)>,
    /// It is one value and assigns nothing, so a conditional value can call it.
    plain: bool,
}

pub struct Program {
    functions: Vec<Function>,
    /// The first value of each field and whether it is a bool.
    fields: Vec<(i64, bool)>,
    body: Vec<Statement>,
    reply: Value,
    types: Vec<Vec<bool>>,
    sums: Vec<Vec<Sum>>,
}

/// What a variable holds: an `Option` or a `Result`, of a bool or an int.
#[derive(Clone, Copy, PartialEq)]
struct Sum {
    result: bool,
    truth: bool,
}

struct Scope<'a> {
    random: &'a mut Random,
    functions: &'a [Function],
    fields: &'a [(i64, bool)],
    /// Types of all variables declared so far, and the ones in scope: number and whether it may be changed.
    types: Vec<bool>,
    visible: Vec<(usize, bool)>,
    sums: Vec<Sum>,
    seen: Vec<usize>,
    /// The `Result`s that a `match` has moved, which nothing can use any more.
    taken: Vec<usize>,
    /// The first that the current round of the loop makes. The others can't be moved in it.
    fresh: usize,
    /// Only the receiver can use the message and the state.
    receiver: bool,
    /// Inside a loan of the state, which cannot contain another one.
    lent: bool,
    /// Inside a conditional value, which cannot use the state or call what assigns.
    plain: bool,
    loops: usize,
    /// Inside a cleanup, which cannot return.
    cleanup: bool,
    /// Inside a `try` or `catch`. The checker takes no reply there if another one follows.
    trying: bool,
    result: Option<bool>,
    maybe: bool,
    outcome: bool,
}

/// Whether nothing can follow the statement.
fn leaves(statement: &Statement) -> bool {
    use Statement::*;
    match statement {
        Break | Continue | Return(_) | ReturnMaybe(_) | Reply(_) | Panic | Throw => true,
        Match(_, _, some, none) => some.last().is_some_and(leaves) && none.last().is_some_and(leaves),
        Try(body, catch) => body.last().is_some_and(leaves) && catch.last().is_some_and(leaves),
        Guard(_, body, cleanup) => body.last().is_some_and(leaves) || cleanup.last().is_some_and(leaves),
        _ => false,
    }
}

const NUMBERS: [i64; 14] = [0, 1, 2, 3, 5, 7, 10, 62, 63, 64, 1000, 1 << 31, i64::MAX, i64::MAX - 1];

impl Scope<'_> {
    fn value(&mut self, truth: bool, depth: usize) -> Value {
        let known: Vec<usize> = self
            .visible
            .iter()
            .map(|(index, _)| *index)
            .filter(|index| self.types[*index] == truth)
            .collect();
        if depth == 0 || self.random.one_in(5) {
            let field = self.random.below(self.fields.len());
            return match self.random.below(4) {
                0 if self.receiver && !truth => Value::Message,
                1 if self.receiver && !self.plain && self.fields[field].1 == truth => Value::State(field),
                2 | 3 if !known.is_empty() => Value::Variable(known[self.random.below(known.len())]),
                _ if truth => Value::Truth(self.random.one_in(2)),
                _ => {
                    let most = if self.random.one_in(4) { NUMBERS.len() } else { 7 };
                    Value::Number(NUMBERS[self.random.below(most)])
                }
            };
        }
        let d = depth - 1;
        let part = |scope: &mut Self, truth| Box::new(scope.value(truth, d));
        match self.random.below(16) {
            14 if !self.plain && !self.lent && self.random.one_in(2) => {
                let sum = Sum { result: false, truth };
                match self.subject(sum, d) {
                    Some(maybe) if self.random.one_in(4) => Value::Unwrap(Box::new(maybe)),
                    Some(maybe) => Value::UnwrapOr(Box::new(maybe), part(self, truth)),
                    None => self.value(truth, d),
                }
            }
            14 | 15 if truth && !self.plain && !self.lent => {
                let truth = self.random.one_in(3);
                match self.subject(Sum { result: false, truth }, d) {
                    Some(maybe) => Value::Present(Box::new(maybe)),
                    None => self.value(true, d),
                }
            }
            0 => {
                let outer = std::mem::replace(&mut self.plain, true);
                let value = Value::Choose(part(self, true), part(self, truth), part(self, truth));
                self.plain = outer;
                value
            }
            1 | 2 => {
                let fitting: Vec<usize> = (0..self.functions.len())
                    .filter(|index| self.functions[*index].result == truth && !self.functions[*index].maybe)
                    .filter(|index| {
                        (self.functions[*index].maybes.is_empty() || !self.lent) && (self.functions[*index].plain || !self.plain)
                    })
                    .collect();
                if fitting.is_empty() {
                    return self.value(truth, d);
                }
                let function = fitting[self.random.below(fitting.len())];
                let (arguments, maybes) = self.arguments(function, d);
                Value::Call(function, arguments, maybes)
            }
            3 if self.receiver && !self.lent && !self.plain => {
                let field = self.random.below(self.fields.len());
                if self.fields[field].1 != truth {
                    return self.value(truth, d);
                }
                Value::Write(field, Box::new(self.stored(field, d)))
            }
            4 if truth => Value::Not(part(self, true)),
            5 | 6 if truth => Value::And(part(self, true), part(self, true)),
            7 | 8 if truth => Value::Or(part(self, true), part(self, true)),
            _ if truth => {
                let op = ["==", "!=", "<", "<=", ">", ">="][self.random.below(6)];
                Value::Compare(op, part(self, false), part(self, false))
            }
            4 => Value::Negate(part(self, false)),
            _ => {
                let all = [
                    "+", "+", "+", "-", "-", "*", "div", "rem", "mod", "&", "|", "^^", "<<<", ">>>", "ashr",
                ];
                let op = all[self.random.below(all.len())];
                let left = part(self, false);
                let right = match op {
                    // Mostly operands that work, or hardly any turn would come to its end.
                    "div" | "rem" | "mod" if !self.random.one_in(6) => {
                        let most = [1, 2, 3, 7, 1000, i64::MAX][self.random.below(6)];
                        Box::new(Value::Number(if self.random.one_in(3) { -most } else { most }))
                    }
                    "<<<" | ">>>" | "ashr" if !self.random.one_in(6) => Box::new(Value::Number(self.random.below(5) as i64)),
                    "*" if !self.random.one_in(4) => Box::new(Value::Number(self.random.below(6) as i64 - 2)),
                    _ => part(self, false),
                };
                Value::Arithmetic(op, left, right)
            }
        }
    }

    fn arguments(&mut self, function: usize, depth: usize) -> (Vec<Value>, Vec<Maybe>) {
        let functions = self.functions;
        let mut arguments: Vec<Value> = functions[function]
            .parameters
            .iter()
            .map(|truth| self.value(*truth, depth))
            .collect();
        if functions[function].again.is_some() {
            let count = arguments.remove(0);
            arguments.insert(0, Value::Arithmetic("mod", Box::new(count), Box::new(Value::Number(6))));
        }
        let maybes = functions[function].maybes.iter();
        let maybes = maybes
            .map(|truth| {
                self.any_maybe(
                    Sum {
                        result: false,
                        truth: *truth,
                    },
                    depth,
                )
            })
            .collect();
        (arguments, maybes)
    }

    /// One whose type is clear without its surroundings, if there is any.
    fn subject(&mut self, sum: Sum, depth: usize) -> Option<Maybe> {
        let known: Vec<usize> = self
            .seen
            .iter()
            .copied()
            .filter(|index| self.sums[*index] == sum && !self.taken.contains(index))
            .collect();
        let fitting: Vec<usize> = (0..self.functions.len())
            .filter(|index| self.functions[*index].sum() == Some(sum))
            .collect();
        match self.random.below(3) {
            0 | 1 if !known.is_empty() => Some(Maybe::Variable(known[self.random.below(known.len())])),
            _ if !fitting.is_empty() && depth > 0 => {
                let function = fitting[self.random.below(fitting.len())];
                let (arguments, maybes) = self.arguments(function, depth - 1);
                Some(Maybe::Call(function, arguments, maybes))
            }
            _ if known.is_empty() => None,
            _ => Some(Maybe::Variable(known[self.random.below(known.len())])),
        }
    }

    /// A new one. A variable is only inspected or passed on, since another name cannot have its value.
    fn maybe(&mut self, sum: Sum, depth: usize) -> Maybe {
        match self.any_maybe(sum, depth) {
            Maybe::Variable(_) => Maybe::None,
            maybe => maybe,
        }
    }

    fn any_maybe(&mut self, sum: Sum, depth: usize) -> Maybe {
        if sum.result {
            let inner = Sum {
                result: self.random.one_in(4),
                truth: sum.truth,
            };
            return match self.subject(inner, depth) {
                _ if self.random.one_in(4) => Maybe::Ok(Box::new(self.value(sum.truth, depth))),
                _ if self.random.one_in(6) => Maybe::Fail,
                Some(maybe @ Maybe::Call(..)) if inner.result && self.random.one_in(2) => maybe,
                Some(maybe @ Maybe::Call(..)) => Maybe::Flatten(Box::new(maybe)),
                _ => Maybe::Trap(Box::new(self.value(sum.truth, depth.max(1)))),
            };
        }
        match (self.random.below(6), self.subject(sum, depth)) {
            (0..=2, Some(maybe)) => maybe,
            (3, _) => Maybe::None,
            _ => Maybe::Some(Box::new(self.value(sum.truth, depth))),
        }
    }

    /// An `Option` or a `Result` with a type of its own.
    fn sum(&mut self) -> Sum {
        Sum {
            result: self.random.one_in(2),
            truth: self.random.one_in(3),
        }
    }

    fn stored(&mut self, field: usize, depth: usize) -> Value {
        self.lent = true;
        let value = self.value(self.fields[field].1, depth);
        self.lent = false;
        value
    }

    fn declare(&mut self, truth: bool, changes: bool) -> usize {
        self.types.push(truth);
        self.visible.push((self.types.len() - 1, changes));
        self.types.len() - 1
    }

    fn block(&mut self, depth: usize) -> Vec<Statement> {
        let (outer, seen) = (self.visible.len(), self.seen.len());
        let mut code = Vec::new();
        for _ in 0..1 + self.random.below(3) {
            // Ways out of a loop from inside a condition, after other statements, are where a compiler can go wrong.
            if self.loops > 0 && self.random.one_in(3) {
                let condition = self.value(true, 1);
                let way = self.way_out();
                code.push(Statement::If(condition, vec![way], Vec::new()));
            }
            code.push(self.statement(depth));
            if code.last().is_some_and(leaves) {
                break;
            }
        }
        self.visible.truncate(outer);
        self.seen.truncate(seen);
        code
    }

    /// A statement that something can follow.
    fn first(&mut self, depth: usize) -> Statement {
        let statement = self.statement(depth);
        if leaves(&statement) {
            Statement::If(self.value(true, 2), vec![statement], Vec::new())
        } else {
            statement
        }
    }

    fn may_return(&self) -> bool {
        !self.cleanup && (!self.trying || self.result.is_some())
    }

    fn returned(&mut self, truth: bool, depth: usize) -> Statement {
        if self.maybe {
            Statement::ReturnMaybe(self.maybe(
                Sum {
                    result: self.outcome,
                    truth,
                },
                depth,
            ))
        } else {
            Statement::Return(self.value(truth, depth))
        }
    }

    fn guard(&mut self, body: Vec<Statement>, depth: usize) -> Statement {
        let (loops, cleanup) = (std::mem::take(&mut self.loops), std::mem::replace(&mut self.cleanup, true));
        let mut after = self.block(depth);
        // A call that can spoil what is returned.
        let others: Vec<usize> = (0..self.functions.len()).filter(|index| self.functions[*index].maybe).collect();
        if self.maybe && !others.is_empty() {
            let function = others[self.random.below(others.len())];
            let (arguments, maybes) = self.arguments(function, 1);
            self.sums.extend(self.functions[function].sum());
            after.insert(
                0,
                Statement::DeclareMaybe(self.sums.len() - 1, Maybe::Call(function, arguments, maybes)),
            );
        }
        (self.loops, self.cleanup) = (loops, cleanup);
        Statement::Guard(self.random.one_in(2), body, after)
    }

    fn way_out(&mut self) -> Statement {
        match (self.random.below(4), self.result) {
            (0 | 1, _) => Statement::Continue,
            (2, _) => Statement::Break,
            _ if !self.may_return() => Statement::Continue,
            (_, Some(result)) => self.returned(result, 1),
            (_, None) => Statement::Reply(self.value(false, 1)),
        }
    }

    fn statement(&mut self, depth: usize) -> Statement {
        let truth = self.random.one_in(3);
        match self.random.below(24) {
            18..=21 => {
                let sum = self.sum();
                let maybe = self.maybe(sum, 2);
                self.sums.push(sum);
                self.seen.push(self.sums.len() - 1);
                Statement::DeclareMaybe(self.sums.len() - 1, maybe)
            }
            22 | 23 if depth > 0 => {
                let sum = self.sum();
                let Some(maybe) = self.subject(sum, 2) else {
                    return self.statement(depth);
                };
                if let (true, Maybe::Variable(index)) = (sum.result, &maybe) {
                    if *index < self.fresh {
                        return self.statement(depth);
                    }
                    self.taken.push(*index);
                }
                let outer = self.visible.len();
                let variable = self.declare(sum.truth, false);
                let some = self.block(depth - 1);
                self.visible.truncate(outer);
                let none = self.block(depth - 1);
                Statement::Match(maybe, variable, some, none)
            }
            0..=2 => {
                let value = self.value(truth, 2);
                Statement::Declare(self.declare(truth, true), value)
            }
            3..=5 => {
                let changing: Vec<usize> = self
                    .visible
                    .iter()
                    .filter(|(_, changes)| *changes)
                    .map(|(index, _)| *index)
                    .collect();
                if changing.is_empty() {
                    return self.statement(depth);
                }
                let index = changing[self.random.below(changing.len())];
                match self.value(self.types[index], 2) {
                    // A variable cannot be set from itself.
                    Value::Variable(same) if same == index => self.statement(depth),
                    value => Statement::Assign(index, value),
                }
            }
            6 | 7 if depth > 0 => {
                let condition = self.value(true, 2);
                let yes = self.block(depth - 1);
                let mut no = if self.random.one_in(2) { self.block(depth - 1) } else { Vec::new() };
                if yes.last().is_some_and(leaves) && no.last().is_some_and(leaves) {
                    no.clear();
                }
                Statement::If(condition, yes, no)
            }
            8 | 9 if depth > 0 && self.loops < 2 => {
                let rounds = self.random.below(6) as i64;
                let outer = self.visible.len();
                let counter = self.declare(false, false);
                self.loops += 1;
                let fresh = std::mem::replace(&mut self.fresh, self.sums.len());
                let body = self.block(depth - 1);
                self.fresh = fresh;
                self.loops -= 1;
                self.visible.truncate(outer);
                if self.random.one_in(2) {
                    Statement::Count(counter, rounds, body)
                } else {
                    Statement::While(counter, rounds, body)
                }
            }
            10 | 11 if self.receiver => {
                let field = self.random.below(self.fields.len());
                Statement::Store(field, self.stored(field, 2))
            }
            12 if self.loops > 0 => {
                if self.random.one_in(2) {
                    Statement::Break
                } else {
                    Statement::Continue
                }
            }
            12 if self.may_return() && !self.random.one_in(3) => match self.result {
                Some(result) => self.returned(result, 2),
                None => Statement::Reply(self.value(false, 2)),
            },
            13 if self.random.one_in(4) => Statement::Panic,
            13 if self.random.one_in(2) => Statement::Throw,
            14 | 15 if depth > 0 => {
                let body = self.block(depth - 1);
                self.guard(body, depth - 1)
            }
            16 | 17 if depth > 0 => {
                let trying = std::mem::replace(&mut self.trying, true);
                let mut body = self.block(depth - 1);
                // Something to catch, in most of them.
                if !body.last().is_some_and(leaves) && self.random.one_in(3) {
                    body.push(Statement::Throw);
                }
                let catch = self.block(depth - 1);
                self.trying = trying;
                Statement::Try(body, catch)
            }
            _ => self.statement(depth),
        }
    }
}

/// Programs that the compiler takes, as far as one can tell without it: some need too many locals or steps.
pub fn program(random: &mut Random) -> Program {
    let mut fields: Vec<(i64, bool)> = (0..1 + random.below(3))
        .map(|_| {
            if random.one_in(3) {
                (random.below(2) as i64, true)
            } else {
                (NUMBERS[random.below(NUMBERS.len())], false)
            }
        })
        .collect();
    fields.push((0, false));
    let (mut functions, mut types, mut sums) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..random.below(4) {
        let mut parameters: Vec<bool> = (0..random.below(3)).map(|_| random.one_in(3)).collect();
        let (result, repeats) = (random.one_in(3), random.one_in(3));
        let plain = !repeats && random.one_in(3);
        let maybe = !plain && random.one_in(2);
        let outcome = maybe && random.one_in(2);
        let maybes: Vec<bool> = (0..if plain { 0 } else { random.below(2) }).map(|_| random.one_in(3)).collect();
        if repeats {
            parameters.insert(0, false);
        }
        let mut scope = Scope {
            random,
            functions: &functions,
            fields: &fields,
            types: parameters.clone(),
            visible: (0..parameters.len()).map(|index| (index, false)).collect(),
            sums: maybes
                .iter()
                .map(|truth| Sum {
                    result: false,
                    truth: *truth,
                })
                .collect(),
            seen: (0..maybes.len()).collect(),
            taken: Vec::new(),
            fresh: 0,
            receiver: false,
            lent: false,
            plain,
            loops: 0,
            cleanup: false,
            trying: false,
            result: Some(result),
            maybe,
            outcome,
        };
        let mut body: Vec<Statement> = (0..if plain { 0 } else { scope.random.below(4) }).map(|_| scope.first(2)).collect();
        if maybe && scope.random.one_in(2) {
            let returned = scope.returned(result, 2);
            let guard = scope.guard(vec![returned], 1);
            body.push(Statement::If(scope.value(true, 1), vec![guard], Vec::new()));
        }
        let end = scope.returned(result, 2);
        let again = repeats.then(|| {
            let values = parameters[1..].iter().map(|truth| scope.value(*truth, 2)).collect();
            (
                values,
                maybes
                    .iter()
                    .map(|truth| {
                        scope.maybe(
                            Sum {
                                result: false,
                                truth: *truth,
                            },
                            2,
                        )
                    })
                    .collect(),
            )
        });
        body.push(end);
        types.push(scope.types);
        sums.push(scope.sums);
        functions.push(Function {
            parameters,
            maybes,
            result,
            maybe,
            outcome,
            body,
            again,
            plain,
        });
    }
    let mut scope = Scope {
        random,
        functions: &functions,
        fields: &fields,
        types: Vec::new(),
        visible: Vec::new(),
        sums: Vec::new(),
        seen: Vec::new(),
        taken: Vec::new(),
        fresh: 0,
        receiver: true,
        lent: false,
        plain: false,
        loops: 0,
        cleanup: false,
        trying: false,
        result: None,
        maybe: false,
        outcome: false,
    };
    let body = (0..1 + scope.random.below(4)).map(|_| scope.first(3)).collect();
    let reply = scope.value(false, 2);
    types.push(scope.types);
    sums.push(scope.sums);
    Program {
        functions,
        fields,
        body,
        reply,
        types,
        sums,
    }
}

// The source text.

struct Text<'a> {
    out: String,
    /// Inside a loan of the state, where a field has a shorter name.
    lent: std::cell::Cell<bool>,
    types: &'a [bool],
    sums: &'a [Sum],
    functions: &'a [Function],
}

impl Text<'_> {
    fn value(&self, value: &Value) -> String {
        let two = |left: &Value, op: &str, right: &Value| format!("({} {op} {})", self.value(left), self.value(right));
        match value {
            Value::Number(number) if *number < 0 => format!("(0 - {})", -number),
            Value::Number(number) => number.to_string(),
            Value::Truth(truth) => truth.to_string(),
            Value::Variable(index) => format!("v{index}"),
            Value::Message => "mail.value.n".into(),
            Value::State(field) if self.lent.get() => format!("s.f{field}"),
            Value::State(field) => format!("self.handle_state(critical-read |s| -> s.f{field})"),
            Value::Arithmetic("div", left, right) => format!("Integer.div_trunc({}, {})", self.value(left), self.value(right)),
            Value::Arithmetic(op @ ("rem" | "mod"), left, right) => {
                format!("Integer.{op}({}, {})", self.value(left), self.value(right))
            }
            Value::Arithmetic(op, left, right) | Value::Compare(op, left, right) => two(left, op, right),
            Value::Negate(operand) => format!("(-{})", self.value(operand)),
            Value::Not(operand) => format!("(!{})", self.value(operand)),
            Value::And(left, right) => two(left, "&&", right),
            Value::Or(left, right) => two(left, "||", right),
            Value::Choose(condition, yes, no) => {
                format!("(if {} then {} else {} fi)", self.value(condition), self.value(yes), self.value(no))
            }
            Value::Call(function, arguments, maybes) => self.call(*function, arguments, maybes),
            Value::Present(maybe) => match maybe.as_ref() {
                maybe if self.is_result(maybe) => format!("{}.is_ok()", self.maybe(maybe)),
                maybe => format!("{}.is_some()", self.maybe(maybe)),
            },
            Value::UnwrapOr(maybe, other) => format!("{}.unwrap_or({})", self.maybe(maybe), self.value(other)),
            Value::Unwrap(maybe) => format!("{}.unwrap()", self.maybe(maybe)),
            Value::Write(field, stored) => {
                let stored = self.stored(stored);
                format!("self.handle_state(critical-write |s| -> {{ set s.f{field} <- {stored}; return s.f{field}; }})")
            }
        }
    }

    fn call(&self, function: usize, arguments: &[Value], maybes: &[Maybe]) -> String {
        let values = arguments.iter().map(|argument| self.value(argument));
        let all: Vec<String> = values.chain(maybes.iter().map(|maybe| self.maybe(maybe))).collect();
        format!("g{function}({})", all.join(", "))
    }

    fn maybe(&self, maybe: &Maybe) -> String {
        match maybe {
            Maybe::Some(value) => format!("Some({})", self.value(value)),
            Maybe::None => "None".into(),
            Maybe::Ok(value) => format!("Ok({})", self.value(value)),
            Maybe::Fail => "Err(new Error(\"no\"))".into(),
            Maybe::Variable(index) => format!("m{index}"),
            Maybe::Call(function, arguments, maybes) => self.call(*function, arguments, maybes),
            Maybe::Trap(value) => format!("trap! ({})", self.value(value)),
            Maybe::Flatten(maybe) => format!("trap! {}", self.maybe(maybe)),
        }
    }

    fn is_result(&self, maybe: &Maybe) -> bool {
        match maybe {
            Maybe::Variable(index) => self.sums[*index].result,
            Maybe::Call(function, ..) => self.functions[*function].outcome,
            maybe => unreachable!("{}", self.maybe(maybe)),
        }
    }

    fn stored(&self, value: &Value) -> String {
        self.lent.set(true);
        let text = self.value(value);
        self.lent.set(false);
        text
    }

    fn ty(&self, index: usize) -> &'static str {
        if self.types[index] { "bool" } else { "int" }
    }

    fn block(&mut self, code: &[Statement], depth: usize) {
        for statement in code {
            self.statement(statement, depth);
        }
    }

    fn statement(&mut self, statement: &Statement, depth: usize) {
        let pad = "  ".repeat(depth);
        match statement {
            Statement::Declare(index, value) => {
                let _ = writeln!(self.out, "{pad}let {} v{index} = {};", self.ty(*index), self.value(value));
            }
            Statement::Assign(index, value) => {
                let _ = writeln!(self.out, "{pad}set v{index} <- {};", self.value(value));
            }
            Statement::DeclareMaybe(index, maybe) => {
                let _ = writeln!(self.out, "{pad}let {} m{index} = {};", self.sums[*index].name(), self.maybe(maybe));
            }
            Statement::Match(maybe, variable, some, none) => {
                let result = self.is_result(maybe);
                let (yes, no) = if result { ("Ok", "Err(_)") } else { ("Some", "None") };
                let _ = writeln!(
                    self.out,
                    "{pad}do match {} over\n{pad}  on {yes}(v{variable}) -> {{",
                    self.maybe(maybe)
                );
                self.block(some, depth + 2);
                let _ = writeln!(self.out, "{pad}  }}\n{pad}  on {no} -> {{");
                self.block(none, depth + 2);
                let _ = writeln!(self.out, "{pad}  }}\n{pad}end");
            }
            Statement::If(condition, yes, no) => {
                let _ = writeln!(self.out, "{pad}if {} {{", self.value(condition));
                self.block(yes, depth + 1);
                if !no.is_empty() {
                    let _ = writeln!(self.out, "{pad}}} else {{");
                    self.block(no, depth + 1);
                }
                let _ = writeln!(self.out, "{pad}}}");
            }
            Statement::Count(index, rounds, body) => {
                let _ = writeln!(self.out, "{pad}for (let int v{index} = 0; v{index} < {rounds}; v{index}++) {{");
                self.block(body, depth + 1);
                let _ = writeln!(self.out, "{pad}}}");
            }
            Statement::While(index, rounds, body) => {
                let _ = writeln!(
                    self.out,
                    "{pad}let int v{index} = 0;\n{pad}while v{index} < {rounds} do\n{pad}  set v{index} <- v{index} + 1;"
                );
                self.block(body, depth + 1);
                let _ = writeln!(self.out, "{pad}done");
            }
            Statement::Store(field, value) => {
                let _ = writeln!(
                    self.out,
                    "{pad}self.handle_state(critical-write |s| -> {{ set s.f{field} <- {}; }});",
                    self.stored(value)
                );
            }
            Statement::Guard(true, body, cleanup) => {
                let _ = writeln!(self.out, "{pad}if true {{\n{pad}  defer {{");
                self.block(cleanup, depth + 2);
                let _ = writeln!(self.out, "{pad}  }};");
                self.block(body, depth + 1);
                let _ = writeln!(self.out, "{pad}}}");
            }
            Statement::Guard(false, body, cleanup) => {
                let _ = writeln!(self.out, "{pad}try {{");
                self.block(body, depth + 1);
                let _ = writeln!(self.out, "{pad}}} finally {{");
                self.block(cleanup, depth + 1);
                let _ = writeln!(self.out, "{pad}}}");
            }
            Statement::Try(body, catch) => {
                let _ = writeln!(self.out, "{pad}try {{");
                self.block(body, depth + 1);
                let _ = writeln!(self.out, "{pad}}} catch (e{depth}) {{");
                self.block(catch, depth + 1);
                let _ = writeln!(self.out, "{pad}}}");
            }
            Statement::Throw => self.out += &format!("{pad}throw! new Error(\"no\");\n"),
            Statement::Break => self.out += &format!("{pad}break;\n"),
            Statement::Continue => self.out += &format!("{pad}continue;\n"),
            Statement::Return(value) => {
                let _ = writeln!(self.out, "{pad}return {};", self.value(value));
            }
            Statement::ReturnMaybe(maybe) => {
                let _ = writeln!(self.out, "{pad}return {};", self.maybe(maybe));
            }
            Statement::Reply(value) => {
                let _ = writeln!(self.out, "{pad}mail.respond_with(new R({}));\n{pad}return;", self.value(value));
            }
            Statement::Panic => self.out += &format!("{pad}panic! new Error(\"over\");\n"),
        }
    }
}

fn ty(truth: bool) -> &'static str {
    if truth { "bool" } else { "int" }
}

impl Function {
    fn sum(&self) -> Option<Sum> {
        let sum = Sum {
            result: self.outcome,
            truth: self.result,
        };
        self.maybe.then_some(sum)
    }
}

impl Sum {
    fn name(self) -> String {
        match self.result {
            true => format!("Result<{}, Error>", ty(self.truth)),
            false => format!("Option<{}>", ty(self.truth)),
        }
    }
}

impl Program {
    pub fn source(&self) -> String {
        let mut out =
            String::from("define class N implements UnaryRequest<R> as\n  pub val int n;\nend\ndefine class R as\n  pub val int r;\nend\n");
        for (at, function) in self.functions.iter().enumerate() {
            let mut parameters: Vec<String> = function
                .parameters
                .iter()
                .enumerate()
                .map(|(index, truth)| format!("{} v{index}", ty(*truth)))
                .collect();
            let sum = |truth| Sum { result: false, truth }.name();
            parameters.extend(
                function
                    .maybes
                    .iter()
                    .enumerate()
                    .map(|(index, truth)| format!("{} m{index}", sum(*truth))),
            );
            let result = function.sum().map_or_else(|| ty(function.result).into(), Sum::name);
            let _ = writeln!(out, "fnc g{at}({}): {result} {{", parameters.join(", "));
            let mut text = Text {
                out,
                lent: false.into(),
                types: &self.types[at],
                sums: &self.sums[at],
                functions: &self.functions,
            };
            let (end, body) = function.body.split_last().expect("a return");
            text.block(body, 1);
            let end = match end {
                Statement::Return(end) => text.value(end),
                Statement::ReturnMaybe(end) => text.maybe(end),
                _ => unreachable!(),
            };
            match &function.again {
                None => text.out += &format!("  return {end};\n}}\n"),
                Some((next, maybes)) => {
                    let values = next.iter().map(|value| text.value(value));
                    let next: String = (values.chain(maybes.iter().map(|maybe| text.maybe(maybe))))
                        .map(|argument| format!(", {argument}"))
                        .collect();
                    text.out += &format!("  if v0 <= 0 {{\n    return {end};\n  }}\n  return g{at}(v0 - 1{next});\n}}\n");
                }
            }
            out = text.out;
        }
        out += "define serial actor A receives N sends R as\n  state {";
        for (at, (first, truth)) in self.fields.iter().enumerate() {
            let first = if *truth { (*first != 0).to_string() } else { first.to_string() };
            let _ = write!(out, " let {} f{at} = {first};", ty(*truth));
        }
        out += " }\n  receive(ActorMail<N> mail): void using state.read, state.write {\n";
        let mut text = Text {
            out,
            lent: false.into(),
            types: self.types.last().expect("the receiver"),
            sums: self.sums.last().expect("the receiver"),
            functions: &self.functions,
        };
        text.block(&self.body, 2);
        text.statement(&Statement::Reply(self.reply.clone()), 2);
        text.out + "  }\nend\npub fnc main(): int { return 0; }\n"
    }

    /// The state of a new actor.
    pub fn first(&self) -> Vec<i64> {
        self.fields.iter().map(|(first, _)| *first).collect()
    }

    /// The reply, or nothing if the turn fails. `state` changes only if the turn replies.
    pub fn turn(&self, message: i64, state: &mut Vec<i64>) -> Option<i64> {
        let mut run = Run {
            program: self,
            message,
            state: state.clone(),
        };
        let mut variables = Variables {
            numbers: vec![0; self.types.last().expect("the receiver").len()],
            maybes: vec![None; self.sums.last().expect("the receiver").len()],
        };
        let reply = match run.block(&self.body, &mut variables).ok()? {
            Flow::Return(reply) => reply?,
            _ => run.value(&self.reply, &mut variables).ok()?,
        };
        *state = run.state;
        Some(reply)
    }
}

// What the program means.

/// Why there is no value or no next statement.
#[derive(Clone, Copy, PartialEq)]
enum Failure {
    Thrown,
    /// Nothing catches it: the turn ends.
    Fatal,
}
use Failure::*;

enum Flow {
    Next,
    Break,
    Continue,
    /// Without a value it is `None`.
    Return(Option<i64>),
}

struct Variables {
    numbers: Vec<i64>,
    maybes: Vec<Option<i64>>,
}

struct Run<'a> {
    program: &'a Program,
    message: i64,
    state: Vec<i64>,
}

impl Run<'_> {
    fn value(&mut self, value: &Value, variables: &mut Variables) -> Result<i64, Failure> {
        Ok(match value {
            Value::Number(number) => *number,
            Value::Truth(truth) => i64::from(*truth),
            Value::Variable(index) => variables.numbers[*index],
            Value::Message => self.message,
            Value::State(field) => self.state[*field],
            Value::Arithmetic(op, left, right) => {
                let (x, y) = (self.value(left, variables)?, self.value(right, variables)?);
                let count = u32::try_from(y).ok().filter(|count| *count < 64).ok_or(Thrown);
                match *op {
                    "+" => x.checked_add(y).ok_or(Thrown)?,
                    "-" => x.checked_sub(y).ok_or(Thrown)?,
                    "*" => x.checked_mul(y).ok_or(Thrown)?,
                    "div" => x.checked_div(y).ok_or(Thrown)?,
                    "rem" if y != 0 => x.wrapping_rem(y),
                    "mod" if y != 0 => x.wrapping_rem_euclid(y),
                    "rem" | "mod" => return Err(Thrown),
                    "&" => x & y,
                    "|" => x | y,
                    "^^" => x ^ y,
                    "<<<" => x << count?,
                    ">>>" => (x as u64 >> count?) as i64,
                    _ => x >> count?,
                }
            }
            Value::Compare(op, left, right) => {
                let (x, y) = (self.value(left, variables)?, self.value(right, variables)?);
                i64::from(match *op {
                    "==" => x == y,
                    "!=" => x != y,
                    "<" => x < y,
                    "<=" => x <= y,
                    ">" => x > y,
                    _ => x >= y,
                })
            }
            Value::Negate(operand) => self.value(operand, variables)?.checked_neg().ok_or(Thrown)?,
            Value::Not(operand) => 1 - self.value(operand, variables)?,
            Value::And(left, right) => {
                if self.value(left, variables)? == 0 {
                    0
                } else {
                    self.value(right, variables)?
                }
            }
            Value::Or(left, right) => {
                if self.value(left, variables)? == 1 {
                    1
                } else {
                    self.value(right, variables)?
                }
            }
            Value::Choose(condition, yes, no) => {
                let chosen = if self.value(condition, variables)? == 1 { yes } else { no };
                self.value(chosen, variables)?
            }
            Value::Call(function, arguments, maybes) => self.called(*function, arguments, maybes, variables)?.expect("a value"),
            Value::Present(maybe) => i64::from(self.maybe(maybe, variables)?.is_some()),
            Value::UnwrapOr(maybe, other) => {
                let found = self.maybe(maybe, variables)?;
                let other = self.value(other, variables)?;
                found.unwrap_or(other)
            }
            Value::Unwrap(maybe) => self.maybe(maybe, variables)?.ok_or(Thrown)?,
            Value::Write(field, stored) => {
                self.state[*field] = self.value(stored, variables)?;
                self.state[*field]
            }
        })
    }

    fn maybe(&mut self, maybe: &Maybe, variables: &mut Variables) -> Result<Option<i64>, Failure> {
        let caught = |found: Result<Option<i64>, Failure>| if found == Err(Thrown) { Ok(None) } else { found };
        match maybe {
            Maybe::Some(value) | Maybe::Ok(value) => self.value(value, variables).map(Some),
            Maybe::None | Maybe::Fail => Ok(None),
            Maybe::Variable(index) => Ok(variables.maybes[*index]),
            Maybe::Call(function, arguments, maybes) => self.called(*function, arguments, maybes, variables),
            Maybe::Trap(value) => caught(self.value(value, variables).map(Some)),
            Maybe::Flatten(maybe) => caught(self.maybe(maybe, variables)),
        }
    }

    fn called(&mut self, function: usize, values: &[Value], maybes: &[Maybe], variables: &mut Variables) -> Result<Option<i64>, Failure> {
        let numbers = values.iter().map(|value| self.value(value, variables)).collect::<Result<_, _>>()?;
        let maybes = maybes.iter().map(|maybe| self.maybe(maybe, variables)).collect::<Result<_, _>>()?;
        self.call(function, Variables { numbers, maybes })
    }

    fn call(&mut self, index: usize, mut arguments: Variables) -> Result<Option<i64>, Failure> {
        let program = self.program;
        let function = &program.functions[index];
        loop {
            let mut variables = arguments;
            variables.numbers.resize(program.types[index].len(), 0);
            variables.maybes.resize(program.sums[index].len(), None);
            let (end, body) = function.body.split_last().expect("a return");
            if let Flow::Return(value) = self.block(body, &mut variables)? {
                return Ok(value);
            }
            match &function.again {
                Some((next, maybes)) if variables.numbers[0] > 0 => {
                    let mut numbers = vec![variables.numbers[0] - 1];
                    for value in next {
                        numbers.push(self.value(value, &mut variables)?);
                    }
                    let maybes = maybes
                        .iter()
                        .map(|maybe| self.maybe(maybe, &mut variables))
                        .collect::<Result<_, _>>()?;
                    arguments = Variables { numbers, maybes };
                }
                _ => match self.statement(end, &mut variables)? {
                    Flow::Return(value) => return Ok(value),
                    _ => unreachable!(),
                },
            }
        }
    }

    fn block(&mut self, code: &[Statement], variables: &mut Variables) -> Result<Flow, Failure> {
        for statement in code {
            match self.statement(statement, variables)? {
                Flow::Next => {}
                flow => return Ok(flow),
            }
        }
        Ok(Flow::Next)
    }

    fn statement(&mut self, statement: &Statement, variables: &mut Variables) -> Result<Flow, Failure> {
        match statement {
            Statement::Declare(index, value) | Statement::Assign(index, value) => {
                variables.numbers[*index] = self.value(value, variables)?;
            }
            Statement::DeclareMaybe(index, maybe) => {
                variables.maybes[*index] = self.maybe(maybe, variables)?;
            }
            Statement::Match(maybe, variable, some, none) => {
                return match self.maybe(maybe, variables)? {
                    Some(value) => {
                        variables.numbers[*variable] = value;
                        self.block(some, variables)
                    }
                    None => self.block(none, variables),
                };
            }
            Statement::If(condition, yes, no) => {
                let arm = if self.value(condition, variables)? == 1 { yes } else { no };
                return self.block(arm, variables);
            }
            Statement::Count(index, rounds, body) | Statement::While(index, rounds, body) => {
                let first = matches!(statement, Statement::While(..)) as i64;
                for round in 0..*rounds {
                    variables.numbers[*index] = round + first;
                    match self.block(body, variables)? {
                        Flow::Break => break,
                        Flow::Return(value) => return Ok(Flow::Return(value)),
                        Flow::Next | Flow::Continue => {}
                    }
                }
            }
            Statement::Store(field, value) => self.state[*field] = self.value(value, variables)?,
            Statement::Guard(defer, body, cleanup) => {
                let flow = self.block(body, variables);
                if matches!(flow, Err(Fatal)) {
                    return flow;
                }
                // An error of a `finally` goes on, if it is the only one.
                let fatal = *defer || matches!(flow, Err(Thrown));
                match self.block(cleanup, variables) {
                    Err(Thrown) if !fatal => return Err(Thrown),
                    Err(_) => return Err(Fatal),
                    Ok(_) => return flow,
                }
            }
            Statement::Try(body, catch) => {
                let flow = self.block(body, variables);
                return if matches!(flow, Err(Thrown)) {
                    self.block(catch, variables)
                } else {
                    flow
                };
            }
            Statement::Break => return Ok(Flow::Break),
            Statement::Continue => return Ok(Flow::Continue),
            Statement::Return(value) | Statement::Reply(value) => {
                return Ok(Flow::Return(Some(self.value(value, variables)?)));
            }
            Statement::ReturnMaybe(maybe) => return Ok(Flow::Return(self.maybe(maybe, variables)?)),
            Statement::Panic => return Err(Fatal),
            Statement::Throw => return Err(Thrown),
        }
        Ok(Flow::Next)
    }
}
