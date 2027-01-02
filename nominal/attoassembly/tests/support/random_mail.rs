//! Random types of messages, replies and arguments of `init`: objects, `Option`, enums and references inside each other. A
//! program sends, receives, answers and starts actors with such values, and here is what its words have to be.
use crate::random_programs::Random;
use std::fmt::Write;

#[derive(Clone, Debug, PartialEq)]
pub enum Type {
    Int,
    Bool,
    Actor,
    Maybe(Box<Type>),
    Enum(usize),
    Class(usize),
}

/// A value, with each int as a number that the program adds to one that it knows.
#[derive(Clone, Debug)]
pub enum Value {
    Int(i64),
    /// Whether the number it knows is greater than this.
    Bool(i64),
    /// The first or the second sink.
    Actor(usize),
    Maybe(Option<Box<Value>>),
    Enum(usize, Vec<Value>),
    Class(Vec<Value>),
}

/// What a word of a message is, if it is not a number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Word {
    Number(i64),
    Sink(usize),
    Nobody,
}

pub struct Sent {
    pub message: Vec<Word>,
    /// What the third actor is started with.
    pub arguments: Vec<Word>,
    /// What both make of the value.
    pub sum: i64,
    /// What the receiver sends, and the word with the reference to whom.
    pub told: Vec<(usize, i64)>,
}

pub struct Program {
    /// Fields of each variant. An enum only holds ones before it.
    enums: Vec<Vec<Vec<Type>>>,
    classes: Vec<Vec<Type>>,
    /// What the actor that answers gets and gives.
    request: usize,
    reply: Type,
    answers: [Value; 3],
    /// What one actor sends to another, and starts a third one with.
    mail: usize,
    sent: [Value; 3],
}

const MOST: usize = 16;

pub fn program(random: &mut Random) -> Program {
    loop {
        if let Some(program) = attempt(random) {
            return program;
        }
    }
}

fn attempt(random: &mut Random) -> Option<Program> {
    let mut made = Program {
        enums: Vec::new(),
        classes: Vec::new(),
        request: 0,
        reply: Type::Int,
        answers: [Value::Int(0), Value::Int(0), Value::Int(0)],
        mail: 0,
        sent: [Value::Int(0), Value::Int(0), Value::Int(0)],
    };
    // The first half of each list has no references.
    for actors in [false, true] {
        for _ in 0..2 {
            let variants = 1 + random.below(4);
            let field = |random: &mut Random| match random.below(8) {
                2..=5 if actors => Type::Actor,
                0..=3 => Type::Int,
                4 => Type::Bool,
                _ if !made.enums.is_empty() => Type::Enum(random.below(if actors { made.enums.len() } else { made.enums.len().min(2) })),
                _ => Type::Int,
            };
            let list = (0..variants)
                .map(|_| (0..random.below(4)).map(|_| field(random)).collect())
                .collect();
            made.enums.push(list);
        }
    }
    for actors in [false, true] {
        for _ in 0..3 {
            let fields = (0..1 + random.below(4)).map(|_| made.field(random, actors, 2)).collect();
            made.classes.push(fields);
        }
    }
    (made.request, made.mail) = (2, 5);
    made.reply = made.field(random, false, 2);
    made.answers = std::array::from_fn(|_| made.value(random, &made.reply));
    made.sent = std::array::from_fn(|_| made.value(random, &Type::Class(made.mail)));
    let mail = Type::Class(made.mail);
    let fits = made.width(&Type::Class(made.request)) <= MOST
        && made.width(&made.reply) < MOST
        && made.width(&mail) + made.mixed(&mail).len() < MOST;
    // The checker has a limit of its own.
    let small = (0..made.enums.len()).all(|id| made.places(id).1 <= 32);
    (fits && small).then_some(made)
}

fn rest(acc: i64) -> i64 {
    acc % 1_000_003
}

impl Program {
    fn field(&self, random: &mut Random, actors: bool, depth: usize) -> Type {
        let half = |all: usize| if actors { all } else { all.min(2) };
        match random.below(10) {
            0..=2 => Type::Int,
            3 => Type::Bool,
            4 | 5 if actors => Type::Actor,
            4..=6 => Type::Enum(random.below(half(self.enums.len()))),
            7 if depth > 0 => Type::Maybe(Box::new(self.field(random, actors, 0))),
            8 | 9 if depth > 0 && !self.classes.is_empty() => {
                let known = if actors {
                    self.classes.len().min(5)
                } else {
                    self.classes.len().min(2)
                };
                Type::Class(random.below(known))
            }
            _ => Type::Int,
        }
    }

