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
    fn below(&mut self, count: usize) -> usize {
        (self.next() >> 11) as usize % count
    }
    fn one_in(&mut self, count: usize) -> bool {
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
    Call(usize, Vec<Value>),
    /// Changes a field and gives its new value.
    Write(usize, Box<Value>),
}

#[derive(Clone)]
enum Statement {
    Declare(usize, Value),
    Assign(usize, Value),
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
    /// Ends the turn with a reply.
    Reply(Value),
    Panic,
}

struct Function {
    /// Whether each parameter is a bool.
    parameters: Vec<bool>,
    result: bool,
    body: Vec<Statement>,
    /// Calls itself last, with the first parameter counting down.
    again: Option<Vec<Value>>,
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
}

struct Scope<'a> {
    random: &'a mut Random,
    functions: &'a [Function],
    fields: &'a [(i64, bool)],
    /// Types of all variables declared so far, and the ones in scope: number and whether it may be changed.
    types: Vec<bool>,
    visible: Vec<(usize, bool)>,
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
}

/// Whether nothing can follow the statement.
fn leaves(statement: &Statement) -> bool {
    use Statement::*;
    match statement {
        Break | Continue | Return(_) | Reply(_) | Panic | Throw => true,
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
        match self.random.below(14) {
            0 => {
                let outer = std::mem::replace(&mut self.plain, true);
                let value = Value::Choose(part(self, true), part(self, truth), part(self, truth));
                self.plain = outer;
                value
            }
            1 | 2 => {
                let fitting: Vec<usize> = (0..self.functions.len())
                    .filter(|index| self.functions[*index].result == truth && (self.functions[*index].plain || !self.plain))
                    .collect();
                if fitting.is_empty() {
                    return self.value(truth, d);
                }
                let function = fitting[self.random.below(fitting.len())];
                let functions = self.functions;
                let mut arguments: Vec<Value> = functions[function].parameters.iter().map(|truth| self.value(*truth, d)).collect();
                if functions[function].again.is_some() {
                    let count = arguments.remove(0);
                    arguments.insert(0, Value::Arithmetic("mod", Box::new(count), Box::new(Value::Number(6))));
                }
                Value::Call(function, arguments)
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
        let outer = self.visible.len();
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

    fn way_out(&mut self) -> Statement {
        match (self.random.below(4), self.result) {
            (0 | 1, _) => Statement::Continue,
            (2, _) => Statement::Break,
            _ if !self.may_return() => Statement::Continue,
            (_, Some(result)) => Statement::Return(self.value(result, 1)),
            (_, None) => Statement::Reply(self.value(false, 1)),
        }
    }

    fn statement(&mut self, depth: usize) -> Statement {
        let truth = self.random.one_in(3);
        match self.random.below(18) {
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
                let body = self.block(depth - 1);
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
                Some(result) => Statement::Return(self.value(result, 2)),
                None => Statement::Reply(self.value(false, 2)),
            },
            13 if self.random.one_in(4) => Statement::Panic,
            13 if self.random.one_in(2) => Statement::Throw,
            14 | 15 if depth > 0 => {
                let body = self.block(depth - 1);
                let (loops, cleanup) = (std::mem::take(&mut self.loops), std::mem::replace(&mut self.cleanup, true));
                let after = self.block(depth - 1);
                (self.loops, self.cleanup) = (loops, cleanup);
                Statement::Guard(self.random.one_in(2), body, after)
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
    let (mut functions, mut types) = (Vec::new(), Vec::new());
    for _ in 0..random.below(4) {
        let mut parameters: Vec<bool> = (0..random.below(3)).map(|_| random.one_in(3)).collect();
        let (result, repeats) = (random.one_in(3), random.one_in(3));
        let plain = !repeats && random.one_in(2);
        if repeats {
            parameters.insert(0, false);
        }
        let mut scope = Scope {
            random,
            functions: &functions,
            fields: &fields,
            types: parameters.clone(),
            visible: (0..parameters.len()).map(|index| (index, false)).collect(),
            receiver: false,
            lent: false,
            plain,
            loops: 0,
            cleanup: false,
            trying: false,
            result: Some(result),
        };
        let mut body: Vec<Statement> = (0..if plain { 0 } else { scope.random.below(4) }).map(|_| scope.first(2)).collect();
        let end = scope.value(result, 2);
        let again = repeats.then(|| parameters[1..].iter().map(|truth| scope.value(*truth, 2)).collect());
        body.push(Statement::Return(end));
        types.push(scope.types);
        functions.push(Function {
            parameters,
            result,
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
        receiver: true,
        lent: false,
        plain: false,
        loops: 0,
        cleanup: false,
        trying: false,
        result: None,
    };
    let body = (0..1 + scope.random.below(4)).map(|_| scope.first(3)).collect();
    let reply = scope.value(false, 2);
    types.push(scope.types);
    Program {
        functions,
        fields,
        body,
        reply,
        types,
    }
}

// The source text.

struct Text<'a> {
    out: String,
    /// Inside a loan of the state, where a field has a shorter name.
    lent: std::cell::Cell<bool>,
    types: &'a [bool],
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
            Value::Call(function, arguments) => {
                let arguments: Vec<String> = arguments.iter().map(|argument| self.value(argument)).collect();
                format!("g{function}({})", arguments.join(", "))
            }
            Value::Write(field, stored) => {
                let stored = self.stored(stored);
                format!("self.handle_state(critical-write |s| -> {{ set s.f{field} <- {stored}; return s.f{field}; }})")
            }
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
                let _ = writeln!(self.out, "{pad}v{index} = {};", self.value(value));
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
                    "{pad}let int v{index} = 0;\n{pad}while v{index} < {rounds} do\n{pad}  v{index} = v{index} + 1;"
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

impl Program {
    pub fn source(&self) -> String {
        let mut out =
            String::from("define class N implements UnaryRequest<R> as\n  pub val int n;\nend\ndefine class R as\n  pub val int r;\nend\n");
        for (at, function) in self.functions.iter().enumerate() {
            let parameters: Vec<String> = function
                .parameters
                .iter()
                .enumerate()
                .map(|(index, truth)| format!("{} v{index}", ty(*truth)))
                .collect();
            let _ = writeln!(out, "fnc g{at}({}): {} {{", parameters.join(", "), ty(function.result));
            let mut text = Text {
                out,
                lent: false.into(),
                types: &self.types[at],
            };
            let Some((Statement::Return(end), body)) = function.body.split_last() else {
                unreachable!()
            };
            text.block(body, 1);
            let end = text.value(end);
            match &function.again {
                None => text.out += &format!("  return {end};\n}}\n"),
                Some(next) => {
                    let next: String = next.iter().map(|value| format!(", {}", text.value(value))).collect();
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
        let mut variables = vec![0; self.types.last().expect("the receiver").len()];
        let reply = match run.block(&self.body, &mut variables).ok()? {
            Flow::Return(reply) => reply,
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
    Return(i64),
}

struct Run<'a> {
    program: &'a Program,
    message: i64,
    state: Vec<i64>,
}

impl Run<'_> {
    fn value(&mut self, value: &Value, variables: &mut Vec<i64>) -> Result<i64, Failure> {
        Ok(match value {
            Value::Number(number) => *number,
            Value::Truth(truth) => i64::from(*truth),
            Value::Variable(index) => variables[*index],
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
            Value::Call(function, arguments) => {
                let arguments = arguments
                    .iter()
                    .map(|argument| self.value(argument, variables))
                    .collect::<Result<_, _>>()?;
                self.call(*function, arguments)?
            }
            Value::Write(field, stored) => {
                self.state[*field] = self.value(stored, variables)?;
                self.state[*field]
            }
        })
    }

    fn call(&mut self, index: usize, mut arguments: Vec<i64>) -> Result<i64, Failure> {
        let program = self.program;
        let function = &program.functions[index];
        loop {
            let mut variables = arguments;
            variables.resize(program.types[index].len(), 0);
            let Some((Statement::Return(end), body)) = function.body.split_last() else {
                unreachable!()
            };
            if let Flow::Return(value) = self.block(body, &mut variables)? {
                return Ok(value);
            }
            match &function.again {
                Some(next) if variables[0] > 0 => {
                    arguments = vec![variables[0] - 1];
                    for value in next {
                        let value = self.value(value, &mut variables)?;
                        arguments.push(value);
                    }
                }
                _ => return self.value(end, &mut variables),
            }
        }
    }

    fn block(&mut self, code: &[Statement], variables: &mut Vec<i64>) -> Result<Flow, Failure> {
        for statement in code {
            match self.statement(statement, variables)? {
                Flow::Next => {}
                flow => return Ok(flow),
            }
        }
        Ok(Flow::Next)
    }

    fn statement(&mut self, statement: &Statement, variables: &mut Vec<i64>) -> Result<Flow, Failure> {
        match statement {
            Statement::Declare(index, value) | Statement::Assign(index, value) => {
                variables[*index] = self.value(value, variables)?;
            }
            Statement::If(condition, yes, no) => {
                let arm = if self.value(condition, variables)? == 1 { yes } else { no };
                return self.block(arm, variables);
            }
            Statement::Count(index, rounds, body) | Statement::While(index, rounds, body) => {
                let first = matches!(statement, Statement::While(..)) as i64;
                for round in 0..*rounds {
                    variables[*index] = round + first;
                    match self.block(body, variables)? {
                        Flow::Break => break,
                        Flow::Return(value) => return Ok(Flow::Return(value)),
                        Flow::Next | Flow::Continue => {}
                    }
                }
            }
            Statement::Store(field, value) => self.state[*field] = self.value(value, variables)?,
            Statement::Guard(_, body, cleanup) => {
                let flow = self.block(body, variables);
                if !matches!(flow, Err(Fatal)) {
                    self.block(cleanup, variables).map_err(|_| Fatal)?;
                }
                return flow;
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
            Statement::Return(value) | Statement::Reply(value) => return Ok(Flow::Return(self.value(value, variables)?)),
            Statement::Panic => return Err(Fatal),
            Statement::Throw => return Err(Thrown),
        }
        Ok(Flow::Next)
    }
}
