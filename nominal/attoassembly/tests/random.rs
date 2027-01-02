//! Random actors give what the language says, however the compiler writes them.
#[path = "support/machine.rs"]
mod machine;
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

/// Counts of programs compared and refused for their size, and of turns that replied and failed.
fn compare(seed: u64, count: usize) -> [usize; 4] {
    let mut random = random_programs::Random(seed);
    let mut counts = [0; 4];
    for number in 0..count {
        let program = random_programs::program(&mut random);
        let source = program.source();
        let module = match compile(&format!("random{seed}"), &source) {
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

#[test]
fn random_actors_mean_what_the_language_says() {
    let seeds: Vec<u64> = (1..=8).collect();
    let all: Vec<[usize; 4]> = std::thread::scope(|scope| {
        let runs: Vec<_> = seeds
            .iter()
            .map(|seed| scope.spawn(|| compare(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15), 400)))
            .collect();
        runs.into_iter().map(|run| run.join().expect("the same answers")).collect()
    });
    let [compared, refused, replied, failed] = all.iter().fold([0; 4], |sum, run| std::array::from_fn(|at| sum[at] + run[at]));
    println!("{compared} programs, {refused} too large, {replied} turns replied, {failed} failed");
    assert!(compared > 2000 && replied > 15_000 && failed > 2000);
}