    fn value(&self, random: &mut Random, ty: &Type) -> Value {
        let all = |random: &mut Random, types: &[Type]| types.iter().map(|ty| self.value(random, ty)).collect();
        match ty {
            Type::Int => Value::Int(random.below(200) as i64 - 100),
            Type::Bool => Value::Bool(random.below(3) as i64),
            Type::Actor => Value::Actor(random.below(2)),
            Type::Maybe(content) => Value::Maybe((random.below(3) > 0).then(|| Box::new(self.value(random, content)))),
            Type::Enum(id) => {
                let case = random.below(self.enums[*id].len());
                Value::Enum(case, all(random, &self.enums[*id][case]))
            }
            Type::Class(id) => Value::Class(all(random, &self.classes[*id])),
        }
    }

    // How values are laid out, as the specification of the checker's enums says.

    /// The cells of each field of each variant, and how many there are.
    fn places(&self, id: usize) -> (Vec<Vec<Vec<usize>>>, usize) {
        let mut count = 1;
        let mut all = Vec::new();
        for fields in &self.enums[id] {
            let mut next = 1;
            let mut variant = Vec::new();
            for field in fields {
                let width = self.width(field);
                variant.push((next..next + width).collect());
                next += width;
            }
            count = count.max(next);
            all.push(variant);
        }
        (all, count)
    }

    fn width(&self, ty: &Type) -> usize {
        match ty {
            Type::Int | Type::Bool | Type::Actor => 1,
            Type::Maybe(content) => 1 + self.width(content),
            Type::Enum(id) => self.places(*id).1,
            Type::Class(id) => self.classes[*id].iter().map(|field| self.width(field)).sum(),
        }
    }

    /// For each word of a type, whether it is ever a reference and ever something else.
    fn kinds(&self, ty: &Type) -> Vec<(bool, bool)> {
        match ty {
            Type::Int | Type::Bool => vec![(false, true)],
            Type::Actor => vec![(true, false)],
            Type::Maybe(content) => [vec![(false, true)], self.kinds(content)].concat(),
            Type::Class(id) => self.classes[*id].iter().flat_map(|field| self.kinds(field)).collect(),
            Type::Enum(id) => {
                let (places, count) = self.places(*id);
                let mut all = vec![(false, false); count];
                all[0].1 = true;
                for (fields, places) in self.enums[*id].iter().zip(&places) {
                    for (field, places) in fields.iter().zip(places) {
                        for (kind, place) in self.kinds(field).iter().zip(places) {
                            all[*place] = (all[*place].0 || kind.0, all[*place].1 || kind.1);
                        }
                    }
                }
                all
            }
        }
    }

    fn mixed(&self, ty: &Type) -> Vec<usize> {
        let kinds = self.kinds(ty);
        (0..kinds.len()).filter(|word| kinds[*word] == (true, true)).collect()
    }

    /// The words of a value, each at its place. `None` where its case has nothing.
    fn plain(&self, ty: &Type, value: &Value, by: i64) -> Vec<Option<Word>> {
        match (ty, value) {
            (Type::Int, Value::Int(number)) => vec![Some(Word::Number(by + number))],
            (Type::Bool, Value::Bool(limit)) => vec![Some(Word::Number((by > *limit).into()))],
            (Type::Actor, Value::Actor(sink)) => vec![Some(Word::Sink(*sink))],
            (Type::Maybe(content), Value::Maybe(None)) => {
                let mut words = vec![None; 1 + self.width(content)];
                words[0] = Some(Word::Number(0));
                words
            }
            (Type::Maybe(content), Value::Maybe(Some(value))) => [vec![Some(Word::Number(1))], self.plain(content, value, by)].concat(),
            (Type::Class(id), Value::Class(fields)) => (self.classes[*id].iter().zip(fields))
                .flat_map(|(ty, value)| self.plain(ty, value, by))
                .collect(),
            (Type::Enum(id), Value::Enum(case, fields)) => {
                let (places, count) = self.places(*id);
                let mut words = vec![None; count];
                words[0] = Some(Word::Number(*case as i64));
                for ((ty, value), places) in self.enums[*id][*case].iter().zip(fields).zip(&places[*case]) {
                    for (word, place) in self.plain(ty, value, by).into_iter().zip(places) {
                        words[*place] = word;
                    }
                }
                words
            }
            _ => unreachable!("a value of another type"),
        }
    }

