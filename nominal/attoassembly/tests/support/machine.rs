//! Runs a validated module one step at a time. Slow and simple, so that it is easy to compare with the specification.
use atto_assembly_validator::structured::{Op64, Program, Step};

/// Why a turn gave no reply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Trap,
    /// It took more steps than allowed here. A tenant VM would end it at the deadline.
    Endless,
}

/// What a turn did besides its reply, in order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Effect {
    Spawn(u8, i32),
    /// With what the actor is started. A reference is given by its slot, here as in `Send`.
    Start(u8, i32, Vec<i64>),
    Send(i32, Vec<i64>),
    Stop(i32),
    /// Puts the actor that this word of the message refers to in a slot.
    Receive(u8, i32),
    /// The same as `Start` and `Send`, with a tail.
    StartTail(u8, i32, Vec<i64>, Vec<u8>),
    SendTail(i32, Vec<i64>, Vec<u8>),
}

pub fn operate(op: Op64, x: i64, y: i64) -> Option<i64> {
    let shift = u32::try_from(y).ok().filter(|count| *count < 64);
    match op {
        Op64::Add => x.checked_add(y),
        Op64::Sub => x.checked_sub(y),
        Op64::Mul => x.checked_mul(y),
        Op64::Div => x.checked_div(y),
        Op64::Rem => (y != 0).then(|| x.wrapping_rem(y)),
        Op64::And => Some(x & y),
        Op64::Or => Some(x | y),
        Op64::Xor => Some(x ^ y),
        Op64::Shl => shift.map(|count| x << count),
        Op64::ShrS => shift.map(|count| x >> count),
        Op64::ShrU => shift.map(|count| (x as u64 >> count) as i64),
        Op64::Eq => Some(i64::from(x == y)),
        Op64::Ne => Some(i64::from(x != y)),
        Op64::Lt => Some(i64::from(x < y)),
        Op64::Le => Some(i64::from(x <= y)),
        Op64::Gt => Some(i64::from(x > y)),
        Op64::Ge => Some(i64::from(x >= y)),
    }
}

/// What an actor of a v9 module keeps.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Kept {
    pub words: Vec<i64>,
    pub tail: Vec<u8>,
}

/// What a turn of a v9 module gives.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Done {
    pub reply: Vec<i64>,
    pub tail: Vec<u8>,
    pub effects: Vec<Effect>,
}

/// One turn of a v9 module. `start` says that this is the start step, and whether it never succeeded before.
#[allow(dead_code, reason = "only the tests with strings use it")]
pub fn turn_with_tail(
    program: &Program,
    message: &[i64],
    tail: &[u8],
    start: Option<bool>,
    kept: &mut Kept,
    fuel: usize,
) -> Result<Done, Failure> {
    let size = program.memory as usize;
    let mut memory = tail.to_vec();
    memory.resize(size, 0);
    let mut run = Run {
        program,
        message,
        first: start == Some(true),
        memory,
        // Without one everything is in use: the state of older modules is.
        used: round(tail.len()),
        tail: tail.len(),
        kept: kept.clone(),
        reply_tail: (0, 0),
    };
    let words = program.words.as_ref().expect("a module with words");
    let steps = match start {
        Some(_) => &words.start.as_ref().expect("a start step").steps,
        None => &program.steps,
    };
    let (reply, effects) = run.steps(steps, fuel)?;
    let (from, length) = run.reply_tail;
    *kept = run.kept;
    Ok(Done {
        reply,
        tail: run.memory[from..from + length].to_vec(),
        effects,
    })
}

fn round(bytes: usize) -> usize {
    bytes.next_multiple_of(8)
}

struct Run<'a> {
    program: &'a Program,
    message: &'a [i64],
    first: bool,
    memory: Vec<u8>,
    used: usize,
    tail: usize,
    kept: Kept,
    reply_tail: (usize, usize),
}

/// One turn and the words of its reply. `kept` is the state and changes only if the turn replies.
#[allow(dead_code, reason = "the tests with strings have their own")]
pub fn turn(program: &Program, message: &[i64], kept: &mut [u8], fuel: usize) -> Result<(Vec<i64>, Vec<Effect>), Failure> {
    run(program, &program.steps, message, false, kept, fuel)
}

/// The step that starts an actor. `first` says that it never succeeded before.
#[allow(dead_code, reason = "only the random tests start actors")]
pub fn start(program: &Program, arguments: &[i64], first: bool, kept: &mut [u8], fuel: usize) -> Result<Vec<Effect>, Failure> {
    let words = program.words.as_ref().expect("a v8 module");
    let start = words.start.as_ref().expect("a start step");
    Ok(run(program, &start.steps, arguments, first, kept, fuel)?.1)
}

