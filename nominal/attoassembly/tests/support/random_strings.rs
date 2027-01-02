//! Random programs that make, keep and lose strings, and what they must answer.
//!
//! There are strings in variables, objects, `Option`s, the state and the arguments of functions, and loops that change all of
//! them. Errors carry strings through functions and cleanups to a `catch`. The turn has little memory, so a string that is
//! moved wrongly or not at all gives another answer.
use super::random_numbers::Random;
use std::fmt::Write;

/// Longer ones could rightly need more memory than there is, so such a turn says nothing.
const LONGEST: usize = 120;
/// Variables of each type that always exist. Loops declare more.
const VARIABLES: usize = 3;
const FUNCTIONS: usize = 3;

enum Text {
    Literal(&'static str),
    Variable(usize),
    /// The string of an object, and the one of an `Option` or another.
    Object(usize),
    Maybe(usize, Box<Text>),
    Join(Box<Text>, Box<Text>),
    Number(Box<Number>),
    Truth(Box<Truth>),
    Replace(Box<Text>, &'static str, Box<Text>),
    Choose(Box<Truth>, Box<Text>, Box<Text>),
    Call(usize, Box<Text>, i64),
    /// What a caught error says, and the field that only some have.
    Message(usize),
    Note(usize),
}

enum Number {
    Literal(i64),
    Variable(usize),
    Object(usize),
    Length(Box<Text>),
    Code(usize),
    Size(usize),
    Add(Box<Number>, Box<Number>),
}

enum Truth {
    Same(bool, Text, Text),
    Starts(Text, Text),
    Contains(Text, Text),
    Less(Number, Number),
}

enum Statement {
    Text(usize, Text),
    Number(usize, Number),
    Object(usize, Text, Number),
    Maybe(usize, Option<Text>),
    Keep(usize, Text),
    Recall(usize, usize),
    If(Truth, Vec<Statement>, Vec<Statement>),
    /// A loop with a string of its own that starts as this.
    Repeat(usize, i64, Text, Vec<Statement>),
    LeaveIf(Truth),
    NextIf(Truth),
    /// The number of the error, and whether what catches it throws it again at the end.
    Try(usize, Vec<Statement>, Vec<Statement>, bool),
    /// The same with a part for the errors that have a note.
    Sort(usize, Vec<Statement>, Vec<Statement>, Vec<Statement>),
    Finally(Vec<Statement>, Vec<Statement>),
    ThrowIf(Truth, Mistake),
    /// The remainder, which there is not if the second number is 0.
    Divide(usize, Number, Number),
    /// What a function gives or throws.
    Trap(usize, usize, Text, i64),
    /// Only in the actor: what it answers so far.
    Reply(Text),
}

enum Mistake {
    Plain(Text),
    Note(Text, Text, Number),
}

/// A function of a string and a number. One that goes round gives the next string to itself.
struct Function {
    goes_round: bool,
    body: Vec<Statement>,
    result: Text,
}

pub struct Program {
    functions: Vec<Function>,
    first: [&'static str; 2],
    body: Vec<Statement>,
}

#[derive(Clone, Default)]
struct Scope {
    texts: Vec<String>,
    numbers: Vec<i64>,
    objects: Vec<(String, i64)>,
    maybes: Vec<Option<String>>,
    errors: Vec<Error>,
}

#[derive(Clone)]
struct Error {
    message: String,
    code: i64,
    note: Option<(String, i64)>,
}

impl Error {
    fn of(message: &str, code: i64) -> Error {
        let (message, note) = (message.into(), None);
        Error { message, code, note }
    }
}

/// What a statement may name.
#[derive(Clone, Copy)]
struct Known {
    texts: usize,
    numbers: usize,
    /// Functions before this one.
    functions: usize,
    actor: bool,
    in_loop: bool,
    in_try: bool,
    in_cleanup: bool,
    /// Errors that were caught around it, and the last of them if it has a note.
    errors: usize,
    note: Option<usize>,
}

const LITERALS: [&str; 10] = ["", "a", "ab", "b", "ä€", "-", "a longer one of many", "0", "aba", "_eight__"];

enum Exit {
    Leave,
    Next,
    Thrown(Error),
    /// A second error while the first was on its way. Nothing in an actor catches that.
    Panicked,
    /// A string became too long, or the turn took too many steps.
    Unclear,
}

pub fn program(random: &mut Random) -> Program {
    let known = |functions, actor| Known {
        texts: VARIABLES,
        numbers: VARIABLES,
        functions,
        actor,
        in_loop: false,
        // Some functions throw what they do not catch.
        in_try: !actor && functions != 1,
        in_cleanup: false,
        errors: 0,
        note: None,
    };
    let functions = (0..FUNCTIONS)
        .map(|index| Function {
            goes_round: random.one_in(2),
            body: statements(random, known(index, false), 2),
            result: text(random, known(index, false), 1),
        })
        .collect();
    Program {
        functions,
        first: [LITERALS[random.below(10)], ""],
        body: statements(random, known(FUNCTIONS, true), 3),
    }
}

fn text(random: &mut Random, known: Known, depth: usize) -> Text {
    let literal = |random: &mut Random| LITERALS[random.below(LITERALS.len())];
    if depth == 0 {
        return match random.below(3) {
            0 => Text::Literal(literal(random)),
            1 => Text::Object(random.below(VARIABLES)),
            _ => Text::Variable(random.below(known.texts)),
        };
    }
    let depth = depth - 1;
    let inner = |random: &mut Random| Box::new(text(random, known, depth));
    match random.below(13) {
        11 if known.errors > 0 => Text::Message(random.below(known.errors)),
        12 if known.note.is_some() => Text::Note(known.note.expect("one")),
        12 if known.errors > 0 => Text::Message(known.errors - 1),
        0..=3 => Text::Join(inner(random), inner(random)),
        4 => Text::Number(Box::new(number(random, known, depth))),
        5 => Text::Truth(Box::new(truth(random, known, depth))),
        6 => {
            let old = LITERALS[1 + random.below(LITERALS.len() - 1)];
            Text::Replace(inner(random), old, inner(random))
        }
        7 => {
            // The language wants no calls in there.
            let known = Known { functions: 0, ..known };
            let mut arm = || Box::new(text(random, known, depth));
            let (yes, no) = (arm(), arm());
            Text::Choose(Box::new(truth(random, known, depth)), yes, no)
        }
        8 if known.functions > 0 => Text::Call(random.below(known.functions), inner(random), random.below(6) as i64),
        9 => Text::Maybe(random.below(VARIABLES), inner(random)),
        _ => text(random, known, 0),
    }
}

fn number(random: &mut Random, known: Known, depth: usize) -> Number {
    match random.below(if depth == 0 { 3 } else { 7 }) {
        5 if known.errors > 0 => Number::Code(random.below(known.errors)),
        6 if known.note.is_some() => Number::Size(known.note.expect("one")),
        0 => Number::Literal(random.below(2000) as i64 - 1000),
        1 => Number::Variable(random.below(known.numbers)),
        2 => Number::Object(random.below(VARIABLES)),
        3 => Number::Length(Box::new(text(random, known, depth - 1))),
        _ => Number::Add(
            Box::new(number(random, known, depth - 1)),
            Box::new(number(random, known, depth - 1)),
        ),
    }
}

fn truth(random: &mut Random, known: Known, depth: usize) -> Truth {
    let mut one = || text(random, known, depth);
    let (first, second) = (one(), one());
    match random.below(5) {
        0 => Truth::Same(true, first, second),
        1 => Truth::Same(false, first, second),
        2 => Truth::Starts(first, second),
        3 => Truth::Contains(first, second),
        _ => Truth::Less(number(random, known, depth), number(random, known, depth)),
    }
}

fn statements(random: &mut Random, known: Known, depth: usize) -> Vec<Statement> {
    (0..1 + random.below(4)).map(|_| statement(random, known, depth)).collect()
}

fn statement(random: &mut Random, known: Known, depth: usize) -> Statement {
    let variable = random.below(VARIABLES);
    let deeper = depth.saturating_sub(1);
    let inside_try = Known { in_try: true, ..known };
    let caught = Known {
        errors: known.errors + 1,
        note: None,
        ..known
    };
    match random.below(25) {
        0..=3 => Statement::Text(variable, text(random, known, 2)),
        4 => Statement::Number(variable, number(random, known, 2)),
        5 => Statement::Object(variable, text(random, known, 1), number(random, known, 1)),
        6 => Statement::Maybe(variable, (random.below(3) > 0).then(|| text(random, known, 1))),
        7 | 8 if known.actor => Statement::Keep(random.below(2), text(random, known, 1)),
        9 if known.actor => Statement::Recall(variable, random.below(2)),
        10 if depth > 0 => {
            let condition = truth(random, known, 1);
            Statement::If(condition, statements(random, known, deeper), statements(random, known, deeper))
        }
        11..=13 if depth > 0 => {
            let inside = Known {
                texts: known.texts + 1,
                numbers: known.numbers + 1,
                in_loop: true,
                ..known
            };
            let rounds = [3, 7, 20, 60][random.below(4)];
            Statement::Repeat(known.texts, rounds, text(random, known, 1), statements(random, inside, deeper))
        }
        14 if known.in_loop => Statement::LeaveIf(truth(random, known, 1)),
        15 if known.in_loop => Statement::NextIf(truth(random, known, 1)),
        16 if depth > 0 => {
            let body = statements(random, inside_try, deeper);
            Statement::Try(
                known.errors,
                body,
                statements(random, caught, deeper),
                known.in_try && random.one_in(3),
            )
        }
        18 if depth > 0 => {
            let note = Known {
                note: Some(known.errors),
                ..caught
            };
            let body = statements(random, inside_try, deeper);
            let noted = statements(random, note, deeper);
            Statement::Sort(known.errors, body, noted, statements(random, caught, deeper))
        }
        19 if depth > 0 => {
            let body = statements(random, known, deeper);
            let cleanup = Known {
                in_loop: false,
                in_try: false,
                in_cleanup: true,
                ..known
            };
            Statement::Finally(body, statements(random, cleanup, deeper))
        }
        17 | 20 if known.in_try => {
            let (condition, message) = (truth(random, known, 1), text(random, known, 1));
            Statement::ThrowIf(
                condition,
                match random.below(3) {
                    0 => Mistake::Plain(message),
                    _ => Mistake::Note(message, text(random, known, 1), number(random, known, 1)),
                },
            )
        }
        21 if known.in_try => Statement::Divide(variable, number(random, known, 1), number(random, known, 1)),
        22 if known.functions > 0 => {
            let function = random.below(known.functions);
            Statement::Trap(variable, function, text(random, known, 1), random.below(6) as i64)
        }
        16 | 17 if known.actor && !known.in_loop && !known.in_try && !known.in_cleanup => Statement::Reply(text(random, known, 1)),
        _ => Statement::Text(variable, text(random, known, 2)),
    }
}

// The program as text.

impl Text {
    fn write(&self) -> String {
        match self {
            Text::Literal(text) => format!("\"{text}\""),
            Text::Variable(at) => format!("t{at}"),
            Text::Object(at) => format!("o{at}.text"),
            Text::Maybe(at, other) => format!("m{at}.unwrap_or({})", other.write()),
            Text::Join(one, other) => format!("({} + {})", one.write(), other.write()),
            Text::Number(number) => format!("to_string({})", number.write()),
            Text::Truth(truth) => format!("to_string({})", truth.write()),
            Text::Replace(text, old, new) => format!("{}.replace_literal(\"{old}\", {})", text.receiver(), new.write()),
            Text::Choose(condition, yes, no) => format!("({} ? {} : {})", condition.write(), yes.write(), no.write()),
            Text::Call(function, text, number) => format!("f{function}({}, {number})", text.write()),
            Text::Message(at) => format!("e{at}.message"),
            Text::Note(at) => format!("e{at}.note"),
        }
    }

    fn receiver(&self) -> String {
        match self {
            Text::Variable(_) | Text::Object(_) | Text::Call(..) | Text::Message(_) | Text::Note(_) => self.write(),
            other => format!("({})", other.write()),
        }
    }
}

impl Number {
    fn write(&self) -> String {
        match self {
            Number::Literal(number) if *number < 0 => format!("(0 - {})", -number),
            Number::Literal(number) => number.to_string(),
            Number::Variable(at) => format!("n{at}"),
            Number::Object(at) => format!("o{at}.number"),
            Number::Code(at) => format!("e{at}.code"),
            Number::Size(at) => format!("e{at}.size"),
            Number::Length(text) => format!("{}.length", text.receiver()),
            Number::Add(one, other) => format!("({} + {})", one.write(), other.write()),
        }
    }
}

impl Truth {
    fn write(&self) -> String {
        match self {
            Truth::Same(true, one, other) => format!("({} == {})", one.write(), other.write()),
            Truth::Same(false, one, other) => format!("({} != {})", one.write(), other.write()),
            Truth::Starts(text, start) => format!("{}.starts_with({})", text.receiver(), start.write()),
            Truth::Contains(text, part) => format!("{}.contains_literal({})", text.receiver(), part.write()),
            Truth::Less(one, other) => format!("({} < {})", one.write(), other.write()),
        }
    }
}

impl Mistake {
    fn write(&self) -> String {
        match self {
            Mistake::Plain(message) => format!("new Error({})", message.write()),
            Mistake::Note(message, note, size) => format!("new Noted({}, {}, {})", message.write(), note.write(), size.write()),
        }
    }
}

fn write_all(code: &[Statement], out: &mut String, indent: usize) {
    for statement in code {
        write_one(statement, out, indent);
    }
}

fn write_one(statement: &Statement, out: &mut String, indent: usize) {
    let space = "  ".repeat(indent);
    let line = match statement {
        // Nothing may be set from itself alone.
        Statement::Text(at, Text::Variable(same)) if at == same => format!("set t{at} <- t{at} + \"\";"),
        Statement::Number(at, Number::Variable(same)) if at == same => format!("set n{at} <- n{at} + 0;"),
        Statement::Text(at, text) => format!("set t{at} <- {};", text.write()),
        Statement::Number(at, number) => format!("set n{at} <- {};", number.write()),
        Statement::Object(at, text, number) => format!("set o{at} <- new Pair({}, {});", text.write(), number.write()),
        Statement::Maybe(at, Some(text)) => format!("set m{at} <- Some({});", text.write()),
        Statement::Maybe(at, None) => format!("set m{at} <- None;"),
        Statement::Keep(at, text) => format!(
            "set kept <- {}; self.handle_state(critical-write |s| -> {{ set s.s{at} <- kept; }});",
            text.write()
        ),
        Statement::Recall(at, from) => format!("set t{at} <- self.handle_state(critical-read |s| -> s.s{from});"),
        Statement::LeaveIf(condition) => format!("if {} {{ break; }}", condition.write()),
        Statement::NextIf(condition) => format!("if {} {{ continue; }}", condition.write()),
        Statement::ThrowIf(condition, mistake) => format!("if {} {{ throw {}; }}", condition.write(), mistake.write()),
        Statement::Divide(at, one, other) => format!("set n{at} <- Integer.mod({}, {});", one.write(), other.write()),
        Statement::Trap(at, function, text, n) => format!(
            "if true {{ let Result<String, Error> r = trap! f{function}({}, {n}); do match r over on Ok(v) -> {{ set t{at} <- v; }} on Err(x) -> \
             {{ set t{at} <- x.message + to_string(x.code); }} end }}",
            text.write()
        ),
        Statement::Reply(text) => format!(
            "if n0 == 7 {{ mail.respond_with(new Answer({}, n1, \"early\")).unwrap(); return; }}",
            text.write()
        ),
        Statement::If(condition, yes, no) => {
            writeln!(out, "{space}if {} {{", condition.write()).unwrap();
            write_all(yes, out, indent + 1);
            writeln!(out, "{space}}} else {{").unwrap();
            write_all(no, out, indent + 1);
            "}".into()
        }
        Statement::Repeat(at, rounds, first, body) => {
            writeln!(out, "{space}for (let int n{at} = 0; n{at} < {rounds}; n{at}++) {{").unwrap();
            writeln!(out, "{space}  let String t{at} = {};", first.write()).unwrap();
            write_all(body, out, indent + 1);
            "}".into()
        }
        Statement::Try(at, body, catch, again) => {
            writeln!(out, "{space}try {{").unwrap();
            write_all(body, out, indent + 1);
            writeln!(out, "{space}}} catch (e{at}) {{").unwrap();
            write_all(catch, out, indent + 1);
            if *again {
                writeln!(out, "{space}  throw e{at};").unwrap();
            }
            "}".into()
        }
        Statement::Sort(at, body, noted, other) => {
            writeln!(out, "{space}try {{").unwrap();
            write_all(body, out, indent + 1);
            writeln!(out, "{space}}} catch (Noted e{at}) {{").unwrap();
            write_all(noted, out, indent + 1);
            writeln!(out, "{space}}} catch (Error e{at}) {{").unwrap();
            write_all(other, out, indent + 1);
            "}".into()
        }
        Statement::Finally(body, cleanup) => {
            writeln!(out, "{space}try {{").unwrap();
            write_all(body, out, indent + 1);
            writeln!(out, "{space}}} finally {{").unwrap();
            write_all(cleanup, out, indent + 1);
            "}".into()
        }
    };
    writeln!(out, "{space}{line}").unwrap();
}

/// Everything a statement may name, with its first value.
fn declared(out: &mut String, texts: [&str; 3], number: &str) {
    for (at, text) in texts.iter().enumerate() {
        writeln!(
            out,
            "  let String t{at} = {text};\n  let Pair o{at} = new Pair(t{at}, {at});\n  let Option<String> m{at} = None;"
        )
        .unwrap();
    }
    writeln!(out, "  let int n0 = {number};\n  let int n1 = 1;\n  let int n2 = 2;").unwrap();
}

impl Program {
    pub fn source(&self) -> String {
        let mut out = String::from(
            "define class Ask implements UnaryRequest<Answer> as\n  pub val int n;\n  pub val String one;\n  pub val String two;\nend\n\
             define class Answer as\n  pub val String one;\n  pub val int n;\n  pub val String two;\nend\n\
             define class Pair as\n  pub val String text;\n  pub val int number;\nend\n\
             define class Noted extends Error as\n  pub val String note;\n  pub val int size;\nend\n",
        );
        for (index, function) in self.functions.iter().enumerate() {
            writeln!(out, "fnc f{index}(String given, int n): String {{").unwrap();
            if function.goes_round {
                writeln!(out, "  if n <= 0 do return given; fi").unwrap();
            }
            declared(&mut out, ["given", "\"\"", "given + \"!\""], "n");
            write_all(&function.body, &mut out, 1);
            let result = function.result.write();
            if function.goes_round {
                writeln!(out, "  return f{index}({result}, n - 1);\n}}").unwrap();
            } else {
                writeln!(out, "  return {result};\n}}").unwrap();
            }
        }
        write!(
            out,
            "define serial actor A receives Ask sends Answer as\n  state {{ let String s0 = \"{}\"; let int turns = 0; let String s1 = \"{}\"; }}\n  \
             receive(ActorMail<Ask> mail): void using state.read, state.write {{\n  self.handle_state(critical-write |s| -> {{ s.turns += 1; }});\n  let String kept = \"\";\n",
            self.first[0], self.first[1]
        )
        .unwrap();
        declared(&mut out, ["mail.value.one", "mail.value.two", "\"\""], "mail.value.n");
        write_all(&self.body, &mut out, 1);
        out += "  val String all = t0 + \"|\" + t1 + \"|\" + t2 + \"|\" + o0.text + o1.text + o2.text + m0.unwrap_or(\"-\") + m1.unwrap_or(\"-\") + m2.unwrap_or(\"-\");\n\
                \x20 val String state = self.handle_state(critical-read |s| -> s.s0 + \"/\" + s.s1 + \"/\" + to_string(s.turns));\n\
                \x20 mail.respond_with(new Answer(all, n0 + n1 + n2, state)).unwrap();\n  return;\n  }\nend\npub fnc main(): int { return 0; }\n";
        out
    }

    pub fn first(&self) -> State {
        State {
            texts: self.first.map(String::from),
            turns: 0,
        }
    }

    /// The two strings and the number of the answer, or that the turn fails, or nothing if that is not clear.
    pub fn turn(&self, n: i64, one: &str, two: &str, state: &mut State) -> Option<Result<Answer, Failed>> {
        let mut run = Run {
            program: self,
            state: state.clone(),
            steps: 0,
            reply: None,
        };
        run.state.turns += 1;
        let mut scope = Scope::new([one.into(), two.into(), String::new()], n);
        match run.all(&self.body, &mut scope) {
            Ok(()) => {}
            Err(Exit::Leave) if run.reply.is_some() => {
                *state = run.state;
                return run.reply.map(Ok);
            }
            Err(Exit::Thrown(_) | Exit::Panicked) => return Some(Err(Failed)),
            Err(_) => return None,
        }
        let Scope {
            texts,
            numbers,
            objects,
            maybes,
            ..
        } = scope;
        let mut all = texts[..3].join("|") + "|";
        objects.iter().for_each(|(text, _)| all += text);
        maybes.iter().for_each(|text| all += text.as_deref().unwrap_or("-"));
        *state = run.state;
        let kept = format!("{}/{}/{}", state.texts[0], state.texts[1], state.turns);
        Some(Ok((all, numbers[..3].iter().sum(), kept)))
    }
}

type Answer = (String, i64, String);

/// The turn leaves no trace.
pub struct Failed;

#[derive(Clone)]
pub struct State {
    texts: [String; 2],
    turns: i64,
}

impl Scope {
    fn new(texts: [String; 3], n: i64) -> Scope {
        Scope {
            objects: texts.iter().cloned().zip(0..).collect(),
            texts: texts.to_vec(),
            numbers: vec![n, 1, 2],
            maybes: vec![None; 3],
            errors: Vec::new(),
        }
    }
}

struct Run<'a> {
    program: &'a Program,
    state: State,
    steps: usize,
    reply: Option<Answer>,
}

impl Run<'_> {
    fn text(&mut self, text: &Text, scope: &Scope) -> Result<String, Exit> {
        self.steps += 1;
        if self.steps > 40_000 {
            return Err(Exit::Unclear);
        }
        let found = match text {
            Text::Literal(text) => text.to_string(),
            Text::Variable(at) => scope.texts[*at].clone(),
            Text::Object(at) => scope.objects[*at].0.clone(),
            Text::Maybe(at, other) => {
                let other = self.text(other, scope)?;
                scope.maybes[*at].clone().unwrap_or(other)
            }
            Text::Join(one, other) => self.text(one, scope)? + &self.text(other, scope)?,
            Text::Number(number) => self.number(number, scope)?.to_string(),
            Text::Truth(truth) => self.truth(truth, scope)?.to_string(),
            Text::Replace(text, old, new) => {
                let (text, new) = (self.text(text, scope)?, self.text(new, scope)?);
                text.replace(old, &new)
            }
            Text::Choose(condition, yes, no) => {
                let chosen = if self.truth(condition, scope)? { yes } else { no };
                self.text(chosen, scope)?
            }
            Text::Call(function, given, n) => {
                let given = self.text(given, scope)?;
                self.call(*function, given, *n)?
            }
            Text::Message(at) => scope.errors[*at].message.clone(),
            Text::Note(at) => scope.errors[*at].note.clone().expect("a note").0,
        };
        if found.len() > LONGEST { Err(Exit::Unclear) } else { Ok(found) }
    }

    fn call(&mut self, index: usize, mut given: String, mut n: i64) -> Result<String, Exit> {
        let function = &self.program.functions[index];
        loop {
            if function.goes_round && n <= 0 {
                return Ok(given);
            }
            let mut scope = Scope::new([given.clone(), String::new(), given + "!"], n);
            self.all(&function.body, &mut scope)?;
            given = self.text(&function.result, &scope)?;
            n -= 1;
            if !function.goes_round {
                return Ok(given);
            }
        }
    }

    fn number(&mut self, number: &Number, scope: &Scope) -> Result<i64, Exit> {
        Ok(match number {
            Number::Literal(number) => *number,
            Number::Variable(at) => scope.numbers[*at],
            Number::Object(at) => scope.objects[*at].1,
            Number::Length(text) => self.text(text, scope)?.chars().count() as i64,
            Number::Code(at) => scope.errors[*at].code,
            Number::Size(at) => scope.errors[*at].note.as_ref().expect("a note").1,
            Number::Add(one, other) => {
                let (one, other) = (self.number(one, scope)?, self.number(other, scope)?);
                one.checked_add(other)
                    .ok_or_else(|| Exit::Thrown(Error::of("integer overflow", 1)))?
            }
        })
    }

    fn truth(&mut self, truth: &Truth, scope: &Scope) -> Result<bool, Exit> {
        Ok(match truth {
            Truth::Same(same, one, other) => (self.text(one, scope)? == self.text(other, scope)?) == *same,
            Truth::Starts(text, start) => self.text(text, scope)?.starts_with(&self.text(start, scope)?),
            Truth::Contains(text, part) => self.text(text, scope)?.contains(&self.text(part, scope)?),
            Truth::Less(one, other) => self.number(one, scope)? < self.number(other, scope)?,
        })
    }

    fn all(&mut self, code: &[Statement], scope: &mut Scope) -> Result<(), Exit> {
        code.iter().try_for_each(|statement| self.one(statement, scope))
    }

    /// `handler` says what to do about an error, and what to throw after that.
    fn caught<'s>(
        &mut self,
        body: &[Statement],
        scope: &mut Scope,
        handler: impl FnOnce(&Error) -> (&'s Vec<Statement>, Option<Error>),
    ) -> Result<(), Exit> {
        let (texts, numbers, errors) = (scope.texts.len(), scope.numbers.len(), scope.errors.len());
        let error = match self.all(body, scope) {
            Err(Exit::Thrown(error)) => error,
            other => return other,
        };
        scope.texts.truncate(texts);
        scope.numbers.truncate(numbers);
        scope.errors.truncate(errors);
        let (code, again) = handler(&error);
        scope.errors.push(error);
        let done = self.all(code, scope);
        scope.errors.truncate(errors);
        done?;
        again.map_or(Ok(()), |error| Err(Exit::Thrown(error)))
    }

    fn one(&mut self, statement: &Statement, scope: &mut Scope) -> Result<(), Exit> {
        match statement {
            Statement::Text(at, text) => scope.texts[*at] = self.text(text, scope)?,
            Statement::Number(at, number) => scope.numbers[*at] = self.number(number, scope)?,
            Statement::Object(at, text, number) => scope.objects[*at] = (self.text(text, scope)?, self.number(number, scope)?),
            Statement::Maybe(at, text) => scope.maybes[*at] = text.as_ref().map(|text| self.text(text, scope)).transpose()?,
            Statement::Keep(at, text) => self.state.texts[*at] = self.text(text, scope)?,
            Statement::Recall(at, from) => scope.texts[*at] = self.state.texts[*from].clone(),
            Statement::If(condition, yes, no) => {
                let chosen = if self.truth(condition, scope)? { yes } else { no };
                self.all(chosen, scope)?;
            }
            Statement::Repeat(_, rounds, first, body) => {
                let (texts, numbers) = (scope.texts.len(), scope.numbers.len());
                for round in 0..*rounds {
                    scope.texts.truncate(texts);
                    scope.numbers.truncate(numbers);
                    scope.numbers.push(round);
                    let first = self.text(first, scope)?;
                    scope.texts.push(first);
                    match self.all(body, scope) {
                        Ok(()) | Err(Exit::Next) => {}
                        Err(Exit::Leave) if self.reply.is_none() => break,
                        Err(exit) => return Err(exit),
                    }
                }
                scope.texts.truncate(texts);
                scope.numbers.truncate(numbers);
            }
            Statement::LeaveIf(condition) => {
                if self.truth(condition, scope)? {
                    return Err(Exit::Leave);
                }
            }
            Statement::NextIf(condition) => {
                if self.truth(condition, scope)? {
                    return Err(Exit::Next);
                }
            }
            Statement::ThrowIf(condition, mistake) => {
                if self.truth(condition, scope)? {
                    return Err(Exit::Thrown(match mistake {
                        Mistake::Plain(message) => Error::of(&self.text(message, scope)?, 0),
                        Mistake::Note(message, note, size) => Error {
                            message: self.text(message, scope)?,
                            code: 0,
                            note: Some((self.text(note, scope)?, self.number(size, scope)?)),
                        },
                    }));
                }
            }
            Statement::Divide(at, one, other) => {
                let (one, other) = (self.number(one, scope)?, self.number(other, scope)?);
                let found = one.checked_rem_euclid(other);
                scope.numbers[*at] = found.ok_or_else(|| Exit::Thrown(Error::of("division by zero", 1)))?;
            }
            Statement::Trap(at, function, given, n) => {
                let found = self.text(given, scope).and_then(|given| self.call(*function, given, *n));
                scope.texts[*at] = match found {
                    Err(Exit::Thrown(error)) => error.message + &error.code.to_string(),
                    found => found?,
                };
            }
            Statement::Finally(body, cleanup) => {
                let (texts, numbers) = (scope.texts.len(), scope.numbers.len());
                let done = self.all(body, scope);
                if matches!(done, Err(Exit::Unclear | Exit::Panicked)) {
                    return done;
                }
                scope.texts.truncate(texts);
                scope.numbers.truncate(numbers);
                match (self.all(cleanup, scope), &done) {
                    (Err(Exit::Thrown(_)), Err(Exit::Thrown(_))) => return Err(Exit::Panicked),
                    (cleaned, _) => cleaned?,
                }
                done?;
            }
            Statement::Try(_, body, catch, again) => self.caught(body, scope, |error| (catch, again.then(|| error.clone())))?,
            Statement::Sort(_, body, noted, other) => {
                self.caught(body, scope, |error| (if error.note.is_some() { noted } else { other }, None))?
            }
            Statement::Reply(text) => {
                if scope.numbers[0] == 7 {
                    self.reply = Some((self.text(text, scope)?, scope.numbers[1], "early".into()));
                    return Err(Exit::Leave);
                }
            }
        }
        Ok(())
    }
}
