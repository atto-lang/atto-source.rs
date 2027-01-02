//! Strings in messages, replies and state, and the memory that they take.
#[path = "support/machine.rs"]
mod machine;
#[path = "support/random_numbers.rs"]
mod random_numbers;
#[path = "support/random_strings.rs"]
mod random_strings;
#[path = "support/strings.rs"]
mod strings;

use atto_assembly_validator::structured::{Program, plan_tenant};
use atto_nominal_attoassembly::{Actor, Limits, compile_within};
use std::path::Path;
use strings::Item;

fn actors(name: &str, limits: &Limits) -> Vec<(Actor, Program)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/actors")
        .join(name)
        .with_extension("atto");
    let program = atto_nominal_source::parse_file(&path).expect("a checked program");
    let actors = compile_within(&program, limits).expect("compiles");
    (actors.into_iter())
        .map(|actor| {
            let plan = plan_tenant(&actor.module).unwrap_or_else(|error| panic!("{}: {error}", actor.name));
            (actor, plan)
        })
        .collect()
}

/// What `long` in notes.atto gives.
fn long(part: &str) -> String {
    let (mut out, mut last) = (String::new(), "-".to_string());
    for i in 0..3000 {
        let line = format!("{i}{part}");
        if line.contains('7') {
            continue;
        }
        if i % 100 == 0 {
            out.clear();
        }
        out += &line;
        last = line;
    }
    out + "|" + &last
}

fn again(made: &str) -> String {
    (1..=300)
        .rev()
        .fold(made.to_string(), |made, n| (made + &n.to_string()).replace('0', ""))
}

/// The least memory that a turn can have. What the actor makes is hundreds of times as much.
const LITTLE: Limits = Limits {
    turn: 4096,
    state: 1024,
    start: 64,
};

#[test]
fn an_actor_does_everything_with_strings() {
    everything(&Limits::default());
    everything(&LITTLE);
}

fn everything(limits: &Limits) {
    let actors = actors("notes", limits);
    let [(actor, plan)] = actors.as_slice() else { panic!("one actor") };
    let mut kept = strings::nothing(plan);
    let mut ask = |what: i64, text: &str, other: &str| {
        let message = [what.into(), text.into(), other.into()];
        strings::ask(plan, &actor.reply_words, &mut kept, &message, 10_000_000)
    };
    let answer = |text: &str, number: i64, all: &str| Ok(vec![Item::from(text), number.into(), all.into()]);
    let first = "log:_ä/";
    assert_eq!(ask(0, "", ""), answer("", 0, first));
    assert_eq!(ask(2, "añb", "€𝄞"), answer("añb€𝄞añb", 8, first));
    assert_eq!(ask(2, "", ""), answer("", 0, first));
    assert_eq!(ask(3, "abcabcab", "ab"), answer("<>c<>c<>", 1, first));
    assert_eq!(ask(3, "aaaaa", "aa"), answer("<><>a", 1, first));
    assert_eq!(ask(3, "abc", "abcd"), answer("abc", 0, first));
    assert_eq!(ask(3, "abc", ""), Err(machine::Failure::Trap));
    assert_eq!(ask(4, "one", "!"), answer("", 1, first));
    assert_eq!(ask(4, "twofold", "!"), answer("", 2, first));
    assert_eq!(ask(4, "tw", "!"), answer("no_number:_tw!", 0, first));
    assert_eq!(ask(5, "x", "x"), answer("true-92233720368547758081", 0, first));
    assert_eq!(ask(5, "x0123456789", "x"), answer("false-922337203685477580811", 0, first));
    assert_eq!(ask(6, "-part-", ""), answer(&long("-part-"), long("-part-").len() as i64, first));
    assert_eq!(ask(7, "x0y", ""), answer("", again("x0y").len() as i64, first));
    assert_eq!(ask(1, "more", "last one"), answer("kept", 0, "log:_ä,_more/last one"));
    assert_eq!(ask(8, "why", ""), Err(machine::Failure::Trap));
    assert_eq!(ask(1, "", ""), answer("kept", 0, "log:_ä,_more,_/"));
    assert_eq!(ask(9, "round ", ""), answer("many", 0, "log:_ä,_more,_/round 1999"));
    assert_eq!(ask(0, "", ""), answer("", 0, "log:_ä,_more,_/round 1999"));
}

