//! Strings in messages, replies and state, and the memory that they take.
#[path = "support/machine.rs"]
mod machine;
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