    /// The words of a message: the value, and behind it the references that share a word with a number.
    fn message(&self, ty: &Type, value: &Value, by: i64, more: &[i64]) -> Vec<Word> {
        let (plain, kinds) = (self.plain(ty, value, by), self.kinds(ty));
        let number = |(word, (actor, other)): (&Option<Word>, &(bool, bool))| match word {
            Some(Word::Sink(_)) if *other => Word::Number(0),
            Some(word) => *word,
            None if *actor && !other => Word::Nobody,
            None => Word::Number(0),
        };
        let words = plain.iter().zip(&kinds).map(number);
        let references = self.mixed(ty).into_iter().map(|word| match plain[word] {
            Some(Word::Sink(sink)) => Word::Sink(sink),
            _ => Word::Nobody,
        });
        words
            .chain(more.iter().map(|number| Word::Number(*number)))
            .chain(references)
            .collect()
    }

    /// What `walk` finds, and the references on the way: the word in the message that brings each, and the sum there.
    fn sum(&self, ty: &Type, value: &Value, by: i64) -> (i64, Vec<(usize, i64)>) {
        let (mut acc, mut sent) = (1, Vec::new());
        let width = self.width(ty);
        let mixed = self.mixed(ty);
        let word = |at: usize| mixed.iter().position(|word| *word == at).map_or(at, |index| width + index);
        self.add(ty, value, by, &(0..width).collect::<Vec<_>>(), &mut |leaf, at| match leaf {
            Some(number) => acc = rest(acc * 31 + number),
            None => sent.push((word(at), acc)),
        });
        (acc, sent)
    }

    fn add(&self, ty: &Type, value: &Value, by: i64, places: &[usize], found: &mut dyn FnMut(Option<i64>, usize)) {
        match (ty, value) {
            (Type::Int, Value::Int(number)) => found(Some(by + number), places[0]),
            (Type::Bool, Value::Bool(limit)) => found(Some(if by > *limit { 3 } else { 4 }), places[0]),
            (Type::Actor, _) => found(None, places[0]),
            (Type::Maybe(_), Value::Maybe(None)) => found(Some(7), places[0]),
            (Type::Maybe(content), Value::Maybe(Some(value))) => self.add(content, value, by, &places[1..], found),
            (Type::Class(id), Value::Class(fields)) => {
                let mut first = 0;
                for (ty, value) in self.classes[*id].iter().zip(fields) {
                    let width = self.width(ty);
                    self.add(ty, value, by, &places[first..first + width], found);
                    first += width;
                }
            }
            (Type::Enum(id), Value::Enum(case, fields)) => {
                found(Some(*case as i64 + 11), places[0]);
                let cells = &self.places(*id).0[*case];
                for ((ty, value), cells) in self.enums[*id][*case].iter().zip(fields).zip(cells) {
                    let cells: Vec<usize> = cells.iter().map(|cell| places[*cell]).collect();
                    self.add(ty, value, by, &cells, found);
                }
            }
            _ => unreachable!("a value of another type"),
        }
    }

    // The program.

    fn name(&self, ty: &Type) -> String {
        match ty {
            Type::Int => "int".into(),
            Type::Bool => "bool".into(),
            Type::Actor => "ActorRef<Sink>".into(),
            Type::Maybe(content) => format!("Option<{}>", self.name(content)),
            Type::Enum(id) => format!("E{id}"),
            Type::Class(id) => format!("C{id}"),
        }
    }