/// A turn whose strings do not fit fails, and the state stays as it was.
#[test]
fn strings_that_do_not_fit_fail_the_turn() {
    let actors = actors("notes", &Limits { turn: 8192, ..LITTLE });
    let [(actor, plan)] = actors.as_slice() else { panic!("one actor") };
    let mut kept = strings::nothing(plan);
    let mut ask = |what: i64, text: &str, other: &str| {
        let message = [what.into(), text.into(), other.into()];
        strings::ask(plan, &actor.reply_words, &mut kept, &message, 10_000_000).map(|answer| answer[2].clone())
    };
    let half = "x".repeat(510);
    assert_eq!(ask(1, "", &half), Ok(format!("log:_ä,_/{half}").into()));
    // The state may have 1,024 bytes, and each string takes a multiple of 8: 513 and 510 are too many.
    assert_eq!(ask(1, &half, &half), Err(machine::Failure::Trap));
    assert_eq!(ask(1, &"y".repeat(502), &half), Err(machine::Failure::Trap));
    assert_eq!(
        ask(1, &"y".repeat(490), &half),
        Ok(format!("log:_ä,_,_{}/{half}", "y".repeat(490)).into())
    );
    // And a turn 8,192, for the message, the answer and its copy in the reply.
    assert_eq!(ask(2, &"z".repeat(2000), ""), Err(machine::Failure::Trap));
    let same = format!("log:_ä,_,_{}/{half}", "y".repeat(490));
    assert_eq!(ask(0, "", ""), Ok(same.into()));
}

#[test]
fn the_memory_has_to_be_possible() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/actors/notes.atto");
    let program = atto_nominal_source::parse_file(&path).expect("a checked program");
    let fine = Limits::default();
    let wrong = [
        Limits { turn: 2048, ..fine },
        Limits { turn: 1 << 21, ..fine },
        Limits { turn: 5000, ..fine },
        Limits { turn: 4096, ..fine },
        Limits { state: 32, ..fine },
        Limits {
            start: 1 << 17,
            turn: 1 << 20,
            ..fine
        },
    ];
    for limits in wrong {
        let error = compile_within(&program, &limits).err().expect("refused");
        assert!(error.contains("E_NOMINAL_ATTOASSEMBLY_LIMITS"), "{limits:?}: {error}");
    }
}

const NUMBERS: [i64; 8] = [0, 7, 3, -1, 7, 250, 2, 1];
const TEXTS: [&str; 8] = ["", "a", "ab-ab", "ä€x", "0", "some words of it", "b", "baba"];

/// Counts of programs compared and refused for their size, and of answers compared and not clear.
fn random(seed: u64, count: usize, limits: &Limits) -> [usize; 4] {
    let mut random = random_numbers::Random(seed);
    let mut counts = [0; 4];
    for number in 0..count {
        let program = random_strings::program(&mut random);
        let source = program.source();
        let about = || format!("program {number} of seed {seed}\n{source}");
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("strings{seed}-{}.atto", limits.turn));
        std::fs::write(&path, &source).expect("write");
        let checked = atto_nominal_source::parse_file(&path).unwrap_or_else(|error| panic!("{error}: {}", about()));
        let actor = match compile_within(&checked, limits) {
            Ok(mut actors) => actors.remove(0),
            Err(error) if error.contains("E_NOMINAL_ATTOASSEMBLY_LIMIT") => {
                counts[1] += 1;
                continue;
            }
            Err(error) => panic!("{error}: {}", about()),
        };
        let plan = plan_tenant(&actor.module).unwrap_or_else(|error| panic!("{error}: {}", about()));
        counts[0] += 1;
        let (mut state, mut kept) = (program.first(), strings::nothing(&plan));
        for (at, n) in NUMBERS.into_iter().enumerate() {
            let (one, two) = (TEXTS[at], TEXTS[(at * 3 + number) % 8]);
            let Some((text, sum, all)) = program.turn(n, one, two, &mut state) else {
                counts[3] += 1;
                continue;
            };
            let expected = Ok(vec![text.into(), sum.into(), all.into()]);
            let given = strings::ask(
                &plan,
                &actor.reply_words,
                &mut kept,
                &[n.into(), one.into(), two.into()],
                50_000_000,
            );
            assert_eq!(given, expected, "message {at} {n} {one:?} {two:?} of {}", about());
            counts[2] += 1;
        }
    }
    counts
}

#[test]
fn random_strings_mean_what_the_language_says() {
    // So little that a loop has to give memory back every few rounds.
    let limits = Limits {
        turn: 1 << 15,
        state: 1 << 10,
        start: 1 << 10,
    };
    let all: Vec<[usize; 4]> = std::thread::scope(|scope| {
        let runs: Vec<_> = (1..=8u64)
            .map(|seed| scope.spawn(move || random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15), 150, &limits)))
            .collect();
        runs.into_iter().map(|run| run.join().expect("the same answers")).collect()
    });
    let [compared, refused, answers, unclear] = all.iter().fold([0; 4], |sum, run| std::array::from_fn(|at| sum[at] + run[at]));
    println!("strings: {compared} programs, {refused} too large, {answers} answers, {unclear} not clear");
    assert!(compared > 800 && answers > 3000);
}
