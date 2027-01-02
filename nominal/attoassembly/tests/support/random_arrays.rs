//! Random programs that fill, change, shrink, lend and lose arrays, and what they must answer.
//!
//! There are arrays of numbers, strings and objects, in variables and as arguments that a function changes for its caller.
//! Some come in the message and some go with the answer. Half of the actors are general ones, which keep arrays in their state and
//! send the answer to another actor.
//! Loops make much more than the turn has memory for, so an array that is moved wrongly or not at all gives another answer.
use super::random_numbers::Random;
use super::strings::Item;
use std::fmt::Write;

/// Longer ones could rightly need more memory than there is, so such a turn says nothing.
const MOST: usize = 24;
const LONGEST: usize = 50;
const NUMBERS: usize = 3;
const TEXTS: usize = 2;
/// Arrays of each type. A function gets the first of numbers and of strings from its caller.
const ARRAYS: usize = 2;
const FUNCTIONS: usize = 3;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Number,
    Text,
    Pair,
}

/// An array, by its type and number.
type Name = (Kind, usize);

enum Number {
    Literal(i64),
    Variable(usize),
    Size(Name),
    /// The element at a place that the array has, or the other number if it is empty.
    Near(Name, Box<Number>),
    /// The element at this place, which may not be there.
    At(Name, Box<Number>),
    Or(usize, Box<Number>, i64),
    Add(Box<Number>, Box<Number>),
    Length(Box<Text>),
    /// The same as `Near` for the numbers in the message.
    Sent(Box<Number>),
}