    fn written(&self, ty: &Type, value: &Value, by: &str) -> String {
        let all = |types: &[Type], values: &[Value]| -> Vec<String> {
            (types.iter().zip(values)).map(|(ty, value)| self.written(ty, value, by)).collect()
        };
        match (ty, value) {
            (_, Value::Int(number)) if *number < 0 => format!("{by} - {}", -number),
            (_, Value::Int(number)) => format!("{by} + {number}"),
            (_, Value::Bool(limit)) => format!("{by} > {limit}"),
            (_, Value::Actor(sink)) => ["one", "two"][*sink].into(),
            (_, Value::Maybe(None)) => "None".into(),
            (Type::Maybe(content), Value::Maybe(Some(value))) => format!("Some({})", self.written(content, value, by)),
            (Type::Class(id), Value::Class(fields)) => format!("new C{id}({})", all(&self.classes[*id], fields).join(", ")),
            (Type::Enum(id), Value::Enum(case, fields)) if fields.is_empty() => format!("E{id}.V{case}"),
            (Type::Enum(id), Value::Enum(case, fields)) => {
                let fields = all(&self.enums[*id][*case], fields).into_iter().enumerate();
                let fields: Vec<String> = fields.map(|(at, value)| format!("e{id}v{case}f{at}: {value}")).collect();
                format!("E{id}.V{case} {{ {} }}", fields.join(", "))
            }
            _ => unreachable!("a value of another type"),
        }
    }

    /// Statements that add everything in `place` to `acc`. With `send` they also send it to each reference on the way.
    fn walk(&self, ty: &Type, place: &str, send: bool, names: &mut usize, out: &mut String) {
        let add = |value: &str| format!("set acc <- Integer.rem(acc * 31 + {value}, 1000003);\n");
        match ty {
            Type::Int => *out += &add(&format!("({place})")),
            Type::Bool => *out += &format!("if {place} {{ {} }} else {{ {} }}\n", add("3").trim(), add("4").trim()),
            Type::Actor if send => *out += &format!("{place}.send(acc);\n"),
            Type::Actor => {}
            Type::Maybe(content) => {
                *names += 1;
                let name = format!("v{names}");
                *out += &format!("do match {place} over\non Some({name}) -> {{\n");
                self.walk(content, &name, send, names, out);
                *out += &format!("}}\non None -> {{ {} }}\nend\n", add("7").trim());
            }
            Type::Class(id) => {
                for (at, field) in self.classes[*id].iter().enumerate() {
                    self.walk(field, &format!("{place}.c{id}f{at}"), send, names, out);
                }
            }
            Type::Enum(id) => {
                *out += &format!("do match {place} over\n");
                for (case, fields) in self.enums[*id].iter().enumerate() {
                    let named: Vec<String> = (0..fields.len()).map(|at| format!("e{id}v{case}f{at}")).collect();
                    let pattern = if named.is_empty() {
                        String::new()
                    } else {
                        format!(" {{ {} }}", named.join(", "))
                    };
                    *out += &format!("on V{case}{pattern} -> {{\n{}", add(&(case + 11).to_string()));
                    for (field, name) in fields.iter().zip(&named) {
                        self.walk(field, name, send, names, out);
                    }
                    *out += "}\n";
                }
                *out += "end\n";
            }
        }
    }

