//! Random actors give what the language says, however the compiler writes them.
#[path = "support/machine.rs"]
mod machine;
#[path = "support/random_data.rs"]
mod random_data;
#[path = "support/random_mail.rs"]
mod random_mail;
#[path = "support/random_numbers.rs"]
mod random_numbers;
#[path = "support/random_programs.rs"]
mod random_programs;

use atto_assembly_validator::structured::plan_tenant;
use std::path::Path;

fn compile(name: &str, source: &str) -> Result<Vec<u8>, String> {
    Ok(actors(name, source)?.remove(0).module)
}

fn actors(name: &str, source: &str) -> Result<Vec<atto_nominal_attoassembly::Actor>, String> {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name).with_extension("atto");
    std::fs::write(&path, source).expect("write");
    let program = atto_nominal_source::parse_file(&path)?;
    atto_nominal_attoassembly::compile(&program)
}

const MESSAGES: [i64; 12] = [0, 1, -1, 2, 7, 100, -5, 3, i64::MAX, i64::MIN, 4, 0];

/// A random program: its text, its state at the start, and what a turn answers and leaves.
trait Random: Sized {
    fn new(random: &mut random_programs::Random) -> Self;
    fn source(&self) -> String;
    fn first(&self) -> Vec<i64>;
    fn turn(&self, message: i64, state: &mut Vec<i64>) -> Option<i64>;
}

impl Random for random_programs::Program {
    fn new(random: &mut random_programs::Random) -> Self {
        random_programs::program(random)
    }
    fn source(&self) -> String {
        self.source()
    }
    fn first(&self) -> Vec<i64> {
        self.first()
    }
    fn turn(&self, message: i64, state: &mut Vec<i64>) -> Option<i64> {
        self.turn(message, state)
    }
}

impl Random for random_data::Program {
    fn new(random: &mut random_programs::Random) -> Self {
        random_data::program(random)
    }
    fn source(&self) -> String {
        self.source()
    }
    fn first(&self) -> Vec<i64> {
        Vec::new()
    }
    fn turn(&self, message: i64, _: &mut Vec<i64>) -> Option<i64> {
        self.turn(message)
    }
}

/// Counts of programs compared and refused for their size, and of turns that replied and failed.
fn compare<P: Random>(kind: &str, seed: u64, count: usize) -> [usize; 4] {
    let mut random = random_programs::Random(seed);
    let mut counts = [0; 4];
    for number in 0..count {
        let program = P::new(&mut random);
        let source = program.source();
        let module = match compile(&format!("{kind}{seed}"), &source) {
            Ok(module) => module,
            Err(error) if error.contains("E_NOMINAL_ATTOASSEMBLY_LIMIT") => {
                counts[1] += 1;
                continue;
            }
            Err(error) => panic!("program {number} of seed {seed}: {error}\n{source}"),
        };
        let listing = || atto_nominal_attoassembly::listing(&module);
        let plan = plan_tenant(&module).unwrap_or_else(|error| panic!("program {number} of seed {seed}: {error}\n{source}\n{}", listing()));
        counts[0] += 1;
        let (mut state, mut kept) = (program.first(), machine::empty(&plan));
        for message in MESSAGES {
            let expected = program.turn(message, &mut state);
            let given = machine::turn(&plan, &[message], &mut kept, 1_000_000)
                .ok()
                .map(|(reply, _)| reply[0]);
            assert_eq!(
                given,
                expected,
                "program {number} of seed {seed}, message {message}\n{source}\n{}",
                listing()
            );
            counts[if expected.is_some() { 2 } else { 3 }] += 1;
        }
    }
    counts
}

fn all<P: Random>(kind: &str) -> [usize; 4] {
    let all: Vec<[usize; 4]> = std::thread::scope(|scope| {
        let runs: Vec<_> = (1..=8u64)
            .map(|seed| scope.spawn(move || compare::<P>(kind, seed.wrapping_mul(0x9e37_79b9_7f4a_7c15), 400)))
            .collect();
        runs.into_iter().map(|run| run.join().expect("the same answers")).collect()
    });
    let sum = all.iter().fold([0; 4], |sum, run| std::array::from_fn(|at| sum[at] + run[at]));
    let [compared, refused, replied, failed] = sum;
    println!("{kind}: {compared} programs, {refused} too large, {replied} turns replied, {failed} failed");
    sum
}

#[test]
fn random_actors_mean_what_the_language_says() {
    let [compared, _, replied, failed] = all::<random_programs::Program>("actors");
    assert!(compared > 2000 && replied > 15_000 && failed > 2000);
}

#[test]
fn random_data_means_what_the_language_says() {
    let [compared, _, replied, failed] = all::<random_data::Program>("data");
    assert!(compared > 2000 && replied > 15_000 && failed > 2000);
}