enum Text {
    Literal(&'static str),
    Variable(usize),
    Near(Name, Box<Number>),
    At(Name, Box<Number>),
    Or(usize, Box<Number>, Box<Text>),
    Join(Box<Text>, Box<Text>),
    Number(Box<Number>),
    /// The same for the names of the pairs.
    Sent(Box<Number>),
}

enum Value {
    Number(Number),
    Text(Text),
    Pair(Text, Number),
}

enum Statement {
    Number(usize, Number),
    Text(usize, Text),
    Add(Name, Value),
    /// At a place that the array has, if it has one.
    Put(Name, Number, Value),
    PutAt(Name, Number, Value),
    /// The last element goes to the first variable of its type.
    Pop(Name),
    New(Name, Vec<Value>),
    /// One that a function makes.
    Made(usize, Text, i64),
    Call(usize, usize, usize, usize, Text, i64),
    /// Variables of their own hold the place and a string.
    Repeat(i64, Vec<Statement>),
    Each(Name, Vec<Statement>),
    If(Number, Number, Vec<Statement>, Vec<Statement>),
    LeaveIf(Number, Number),
    NextIf(Number, Number),
    ThrowIf(Number, Number),
    Try(Vec<Statement>, Vec<Statement>),
    /// Something with the arrays of the state, and a number for it.
    Keep(Keep, Number),
}

#[derive(Clone, Copy)]
enum Keep {
    Add,
    Put,
    Pop,
    New,
    /// A copy of the array of numbers, and back.
    From(usize),
    To(usize),
    Read(usize),
    /// A loop that makes many strings and keeps some.
    Churn(i64),
}

#[derive(Clone, Copy, PartialEq)]
enum Round {
    Once,
    /// It calls itself last, with the same arrays or with its own.
    Same,
    Own,
}

struct Function {
    round: Round,
    body: Vec<Statement>,
}

pub struct Program {
    functions: Vec<Function>,
    body: Vec<Statement>,
    /// Whether it is a general actor, and whether its first array has to be made in a start step.
    pub general: bool,
    started: bool,
}

/// What the actor keeps.
#[derive(Clone, Default)]
pub struct State {
    turns: i64,
    a: Vec<i64>,
    marks: Vec<bool>,
    log: String,
}

/// A message.
pub struct Sent {
    pub n: i64,
    pub one: String,
    pub two: String,
    pub x: Vec<i64>,
    pub w: Vec<String>,
    pub p: Vec<(String, i64)>,
}

#[derive(Clone)]
struct Known {
    numbers: usize,
    texts: usize,
    functions: usize,
    in_loop: bool,
    in_try: bool,
    /// Arrays that a loop goes through, and the first ones of a function, which are not its own.
    locked: Vec<Name>,
    lent: bool,
    general: bool,
}

const LITERALS: [&str; 6] = ["", "a", "ä€", "some more of it", "-", "eight_by"];

fn known(functions: usize, lent: bool, general: bool) -> Known {
    Known {
        numbers: NUMBERS,
        texts: TEXTS,
        functions,
        in_loop: false,
        in_try: false,
        locked: Vec::new(),
        lent,
        general,
    }
}

pub fn program(random: &mut Random) -> Program {
    let general = random.one_in(2);
    let functions = (0..FUNCTIONS)
        .map(|index| Function {
            round: [Round::Once, Round::Same, Round::Own][random.below(3)],
            body: statements(random, &known(index, true, false), 2),
        })
        .collect();
    Program {
        functions,
        body: statements(random, &known(FUNCTIONS, false, general), 3),
        general,
        started: general && random.one_in(3),
    }
}

fn kind(random: &mut Random) -> Kind {
    [Kind::Number, Kind::Text, Kind::Pair][random.below(3)]
}

fn number(random: &mut Random, known: &Known, depth: usize) -> Number {
    if depth == 0 {
        return match random.below(3) {
            0 => Number::Literal(random.below(40) as i64 - 10),
            _ => Number::Variable(random.below(known.numbers)),
        };
    }
    let inner = |random: &mut Random| Box::new(number(random, known, depth - 1));
    let array = random.below(ARRAYS);
    let numbers = if random.one_in(2) { Kind::Number } else { Kind::Pair };
    match random.below(9) {
        0 | 1 => Number::Add(inner(random), inner(random)),
        2 => Number::Size((kind(random), array)),
        3 | 4 => Number::Near((numbers, array), inner(random)),
        5 if known.in_try || random.one_in(12) => Number::At((numbers, array), inner(random)),
        6 => Number::Or(array, inner(random), random.below(9) as i64),
        8 if !known.lent => Number::Sent(inner(random)),
        7 => Number::Length(Box::new(text(random, known, depth - 1))),
        _ => number(random, known, 0),
    }
}

fn text(random: &mut Random, known: &Known, depth: usize) -> Text {
    if depth == 0 {
        return match random.below(3) {
            0 => Text::Literal(LITERALS[random.below(LITERALS.len())]),
            _ => Text::Variable(random.below(known.texts)),
        };
    }
    let depth = depth - 1;
    let array = random.below(ARRAYS);
    let texts = if random.one_in(2) { Kind::Text } else { Kind::Pair };
    match random.below(8) {
        0..=2 => Text::Join(Box::new(text(random, known, depth)), Box::new(text(random, known, depth))),
        3 | 4 => Text::Near((texts, array), Box::new(number(random, known, depth))),
        5 if known.in_try || random.one_in(12) => Text::At((texts, array), Box::new(number(random, known, depth))),
        6 => Text::Or(array, Box::new(number(random, known, depth)), Box::new(text(random, known, 0))),
        7 if !known.lent => Text::Sent(Box::new(number(random, known, depth))),
        _ => Text::Number(Box::new(number(random, known, depth))),
    }
}

fn value(random: &mut Random, known: &Known, kind: Kind) -> Value {
    match kind {
        Kind::Number => Value::Number(number(random, known, 2)),
        Kind::Text => Value::Text(text(random, known, 2)),
        Kind::Pair => Value::Pair(text(random, known, 1), number(random, known, 1)),
    }
}

fn statements(random: &mut Random, known: &Known, depth: usize) -> Vec<Statement> {
    (0..1 + random.below(5)).map(|_| statement(random, known, depth)).collect()
}

fn statement(random: &mut Random, known: &Known, depth: usize) -> Statement {
    let deeper = depth.saturating_sub(1);
    let (kind, array) = (kind(random), random.below(ARRAYS));
    let name = (kind, array);
    let free = |name: &Name| !known.locked.contains(name);
    let own = |name: &Name| free(name) && !(known.lent && name.1 == 0 && name.0 != Kind::Pair);
    let two = |random: &mut Random| (number(random, known, 1), number(random, known, 1));
    if known.general && random.one_in(4) {
        let keep = match random.below(9) {
            0 | 1 => Keep::Add,
            2 => Keep::Put,
            3 => Keep::Pop,
            4 => Keep::New,
            5 => Keep::From(array),
            6 if free(&(Kind::Number, array)) => Keep::To(array),
            7 => Keep::Churn([5, 40, 150][random.below(3)]),
            _ => Keep::Read(random.below(NUMBERS)),
        };
        return Statement::Keep(keep, number(random, known, 1));
    }
    match random.below(22) {
        0..=4 if free(&name) => Statement::Add(name, value(random, known, kind)),
        5 | 6 if free(&name) => Statement::Put(name, number(random, known, 1), value(random, known, kind)),
        7 if free(&name) && (known.in_try || random.one_in(8)) => {
            Statement::PutAt(name, number(random, known, 1), value(random, known, kind))
        }
        8 | 9 if free(&name) => Statement::Pop(name),
        10 if own(&name) => {
            let count = random.below(4);
            Statement::New(name, (0..count).map(|_| value(random, known, kind)).collect())
        }
        11 if own(&(Kind::Text, array)) => Statement::Made(array, text(random, known, 1), random.below(5) as i64),
        12 | 13 if known.functions > 0 => {
            let (numbers, texts) = (random.below(ARRAYS), random.below(ARRAYS));
            if !free(&(Kind::Number, numbers)) || !free(&(Kind::Text, texts)) {
                return Statement::Text(0, text(random, known, 1));
            }
            let (to, function) = (random.below(NUMBERS), random.below(known.functions));
            Statement::Call(to, function, numbers, texts, text(random, known, 1), random.below(5) as i64)
        }
        14 | 15 if depth > 0 => {
            let inside = Known {
                numbers: known.numbers + 1,
                texts: known.texts + 1,
                in_loop: true,
                ..known.clone()
            };
            Statement::Repeat([3, 9, 30, 90][random.below(4)], statements(random, &inside, deeper))
        }
        16 if depth > 0 => {
            let mut inside = Known {
                numbers: known.numbers + 1,
                texts: known.texts + 1,
                in_loop: true,
                ..known.clone()
            };
            inside.locked.push(name);
            Statement::Each(name, statements(random, &inside, deeper))
        }
        17 if depth > 0 => {
            let (one, other) = two(random);
            Statement::If(one, other, statements(random, known, deeper), statements(random, known, deeper))
        }
        18 if known.in_loop => {
            let (one, other) = two(random);
            if random.one_in(3) {
                Statement::LeaveIf(one, other)
            } else {
                Statement::NextIf(one, other)
            }
        }
        19 if depth > 0 => {
            let inside = Known {
                in_try: true,
                ..known.clone()
            };
            let body = statements(random, &inside, deeper);
            Statement::Try(body, statements(random, known, deeper))
        }
        20 if known.in_try => {
            let (one, other) = two(random);
            Statement::ThrowIf(one, other)
        }
        21 => Statement::Number(random.below(NUMBERS), number(random, known, 2)),
        _ => Statement::Text(random.below(TEXTS), text(random, known, 2)),
    }
}

// The program as text.

fn named((kind, at): Name) -> String {
    let letter = match kind {
        Kind::Number => 'x',
        Kind::Text => 'w',
        Kind::Pair => 'p',
    };
    format!("{letter}{at}")
}

impl Number {
    fn write(&self) -> String {
        match self {
            Number::Literal(number) if *number < 0 => format!("(0 - {})", -number),
            Number::Literal(number) => number.to_string(),
            Number::Variable(at) => format!("n{at}"),
            Number::Size(array) => format!("{}.size", named(*array)),
            Number::Near(array @ (Kind::Pair, _), at) => format!("near_number({}, {})", named(*array), at.write()),
            Number::Near(array, at) => format!("near({}, {})", named(*array), at.write()),
            Number::At(array @ (Kind::Pair, _), at) => format!("{}.get({}).number", named(*array), at.write()),
            Number::At(array, at) => format!("{}.get({})", named(*array), at.write()),
            Number::Or(array, at, other) => format!("x{array}.get_copy({}).unwrap_or({other})", at.write()),
            Number::Add(one, other) => format!("({} + {})", one.write(), other.write()),
            Number::Length(text) => format!("same({}).length", text.write()),
            Number::Sent(at) => format!("near(mail.value.x, {})", at.write()),
        }
    }
}

impl Text {
    fn write(&self) -> String {
        match self {
            Text::Literal(text) => format!("\"{text}\""),
            Text::Variable(at) => format!("t{at}"),
            Text::Near(array @ (Kind::Pair, _), at) => format!("near_name({}, {})", named(*array), at.write()),
            Text::Near(array, at) => format!("near_text({}, {})", named(*array), at.write()),
            Text::At(array @ (Kind::Pair, _), at) => format!("{}.get({}).text", named(*array), at.write()),
            Text::At(array, at) => format!("{}.get({})", named(*array), at.write()),
            Text::Or(array, at, other) => format!("w{array}.get_copy({}).unwrap_or({})", at.write(), other.write()),
            Text::Join(one, other) => format!("({} + {})", one.write(), other.write()),
            Text::Number(number) => format!("to_string({})", number.write()),
            Text::Sent(at) => format!("near_name(mail.value.p, {})", at.write()),
        }
    }
}

impl Value {
    fn write(&self) -> String {
        match self {
            Value::Number(number) => number.write(),
            Value::Text(text) => text.write(),
            Value::Pair(text, number) => format!("new Pair({}, {})", text.write(), number.write()),
        }
    }
}

fn write_all(code: &[Statement], out: &mut String, indent: usize, depth: usize) {
    for statement in code {
        write_one(statement, out, indent, depth);
    }
}

/// `depth` is how many loops there are around the statement.
fn write_one(statement: &Statement, out: &mut String, indent: usize, depth: usize) {
    let space = "  ".repeat(indent);
    let less = |one: &Number, other: &Number| format!("if {} < {}", one.write(), other.write());
    let line = match statement {
        // Nothing may be set from itself alone.
        Statement::Number(at, Number::Variable(same)) if at == same => format!("set n{at} <- n{at} + 0;"),
        Statement::Text(at, Text::Variable(same)) if at == same => format!("set t{at} <- t{at} + \"\";"),
        Statement::Number(at, number) => format!("set n{at} <- {};", number.write()),
        Statement::Text(at, text) => format!("set t{at} <- {};", text.write()),
        Statement::Add(array, value) => format!("{}.add({});", named(*array), value.write()),
        Statement::Put(array, at, value) => {
            let name = named(*array);
            format!(
                "if {name}.size > 0 {{ {name}.set(Integer.mod({}, {name}.size), {}); }}",
                at.write(),
                value.write()
            )
        }
        Statement::PutAt(array, at, value) => format!("{}.set({}, {});", named(*array), at.write(), value.write()),
        Statement::Pop(array) => {
            let some = match array.0 {
                Kind::Number => "set n0 <- last;",
                Kind::Text => "set t0 <- last;",
                Kind::Pair => "set n0 <- last.number; set t0 <- last.text;",
            };
            format!(
                "do match {}.pop() over on Some(last) -> {{ {some} }} on None -> {{ set n1 <- 0; }} end",
                named(*array)
            )
        }
        Statement::New(array, values) => {
            let values: Vec<String> = values.iter().map(Value::write).collect();
            format!("set {} <- [{}];", named(*array), values.join(", "))
        }
        Statement::Made(array, text, count) => format!("set w{array} <- made({}, {count});", text.write()),
        Statement::Call(to, function, numbers, texts, text, n) => format!(
            // The string is found first, because it may come from an array that is lent.
            "set given_on <- {}; set n{to} <- f{function}(borrow! mut x{numbers}, borrow! mut w{texts}, given_on, {n});",
            text.write()
        ),
        Statement::Keep(keep, number) => {
            let write = |code: &str| format!("self.handle_state(critical-write |s| -> {{ {code} }});");
            let pop =
                "do match s.a.pop() over on Some(last) -> { set s.log <- to_string(last); } on None -> { set s.log <- \"none\"; } end";
            let keep = match keep {
                Keep::Add => write("s.a.add(kept_on); s.marks.add(kept_on > 5);"),
                Keep::Put => write("if s.a.size > 0 { s.a.set(Integer.mod(kept_on, s.a.size), kept_on); }"),
                Keep::Pop => write(pop),
                Keep::New => write("set s.a <- [kept_on, 7];"),
                Keep::From(at) => write(&format!("set s.a <- copied(x{at});")),
                Keep::To(at) => format!("set x{at} <- self.handle_state(critical-read |s| -> copied(s.a));"),
                Keep::Read(to) => format!("set n{to} <- self.handle_state(critical-read |s| -> near(s.a, kept_on) + s.marks.size);"),
                Keep::Churn(rounds) => write(&format!(
                    "for (let int i = 0; i < {rounds}; i++) {{ val String line = \"some_more_of_it\" + to_string(i + kept_on); \
                     if Integer.mod(i, 7) == 0 {{ s.a.add(line.length + i); set s.log <- line; }} if s.a.size > 12 {{ {pop} }} }}"
                )),
            };
            format!("set kept_on <- {}; {keep}", number.write())
        }
        Statement::LeaveIf(one, other) => format!("{} {{ break; }}", less(one, other)),
        Statement::NextIf(one, other) => format!("{} {{ continue; }}", less(one, other)),
        Statement::ThrowIf(one, other) => format!("{} {{ throw new Error(\"no\"); }}", less(one, other)),
        Statement::Repeat(rounds, body) => {
            let (n, t) = (NUMBERS + depth, TEXTS + depth);
            writeln!(out, "{space}for (let int n{n} = 0; n{n} < {rounds}; n{n}++) {{").unwrap();
            writeln!(out, "{space}  let String t{t} = \"r\" + to_string(n{n});").unwrap();
            write_all(body, out, indent + 1, depth + 1);
            "}".into()
        }
        Statement::Each(array, body) => {
            let (n, t) = (NUMBERS + depth, TEXTS + depth);
            writeln!(out, "{space}for (const e{indent} of {}) {{", named(*array)).unwrap();
            let (number, text) = match array.0 {
                Kind::Number => (format!("e{indent}"), format!("to_string(e{indent})")),
                Kind::Text => (format!("e{indent}.length"), format!("e{indent}")),
                Kind::Pair => (format!("e{indent}.number"), format!("e{indent}.text")),
            };
            writeln!(out, "{space}  val int n{n} = {number};\n{space}  val String t{t} = {text};").unwrap();
            write_all(body, out, indent + 1, depth + 1);
            "}".into()
        }
        Statement::If(one, other, yes, no) => {
            writeln!(out, "{space}{} {{", less(one, other)).unwrap();
            write_all(yes, out, indent + 1, depth);
            writeln!(out, "{space}}} else {{").unwrap();
            write_all(no, out, indent + 1, depth);
            "}".into()
        }
        Statement::Try(body, catch) => {
            writeln!(out, "{space}try {{").unwrap();
            write_all(body, out, indent + 1, depth);
            writeln!(out, "{space}}} catch (c{indent}) {{").unwrap();
            write_all(catch, out, indent + 1, depth);
            "}".into()
        }
    };
    writeln!(out, "{space}{line}").unwrap();
}

const HEAD: &str = r#"define class Pair as
  pub val String text;
  pub val int number;
end
define class Answer as
  pub val String one;
  pub val int n;
  pub val String two;
  pub val Array<int> x;
  pub val Array<String> w;
  pub val Array<Pair> p;
  pub val Array<int> a;
  pub val Array<bool> marks;
  pub val String log;
end
fnc copied(Array<int> all): Array<int> { let mut Array<int> out = []; for (const one of all) { out.add(one); } return out; }
fnc copied_marks(Array<bool> all): Array<bool> { let mut Array<bool> out = []; for (const one of all) { out.add(one); } return out; }
fnc same(String text): String { return text; }
fnc near(Array<int> all, int at): int { if all.size == 0 { return at; } return all.get(Integer.mod(at, all.size)); }
fnc near_number(Array<Pair> all, int at): int { if all.size == 0 { return at; } return all.get(Integer.mod(at, all.size)).number; }
fnc near_text(Array<String> all, int at): String { if all.size == 0 { return ""; } return all.get(Integer.mod(at, all.size)); }
fnc near_name(Array<Pair> all, int at): String { if all.size == 0 { return ""; } return all.get(Integer.mod(at, all.size)).text; }
fnc made(String text, int count): Array<String> {
  let mut Array<String> out = [text];
  for (let int i = 0; i < count; i++) { out.add(text + to_string(i)); }
  return out;
}
fnc shown(Array<int> x, Array<String> w, Array<Pair> p): String {
  let String out = "";
  for (const n of x) { set out <- out + to_string(n) + ","; }
  for (const t of w) { set out <- out + t + ";"; }
  for (const one of p) { set out <- out + one.text + "=" + to_string(one.number) + ";"; }
  return out;
}
"#;

const OWN: &str = "  let String given_on = \"\";\n  let mut Array<int> x1 = [n0, 2];\n  let mut Array<String> w1 = [t0];\n  let mut Array<Pair> p1 = [new Pair(t1, n0)];\n";

const FIELDS: &str = "  pub val int n;\n  pub val String one;\n  pub val String two;\n  pub val Array<int> x;\n  pub val Array<String> w;\n  pub val Array<Pair> p;\n";

impl Program {
    pub fn source(&self) -> String {
        let mut out = HEAD.to_string();
        for (index, function) in self.functions.iter().enumerate() {
            writeln!(
                out,
                "fnc f{index}(mut Array<int> x0, mut Array<String> w0, String given, int n): int {{\n  \
                 if n <= 0 {{ return x0.size; }}\n  \
                 let int n0 = n;\n  let int n1 = 1;\n  let int n2 = 2;\n  let String t0 = given;\n  let String t1 = given + \"!\";\n  let mut Array<Pair> p0 = [];\n{OWN}"
            )
            .unwrap();
            write_all(&function.body, &mut out, 1, 0);
            let result = match function.round {
                Round::Once => "n0 + n1 + n2 + p0.size".to_string(),
                Round::Same => format!("f{index}(borrow! mut x0, borrow! mut w0, t0, n - 1)"),
                Round::Own => format!("f{index}(borrow! mut x1, borrow! mut w1, t1, n - 1)"),
            };
            writeln!(out, "  return {result};\n}}").unwrap();
        }
        let (ask, actor) = match self.general {
            true => (
                format!("define class Ask as\n{FIELDS}  pub val ActorRef<Out> out;\nend"),
                "define serial actor Out as receive(ActorMail<Answer> mail): void { return; } end\ndefine serial actor A as",
            ),
            false => (
                format!("define class Ask implements UnaryRequest<Answer> as\n{FIELDS}end"),
                "define serial actor A receives Ask sends Answer as",
            ),
        };
        let fields = match (self.general, self.started) {
            (true, true) => " let Array<int> a = [3, 4]; let Array<bool> marks = []; let String log = \"\";",
            (true, false) => " let Array<int> a = []; let Array<bool> marks = []; let String log = \"\";",
            _ => "",
        };
        writeln!(
            out,
            "{ask}\n{actor}\n  state {{ let int turns = 0;{fields} }}\n  \
             receive(ActorMail<Ask> mail): void using state.read, state.write {{\n  self.handle_state(critical-write |s| -> {{ s.turns += 1; }});\n  \
             let int n0 = mail.value.n;\n  let int n1 = 1;\n  let int n2 = 2;\n  let String t0 = mail.value.one;\n  let String t1 = mail.value.two;\n  \
             let int kept_on = 0;\n  let mut Array<int> x0 = [];\n  for (const one of mail.value.x) {{ x0.add(one); }}\n  \
             let mut Array<String> w0 = [];\n  for (const one of mail.value.w) {{ w0.add(one); }}\n  \
             let mut Array<Pair> p0 = [];\n  for (const one of mail.value.p) {{ p0.add(new Pair(one.text, one.number)); }}\n{OWN}"
        )
        .unwrap();
        write_all(&self.body, &mut out, 1, 0);
        out += "  val int turns = self.handle_state(critical-read |s| -> s.turns);\n  \
                val String first = shown(x0, w0, p0) + \"|\" + shown(x1, w1, p1);\n  \
                val String last = t0 + \"/\" + t1;\n  val int sum = n0 + n1 + n2 + 1000 * turns;\n";
        out += match self.general {
            true => {
                "  val Array<int> a = self.handle_state(critical-read |s| -> copied(s.a));\n  \
                 val Array<bool> marks = self.handle_state(critical-read |s| -> copied_marks(s.marks));\n  \
                 val String log = self.handle_state(critical-read |s| -> s.log);\n  \
                 mail.value.out.send(new Answer(first, sum, last, take! x1, take! w1, take! p1, take! a, take! marks, log));\n"
            }
            false => "  mail.respond_with(new Answer(first, sum, last, take! x1, take! w1, take! p1, [], [], \"\")).unwrap();\n",
        };
        out += "  }\nend\npub fnc main(): int { return 0; }\n";
        out
    }