fn run(
    program: &Program,
    steps: &[Step],
    message: &[i64],
    first: bool,
    kept: &mut [u8],
    fuel: usize,
) -> Result<(Vec<i64>, Vec<Effect>), Failure> {
    let mut memory = kept.to_vec();
    memory.resize(program.memory as usize, 0);
    let used = memory.len();
    let mut run = Run {
        program,
        message,
        first,
        memory,
        used,
        tail: 0,
        kept: Kept::default(),
        reply_tail: (0, 0),
    };
    let done = run.steps(steps, fuel)?;
    kept.copy_from_slice(&run.memory[..program.kept as usize]);
    Ok(done)
}

impl Run<'_> {
    fn range(&self, from: i64, length: i64) -> Result<std::ops::Range<usize>, Failure> {
        let (from, length) = (usize::try_from(from).ok(), usize::try_from(length).ok());
        let range = from.zip(length).and_then(|(from, length)| Some(from..from.checked_add(length)?));
        range.filter(|range| range.end <= self.used).ok_or(Failure::Trap)
    }

    fn take(&mut self, bytes: i64) -> Result<usize, Failure> {
        let bytes = usize::try_from(bytes)
            .ok()
            .filter(|bytes| *bytes <= self.memory.len())
            .ok_or(Failure::Trap)?;
        let from = self.used;
        if from + round(bytes) > self.memory.len() {
            return Err(Failure::Trap);
        }
        self.used += round(bytes);
        self.memory[from..self.used].fill(0);
        Ok(from)
    }

    fn steps(&mut self, steps: &[Step], fuel: usize) -> Result<(Vec<i64>, Vec<Effect>), Failure> {
        let (mut stack, mut locals, mut effects) = (Vec::<i64>::new(), vec![0i64; 64 * 64], Vec::new());
        let mut at = 0;
        // The step after the matching `Else` or `End` of the conditional that starts before `at`.
        let skip = |mut at: usize| {
            let mut depth = 0;
            loop {
                match steps[at] {
                    Step::If => depth += 1,
                    Step::Else if depth == 0 => return at + 1,
                    Step::End if depth == 0 => return at + 1,
                    Step::End => depth -= 1,
                    _ => {}
                }
                at += 1;
            }
        };
        for _ in 0..fuel {
            let Some(step) = steps.get(at) else {
                return Ok((stack, effects));
            };
            at += 1;
            let mut pop = || stack.pop().expect("an operand");
            match *step {
                Step::Const(value) => stack.push(value.into()),
                Step::Const64(value) => stack.push(value),
                Step::Get(local) | Step::Get64(local) => stack.push(locals[local as usize]),
                Step::Set(local) | Step::Set64(local) => locals[local as usize] = pop(),
                Step::Binary(op) => {
                    let (y, x) = (pop() as i32, pop() as i32);
                    stack.push(i64::from(match op {
                        0x04 => x.wrapping_mul(y),
                        0x05 => x & y,
                        0x06 => x | y,
                        0x07 => x ^ y,
                        0x11 => i32::from(x == y),
                        0x12 => i32::from(x != y),
                        other => panic!("the compiler does not use {other}"),
                    }));
                }
                Step::Binary64(op) => {
                    let (y, x) = (pop(), pop());
                    stack.push(operate(op, x, y).ok_or(Failure::Trap)?);
                }
                Step::If => {
                    if pop() == 0 {
                        at = skip(at);
                    }
                }
                Step::Else => at = skip(at),
                Step::End => {}
                Step::Loop => {}
                Step::BreakIf => {
                    if pop() != 0 {
                        let mut depth = 0;
                        loop {
                            match steps[at] {
                                Step::Loop => depth += 1,
                                Step::EndLoop if depth == 0 => break,
                                Step::EndLoop => depth -= 1,
                                _ => {}
                            }
                            at += 1;
                        }
                        at += 1;
                    }
                }
                Step::EndLoop => {
                    let mut depth = 1;
                    at -= 1;
                    while depth > 0 {
                        at -= 1;
                        match steps[at] {
                            Step::EndLoop => depth += 1,
                            Step::Loop => depth -= 1,
                            _ => {}
                        }
                    }
                }
                Step::Word(word) => stack.push(self.message[word as usize]),
                Step::Receive(word) => effects.push(Effect::Receive(word, pop() as i32)),
                Step::First => stack.push(self.first.into()),
                Step::Load => {
                    let at = self.range(pop(), 4)?;
                    stack.push(i32::from_le_bytes(self.memory[at].try_into().expect("four bytes")).into());
                }
                Step::Load64 => {
                    let at = self.range(pop(), 8)?;
                    stack.push(i64::from_le_bytes(self.memory[at].try_into().expect("eight bytes")));
                }
                Step::Store => {
                    let value = pop() as i32;
                    let at = self.range(pop(), 4)?;
                    self.memory[at].copy_from_slice(&value.to_le_bytes());
                }
                Step::Store64 => {
                    let value = pop();
                    let at = self.range(pop(), 8)?;
                    self.memory[at].copy_from_slice(&value.to_le_bytes());
                }
                Step::Spawn(kind) => {
                    effects.push(Effect::Spawn(kind, pop() as i32));
                    stack.push(1);
                }
                Step::SendWords(shape) | Step::SpawnWords(_, shape) => {
                    let words = stack.split_off(stack.len() - shape.words as usize);
                    let slot = stack.pop().expect("a slot") as i32;
                    effects.push(match *step {
                        Step::SpawnWords(kind, _) => Effect::Start(kind, slot, words),
                        _ => Effect::Send(slot, words),
                    });
                    stack.push(1);
                }
                Step::Stop => {
                    effects.push(Effect::Stop(pop() as i32));
                    stack.push(1);
                }
                Step::Narrow => {
                    let value = pop() as i32;
                    stack.push(value.into());
                }
                Step::Extend => {
                    let value = pop() as i32;
                    stack.push(value.into());
                }
                Step::LoadByte => {
                    let at = self.range(pop(), 1)?;
                    stack.push(self.memory[at][0].into());
                }
                Step::StoreByte => {
                    let value = pop() as u8;
                    let at = self.range(pop(), 1)?;
                    self.memory[at][0] = value;
                }
                Step::Copy => {
                    let (length, from, to) = (pop(), pop(), pop());
                    let (from, to) = (self.range(from, length)?, self.range(to, length)?);
                    self.memory.copy_within(from, to.start);
                }
                Step::Compare => {
                    let (length, second, first) = (pop(), pop(), pop());
                    let (first, second) = (self.range(first, length)?, self.range(second, length)?);
                    stack.push(self.memory[first].cmp(&self.memory[second]) as i64);
                }
                Step::Take => {
                    let bytes = pop();
                    stack.push(self.take(bytes)? as i64);
                }
                Step::Used => stack.push(self.used as i64),
                Step::Release => {
                    let to = usize::try_from(pop()).ok().filter(|to| *to <= self.used && to % 8 == 0);
                    self.used = to.ok_or(Failure::Trap)?;
                }
                Step::Tail => stack.push(self.tail as i64),
                Step::SendTail(shape) | Step::SpawnTail(_, _, shape) => {
                    let (length, from) = (pop(), pop());
                    let tail = self.memory[self.range(from, length)?].to_vec();
                    let words = stack.split_off(stack.len() - shape.words as usize);
                    let slot = stack.pop().expect("a slot") as i32;
                    let fits = !matches!(*step, Step::SpawnTail(_, most, _) if tail.len() > 1 << most);
                    if fits {
                        effects.push(match *step {
                            Step::SpawnTail(kind, _, _) => Effect::StartTail(kind, slot, words, tail),
                            _ => Effect::SendTail(slot, words, tail),
                        });
                    }
                    stack.push(fits.into());
                }
                Step::ReplyTail => {
                    let (length, from) = (pop(), pop());
                    let range = self.range(from, length)?;
                    self.reply_tail = (range.start, range.len());
                }
                Step::KeptGet(word) => stack.push(self.kept.words[word as usize]),
                Step::KeptSet(word) => self.kept.words[word as usize] = pop(),
                Step::KeptTail => {
                    let tail = self.kept.tail.clone();
                    let from = self.take(tail.len() as i64)?;
                    self.memory[from..from + tail.len()].copy_from_slice(&tail);
                    stack.extend([from as i64, tail.len() as i64]);
                }
                Step::KeepTail => {
                    let (length, from) = (pop(), pop());
                    let tail = self.memory[self.range(from, length)?].to_vec();
                    let tails = self
                        .program
                        .words
                        .as_ref()
                        .and_then(|words| words.tails.as_ref())
                        .expect("a v9 module");
                    if tail.len() > 1 << tails.kept.expect("a kept tail") {
                        return Err(Failure::Trap);
                    }
                    self.kept.tail = tail;
                }
                Step::Fail => return Err(Failure::Trap),
                ref other => panic!("the compiler does not use {other:?}"),
            }
        }
        Err(Failure::Endless)
    }
}

/// The bytes that an actor of this module keeps before its first turn.
#[allow(dead_code, reason = "the tests with strings have their own")]
pub fn empty(program: &Program) -> Vec<u8> {
    vec![0; program.kept as usize]
}