/// Programs compared, refused for their size, messages with a reference, and references beside a number in the same cell.
fn mail(seed: u64, count: usize) -> [usize; 4] {
    use machine::Effect;
    use random_mail::Word;
    let mut random = random_programs::Random(seed);
    let mut counts = [0; 4];
    for number in 0..count {
        let program = random_mail::program(&mut random);
        let source = program.source();
        let about = || format!("program {number} of seed {seed}\n{source}");
        let actors = match actors(&format!("mail{seed}"), &source) {
            Ok(actors) => actors,
            Err(error) if error.contains("E_NOMINAL_ATTOASSEMBLY_LIMIT") => {
                counts[1] += 1;
                continue;
            }
            Err(error) => panic!("{error}: {}", about()),
        };
        let listing = |at: usize| atto_nominal_attoassembly::listing(&actors[at].module);
        let plans: Vec<_> = (actors.iter().map(|actor| plan_tenant(&actor.module)))
            .map(|plan| plan.unwrap_or_else(|error| panic!("{error}: {}", about())))
            .collect();
        let [asked, _, told, kept, sender] = plans.as_slice() else {
            panic!("{}", about())
        };
        counts[0] += 1;
        for _ in 0..4 {
            let (request, reply) = program.exchange(&mut random);
            let given = machine::turn(asked, &request, &mut machine::empty(asked), 100_000)
                .expect("a reply")
                .0;
            assert_eq!(given, reply, "{request:?} {}\n{}", about(), listing(0));
        }
        for by in [0, 1, 2, 100, 7] {
            let random_mail::Sent {
                message,
                arguments,
                sum: all,
                told: sent,
            } = program.sent(by);
            let (reply, effects) = machine::turn(sender, &[by], &mut [], 100_000).expect("a turn");
            assert!(reply.is_empty());
            let [
                Effect::Spawn(1, one),
                Effect::Spawn(1, two),
                Effect::Spawn(2, target),
                Effect::Send(to, words),
                Effect::Start(3, _, with),
            ] = effects.as_slice()
            else {
                panic!("{effects:?} {}", about())
            };
            assert_eq!(to, target);
            // A reference is sent by its slot, and the slot 0 is always empty.
            let number = |word: &Word| match word {
                Word::Number(number) => *number,
                Word::Sink(sink) => i64::from([*one, *two][*sink]),
                Word::Nobody => 0,
            };
            assert_eq!(
                *words,
                message.iter().map(number).collect::<Vec<_>>(),
                "{by} {}\n{}",
                about(),
                listing(4)
            );
            assert_eq!(
                *with,
                arguments.iter().map(number).collect::<Vec<_>>(),
                "{by} {}\n{}",
                about(),
                listing(4)
            );
            let references = |plan: &atto_assembly_validator::structured::Program, start: bool| {
                let words = plan.words.as_ref().expect("v8");
                let shape = if start {
                    words.start.as_ref().expect("a start step").arguments
                } else {
                    words.message
                };
                (0..shape.words)
                    .filter(|word| shape.is_actor(*word))
                    .map(usize::from)
                    .collect::<Vec<_>>()
            };
            let wanted = |words: &[Word], of: &[usize]| {
                (words.iter().enumerate()).all(|(at, word)| of.contains(&at) != matches!(word, Word::Number(_)))
            };
            assert!(
                wanted(&message, &references(told, false)) && wanted(&arguments, &references(kept, true)),
                "{}",
                about()
            );
            // Whoever gets it sends to the references that it found, in the order of the source.
            let effects = machine::turn(told, words, &mut [], 100_000).expect("a turn").1;
            let slot = |word: usize| {
                let found = effects.iter().find_map(|effect| match effect {
                    Effect::Receive(at, slot) if usize::from(*at) == word => Some(*slot),
                    _ => None,
                });
                found.expect("the reference in a slot")
            };
            let heard: Vec<Effect> = effects
                .iter()
                .filter(|effect| matches!(effect, Effect::Send(..)))
                .cloned()
                .collect();
            let expected: Vec<Effect> = sent.iter().map(|(word, sum)| Effect::Send(slot(*word), vec![*sum])).collect();
            assert_eq!(heard, expected, "{by} {}\n{}", about(), listing(2));
            counts[2] += usize::from(!sent.is_empty());
            counts[3] += sent.iter().filter(|(word, _)| *word >= program.mail_width()).count();
            // And the other keeps what it was started with, also when it starts again.
            let mut state = machine::empty(kept);
            for (first, starts) in [(true, 6), (false, 7)] {
                machine::start(kept, with, first, &mut state, 100_000).expect("a start");
                let fields: Vec<i64> = state
                    .chunks(8)
                    .map(|field| i64::from_le_bytes(field.try_into().expect("eight")))
                    .collect();
                assert_eq!(fields, [all, by, starts], "{by} {}\n{}", about(), listing(3));
            }
        }
    }
    counts
}

#[test]
fn random_mail_arrives_as_it_was_sent() {
    let all: Vec<[usize; 4]> = std::thread::scope(|scope| {
        let runs: Vec<_> = (1..=8u64)
            .map(|seed| scope.spawn(move || mail(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15), 150)))
            .collect();
        runs.into_iter().map(|run| run.join().expect("the same words")).collect()
    });
    let [compared, refused, references, last] = all.iter().fold([0; 4], |sum, run| std::array::from_fn(|at| sum[at] + run[at]));
    println!("mail: {compared} programs, {refused} too large, {references} messages with references, {last} of them last");
    assert!(compared > 800 && references > 1000 && last > 100);
}