    /// What the actor has before its first message.
    pub fn first(&self) -> State {
        State {
            a: if self.started { vec![3, 4] } else { vec![] },
            ..State::default()
        }
    }

    /// The answer. `Err` says that the turn fails, and nothing that this is not clear. Only a good turn changes the state.
    pub fn turn(&self, sent: &Sent, state: &mut State) -> Option<Result<Vec<Item>, ()>> {
        let mut run = Run {
            program: self,
            sent,
            state: state.clone(),
            steps: 0,
        };
        run.state.turns += 1;
        let mut scope = Scope::new(sent.n, sent.one.clone(), sent.two.clone(), sent.x.clone(), sent.w.clone());
        scope.p[0].clone_from(&sent.p);
        match run.all(&self.body, &mut scope) {
            Ok(()) => {}
            Err(Exit::Thrown) => return Some(Err(())),
            Err(_) => return None,
        }
        let shown = |at: usize| {
            let numbers = scope.x[at].iter().map(|number| format!("{number},"));
            let texts = scope.w[at].iter().map(|text| format!("{text};"));
            let pairs = scope.p[at].iter().map(|(text, number)| format!("{text}={number};"));
            numbers.chain(texts).chain(pairs).collect::<String>()
        };
        *state = run.state;
        let pairs = |(text, number): &(String, i64)| [Item::from(text.clone()), Item::from(*number)];
        let marks: Vec<i64> = state.marks.iter().map(|mark| i64::from(*mark)).collect();
        Some(Ok(vec![
            format!("{}|{}", shown(0), shown(1)).into(),
            (scope.numbers[..NUMBERS].iter().sum::<i64>() + 1000 * state.turns).into(),
            format!("{}/{}", scope.texts[0], scope.texts[1]).into(),
            scope.x[1].as_slice().into(),
            scope.w[1].as_slice().into(),
            Item::Array(scope.p[1].iter().flat_map(pairs).collect()),
            state.a.as_slice().into(),
            marks.as_slice().into(),
            state.log.clone().into(),
        ]))
    }
}

// What it means.

enum Exit {
    Leave,
    Next,
    Thrown,
    Unclear,
}

struct Scope {
    numbers: Vec<i64>,
    texts: Vec<String>,
    x: [Vec<i64>; ARRAYS],
    w: [Vec<String>; ARRAYS],
    p: [Vec<(String, i64)>; ARRAYS],
}

impl Scope {
    fn new(n: i64, one: String, two: String, x: Vec<i64>, w: Vec<String>) -> Scope {
        Scope {
            x: [x, vec![n, 2]],
            w: [w, vec![one.clone()]],
            p: [vec![], vec![(two.clone(), n)]],
            numbers: vec![n, 1, 2],
            texts: vec![one, two],
        }
    }

