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

/// One turn and the words of its reply. `kept` is the state and changes only if the turn replies.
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
            kept.copy_from_slice(&memory[..program.kept as usize]);
            return Ok((stack, effects));
        };
        at += 1;
        let mut pop = || stack.pop().expect("an operand");
        let place = |offset: i64, size: usize| Some(offset as u32 as usize).filter(|at| at + size <= program.memory as usize);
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
            Step::Word(word) => stack.push(message[word as usize]),
            Step::Receive(word) => effects.push(Effect::Receive(word, pop() as i32)),
            Step::First => stack.push(first.into()),
            Step::Load => {
                let at = place(pop(), 4).ok_or(Failure::Trap)?;
                stack.push(i32::from_le_bytes(memory[at..at + 4].try_into().expect("four bytes")).into());
            }
            Step::Load64 => {
                let at = place(pop(), 8).ok_or(Failure::Trap)?;
                stack.push(i64::from_le_bytes(memory[at..at + 8].try_into().expect("eight bytes")));
            }
            Step::Store => {
                let value = pop() as i32;
                let at = place(pop(), 4).ok_or(Failure::Trap)?;
                memory[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            Step::Store64 => {
                let value = pop();
                let at = place(pop(), 8).ok_or(Failure::Trap)?;
                memory[at..at + 8].copy_from_slice(&value.to_le_bytes());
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
            Step::Fail => return Err(Failure::Trap),
            ref other => panic!("the compiler does not use {other:?}"),
        }
    }
    Err(Failure::Endless)
}

/// The bytes that an actor of this module keeps before its first turn.
pub fn empty(program: &Program) -> Vec<u8> {
    vec![0; program.kept as usize]
}
