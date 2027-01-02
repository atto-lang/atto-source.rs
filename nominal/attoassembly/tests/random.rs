//! Random actors give what the language says, however the compiler writes them.
#[path = "support/machine.rs"]
mod machine;
#[path = "support/random_data.rs"]
mod random_data;
#[path = "support/random_programs.rs"]
mod random_programs;

use atto_assembly_validator::structured::plan_tenant;
use std::path::Path;

fn compile(name: &str, source: &str) -> Result<Vec<u8>, String> {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name).with_extension("atto");
    std::fs::write(&path, source).expect("write");
    let program = atto_nominal_source::parse_file(&path)?;
    Ok(atto_nominal_attoassembly::compile(&program)?.remove(0).module)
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
            let given = machine::turn(&plan, message, &mut kept, 1_000_000).ok().map(|(reply, _)| reply);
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