    fn size(&self, (kind, at): Name) -> usize {
        match kind {
            Kind::Number => self.x[at].len(),
            Kind::Text => self.w[at].len(),
            Kind::Pair => self.p[at].len(),
        }
    }

    fn number(&self, (kind, at): Name, place: usize) -> i64 {
        match kind {
            Kind::Pair => self.p[at][place].1,
            _ => self.x[at][place],
        }
    }

    fn text(&self, (kind, at): Name, place: usize) -> String {
        match kind {
            Kind::Pair => self.p[at][place].0.clone(),
            _ => self.w[at][place].clone(),
        }
    }

    fn inside(&self, array: Name, place: i64) -> Result<usize, Exit> {
        let inside = usize::try_from(place).ok().filter(|place| *place < self.size(array));
        inside.ok_or(Exit::Thrown)
    }
}

enum Found {
    Number(i64),
    Text(String),
    Pair(String, i64),
}

/// As the function of this name in the program.
fn near(all: &[i64], at: i64) -> i64 {
    match all.len() {
        0 => at,
        size => all[at.rem_euclid(size as i64) as usize],
    }
}

struct Run<'a> {
    program: &'a Program,
    sent: &'a Sent,
    state: State,
    steps: usize,
}

impl Run<'_> {
    fn number(&mut self, number: &Number, scope: &Scope) -> Result<i64, Exit> {
        Ok(match number {
            Number::Literal(number) => *number,
            Number::Variable(at) => scope.numbers[*at],
            Number::Size(array) => scope.size(*array) as i64,
            Number::Near(array, at) => {
                let (at, size) = (self.number(at, scope)?, scope.size(*array));
                if size == 0 {
                    at
                } else {
                    scope.number(*array, at.rem_euclid(size as i64) as usize)
                }
            }
            Number::At(array, at) => {
                let at = self.number(at, scope)?;
                scope.number(*array, scope.inside(*array, at)?)
            }
            Number::Or(array, at, other) => {
                let at = self.number(at, scope)?;
                let place = scope.inside((Kind::Number, *array), at);
                place.map_or(*other, |place| scope.x[*array][place])
            }
            Number::Add(one, other) => {
                let (one, other) = (self.number(one, scope)?, self.number(other, scope)?);
                one.checked_add(other).ok_or(Exit::Unclear)?
            }
            Number::Length(text) => self.text(text, scope)?.chars().count() as i64,
            Number::Sent(at) => near(&self.sent.x, self.number(at, scope)?),
        })
    }

    fn text(&mut self, text: &Text, scope: &Scope) -> Result<String, Exit> {
        let found = match text {
            Text::Literal(text) => text.to_string(),
            Text::Variable(at) => scope.texts[*at].clone(),
            Text::Near(array, at) => {
                let (at, size) = (self.number(at, scope)?, scope.size(*array));
                if size == 0 {
                    String::new()
                } else {
                    scope.text(*array, at.rem_euclid(size as i64) as usize)
                }
            }
            Text::At(array, at) => {
                let at = self.number(at, scope)?;
                scope.text(*array, scope.inside(*array, at)?)
            }
            Text::Or(array, at, other) => {
                let at = self.number(at, scope)?;
                let other = self.text(other, scope)?;
                let place = scope.inside((Kind::Text, *array), at);
                place.map_or(other, |place| scope.w[*array][place].clone())
            }
            Text::Join(one, other) => self.text(one, scope)? + &self.text(other, scope)?,
            Text::Number(number) => self.number(number, scope)?.to_string(),
            Text::Sent(at) => {
                let (at, all) = (self.number(at, scope)?, &self.sent.p);
                match all.len() {
                    0 => String::new(),
                    size => all[at.rem_euclid(size as i64) as usize].0.clone(),
                }
            }
        };
        if found.len() > LONGEST { Err(Exit::Unclear) } else { Ok(found) }
    }

    fn value(&mut self, value: &Value, scope: &Scope) -> Result<Found, Exit> {
        Ok(match value {
            Value::Number(number) => Found::Number(self.number(number, scope)?),
            Value::Text(text) => Found::Text(self.text(text, scope)?),
            Value::Pair(text, number) => Found::Pair(self.text(text, scope)?, self.number(number, scope)?),
        })
    }

    fn call(&mut self, index: usize, x: &mut Vec<i64>, w: &mut Vec<String>, text: String, n: i64) -> Result<i64, Exit> {
        if n <= 0 {
            return Ok(x.len() as i64);
        }
        let function = &self.program.functions[index];
        let mut scope = Scope::new(n, text.clone(), text + "!", std::mem::take(x), std::mem::take(w));
        let done = self.all(&function.body, &mut scope);
        let Scope {
            x: [first, mut own],
            w: [second, mut own_texts],
            numbers,
            texts,
            p,
        } = scope;
        // The caller sees what happened even if this throws.
        (*x, *w) = (first, second);
        done?;
        match function.round {
            Round::Once => Ok(numbers[..NUMBERS].iter().sum::<i64>() + p[0].len() as i64),
            Round::Same => self.call(index, x, w, texts[0].clone(), n - 1),
            Round::Own => self.call(index, &mut own, &mut own_texts, texts[1].clone(), n - 1),
        }
    }

    fn keep(&mut self, keep: Keep, number: i64, scope: &mut Scope) -> Result<(), Exit> {
        let state = &mut self.state;
        let pop = |state: &mut State| state.log = state.a.pop().map_or("none".into(), |last| last.to_string());
        match keep {
            Keep::Add => {
                state.a.push(number);
                state.marks.push(number > 5);
            }
            Keep::Put => {
                if !state.a.is_empty() {
                    let at = number.rem_euclid(state.a.len() as i64);
                    state.a[at as usize] = number;
                }
            }
            Keep::Pop => pop(state),
            Keep::New => state.a = vec![number, 7],
            Keep::From(at) => state.a.clone_from(&scope.x[at]),
            Keep::To(at) => scope.x[at].clone_from(&state.a),
            Keep::Read(to) => scope.numbers[to] = near(&state.a, number).checked_add(state.marks.len() as i64).ok_or(Exit::Unclear)?,
            Keep::Churn(rounds) => {
                for i in 0..rounds {
                    let line = format!("some_more_of_it{}", number.checked_add(i).ok_or(Exit::Unclear)?);
                    if i % 7 == 0 {
                        state.a.push(line.len() as i64 + i);
                        state.log = line;
                    }
                    if state.a.len() > 12 {
                        pop(state);
                    }
                }
            }
        }
        if state.a.len().max(state.marks.len()) > MOST {
            return Err(Exit::Unclear);
        }
        Ok(())
    }

    fn all(&mut self, code: &[Statement], scope: &mut Scope) -> Result<(), Exit> {
        code.iter().try_for_each(|statement| self.one(statement, scope))
    }

    fn less(&mut self, one: &Number, other: &Number, scope: &Scope) -> Result<bool, Exit> {
        Ok(self.number(one, scope)? < self.number(other, scope)?)
    }

    /// One round of a loop, with its own number and string. Says whether the loop ends.
    fn round(&mut self, body: &[Statement], number: i64, text: String, scope: &mut Scope) -> Result<bool, Exit> {
        let (numbers, texts) = (scope.numbers.len(), scope.texts.len());
        scope.numbers.push(number);
        scope.texts.push(text);
        let done = self.all(body, scope);
        scope.numbers.truncate(numbers);
        scope.texts.truncate(texts);
        match done {
            Ok(()) | Err(Exit::Next) => Ok(false),
            Err(Exit::Leave) => Ok(true),
            Err(exit) => Err(exit),
        }
    }

    fn put(&mut self, (kind, at): Name, place: usize, found: Found, scope: &mut Scope) {
        match (kind, found) {
            (Kind::Number, Found::Number(number)) => scope.x[at][place] = number,
            (Kind::Text, Found::Text(text)) => scope.w[at][place] = text,
            (Kind::Pair, Found::Pair(text, number)) => scope.p[at][place] = (text, number),
            _ => unreachable!("another type"),
        }
    }

    fn add(&mut self, (kind, at): Name, found: Found, scope: &mut Scope) -> Result<(), Exit> {
        match (kind, found) {
            (Kind::Number, Found::Number(number)) => scope.x[at].push(number),
            (Kind::Text, Found::Text(text)) => scope.w[at].push(text),
            (Kind::Pair, Found::Pair(text, number)) => scope.p[at].push((text, number)),
            _ => unreachable!("another type"),
        }
        if scope.size((kind, at)) > MOST {
            Err(Exit::Unclear)
        } else {
            Ok(())
        }
    }

    fn one(&mut self, statement: &Statement, scope: &mut Scope) -> Result<(), Exit> {
        self.steps += 1;
        if self.steps > 20_000 {
            return Err(Exit::Unclear);
        }
        match statement {
            Statement::Number(at, number) => scope.numbers[*at] = self.number(number, scope)?,
            Statement::Text(at, text) => scope.texts[*at] = self.text(text, scope)?,
            Statement::Add(array, value) => {
                let found = self.value(value, scope)?;
                self.add(*array, found, scope)?;
            }
            Statement::Put(array, at, value) => {
                let size = scope.size(*array) as i64;
                if size > 0 {
                    let at = self.number(at, scope)?.rem_euclid(size);
                    let found = self.value(value, scope)?;
                    self.put(*array, at as usize, found, scope);
                }
            }
            Statement::PutAt(array, at, value) => {
                let at = self.number(at, scope)?;
                let found = self.value(value, scope)?;
                let at = scope.inside(*array, at)?;
                self.put(*array, at, found, scope);
            }
            Statement::Pop((kind, at)) => {
                let (number, text) = match kind {
                    Kind::Number => (scope.x[*at].pop(), None),
                    Kind::Text => (None, scope.w[*at].pop()),
                    Kind::Pair => scope.p[*at].pop().map(|(text, number)| (number, text)).unzip(),
                };
                if number.is_none() && text.is_none() {
                    scope.numbers[1] = 0;
                }
                scope.numbers[0] = number.unwrap_or(scope.numbers[0]);
                if let Some(text) = text {
                    scope.texts[0] = text;
                }
            }
            Statement::New(array, values) => {
                let found = values.iter().map(|value| self.value(value, scope)).collect::<Result<Vec<_>, _>>()?;
                match array {
                    (Kind::Number, at) => scope.x[*at].clear(),
                    (Kind::Text, at) => scope.w[*at].clear(),
                    (Kind::Pair, at) => scope.p[*at].clear(),
                }
                for found in found {
                    self.add(*array, found, scope)?;
                }
            }
            Statement::Made(array, text, count) => {
                let text = self.text(text, scope)?;
                let rest = (0..*count).map(|at| format!("{text}{at}"));
                scope.w[*array] = [text.clone()].into_iter().chain(rest).collect();
            }
            Statement::Call(to, function, numbers, texts, text, n) => {
                let text = self.text(text, scope)?;
                let (mut x, mut w) = (std::mem::take(&mut scope.x[*numbers]), std::mem::take(&mut scope.w[*texts]));
                let found = self.call(*function, &mut x, &mut w, text, *n);
                (scope.x[*numbers], scope.w[*texts]) = (x, w);
                scope.numbers[*to] = found?;
            }
            Statement::Repeat(rounds, body) => {
                for round in 0..*rounds {
                    if self.round(body, round, format!("r{round}"), scope)? {
                        break;
                    }
                }
            }
            Statement::Each(array, body) => {
                for at in 0..scope.size(*array) {
                    let (number, text) = match array.0 {
                        Kind::Number => (scope.number(*array, at), scope.number(*array, at).to_string()),
                        Kind::Text => (scope.text(*array, at).chars().count() as i64, scope.text(*array, at)),
                        Kind::Pair => (scope.number(*array, at), scope.text(*array, at)),
                    };
                    if self.round(body, number, text, scope)? {
                        break;
                    }
                }
            }
            Statement::If(one, other, yes, no) => {
                let chosen = if self.less(one, other, scope)? { yes } else { no };
                self.all(chosen, scope)?;
            }
            Statement::LeaveIf(one, other) => {
                if self.less(one, other, scope)? {
                    return Err(Exit::Leave);
                }
            }
            Statement::NextIf(one, other) => {
                if self.less(one, other, scope)? {
                    return Err(Exit::Next);
                }
            }
            Statement::Keep(keep, number) => {
                let number = self.number(number, scope)?;
                self.keep(*keep, number, scope)?;
            }
            Statement::ThrowIf(one, other) => {
                if self.less(one, other, scope)? {
                    return Err(Exit::Thrown);
                }
            }
            Statement::Try(body, catch) => match self.all(body, scope) {
                Err(Exit::Thrown) => self.all(catch, scope)?,
                other => other?,
            },
        }
        Ok(())
    }
}