    pub fn source(&self) -> String {
        let mut out = String::new();
        for (id, variants) in self.enums.iter().enumerate() {
            let variant = |(case, fields): (usize, &Vec<Type>)| {
                let fields: Vec<String> = (fields.iter().enumerate())
                    .map(|(at, ty)| format!("e{id}v{case}f{at}: {}", self.name(ty)))
                    .collect();
                if fields.is_empty() {
                    format!("V{case}")
                } else {
                    format!("V{case} {{ {} }}", fields.join(", "))
                }
            };
            let variants: Vec<String> = variants.iter().enumerate().map(variant).collect();
            writeln!(out, "define enum E{id} {{ {} }}", variants.join(", ")).expect("text");
        }
        for (id, fields) in self.classes.iter().enumerate() {
            let request = if id == self.request {
                " implements UnaryRequest<Answer>"
            } else {
                ""
            };
            writeln!(out, "define class C{id}{request} as").expect("text");
            for (at, ty) in fields.iter().enumerate() {
                writeln!(out, "  pub val {} c{id}f{at};", self.name(ty)).expect("text");
            }
            out += "end\n";
        }
        let reply = self.name(&self.reply);
        writeln!(out, "define class Answer as\n  pub val int sum;\n  pub val {reply} made;\nend").expect("text");
        let [first, second, third] = self.answers.each_ref().map(|value| self.written(&self.reply, value, "by"));
        writeln!(
            out,
            "fnc made(int by): {reply} {{\nif Integer.rem(by, 3) == 0 {{ return {first}; }}\nif Integer.rem(by, 3) == 1 {{ return {second}; }}\nreturn {third};\n}}"
        )
        .expect("text");
        let (request, mail) = (Type::Class(self.request), Type::Class(self.mail));
        let (mut here, mut there, mut heard, mut names) = (String::new(), String::new(), String::new(), 0);
        self.walk(&request, "x", false, &mut names, &mut here);
        self.walk(&mail, "mail.value", true, &mut names, &mut heard);
        self.walk(&mail, "given", false, &mut names, &mut there);
        let (asked, told) = (self.name(&request), self.name(&mail));
        writeln!(out, "fnc sum({asked} x): int {{\nlet int acc = 1;\n{here}return acc;\n}}").expect("text");
        writeln!(
            out,
            "define serial actor Asked receives {asked} sends Answer as\nstate {{ let int turns = 0; }}\nreceive(ActorMail<{asked}> mail): void {{\nval int all = sum(mail.value);\nmail.respond_with(new Answer(all, made(all)));\nreturn;\n}}\nend"
        )
        .expect("text");
        writeln!(out, "define actor Sink as\nreceive(ActorMail<int> mail): void {{ }}\nend").expect("text");
        writeln!(
            out,
            "define actor Told as\nreceive(ActorMail<{told}> mail): void {{\nlet int acc = 1;\n{heard}}}\nend"
        )
        .expect("text");
        writeln!(
            out,
            "define serial actor Kept as\nstate {{ let int all = 0; let int more = 0; let int starts = 5; }}\ninit({told} given, int more) using state.write {{\nlet int acc = 1;\n{there}self.handle_state(critical-write |s| -> {{ set s.all <- acc; set s.more <- more; }});\n}}\non_start(): void using state.read, state.write {{ self.handle_state(critical-write |s| -> {{ s.starts += 1; }}); }}\nreceive(ActorMail<int> mail): void {{ }}\nend"
        )
        .expect("text");
        out += "define actor Sender as\nreceive(ActorMail<int> mail): void {\nval one = spawn Sink();\nval two = spawn Sink();\nval told = spawn Told();\nval int by = mail.value;\n";
        for (at, value) in self.sent.iter().enumerate() {
            let value = self.written(&mail, value, "by");
            writeln!(
                out,
                "if Integer.rem(by, 3) == {at} {{ told.send({value}); spawn Kept({value}, by); }}"
            )
            .expect("text");
        }
        out + "}\nend\npub fnc main(): int { return 0; }\n"
    }

    /// A random request, its words, and the words of the reply.
    pub fn exchange(&self, random: &mut Random) -> (Vec<i64>, Vec<i64>) {
        let request = Type::Class(self.request);
        let value = self.value(random, &request);
        let numbers = |words: Vec<Word>| -> Vec<i64> {
            let number = |word| match word {
                Word::Number(number) => number,
                _ => panic!("a reference in a request"),
            };
            words.into_iter().map(number).collect()
        };
        let (all, _) = self.sum(&request, &value, 1);
        let answer = &self.answers[usize::try_from(all % 3).unwrap_or(2)];
        let answer = self.plain(&self.reply, answer, all);
        let answer = answer.into_iter().map(|word| word.unwrap_or(Word::Number(0))).collect();
        (
            numbers(self.message(&request, &value, 1, &[])),
            [vec![all], numbers(answer)].concat(),
        )
    }

    /// Words of what is sent, without the references behind it that share a cell with a number.
    pub fn mail_width(&self) -> usize {
        self.width(&Type::Class(self.mail))
    }

    /// What is sent for this number.
    pub fn sent(&self, by: i64) -> Sent {
        let (ty, value) = (Type::Class(self.mail), &self.sent[by as usize % 3]);
        let (sum, told) = self.sum(&ty, value, by);
        Sent {
            message: self.message(&ty, value, by, &[]),
            arguments: self.message(&ty, value, by, &[by]),
            sum,
            told,
        }
    }
}
