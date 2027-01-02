//! Strings in messages, replies and state, and the memory that they take.
#[path = "support/machine.rs"]
mod machine;
#[path = "support/random_arrays.rs"]
mod random_arrays;
#[path = "support/random_numbers.rs"]
mod random_numbers;
#[path = "support/random_strings.rs"]
mod random_strings;
#[path = "support/strings.rs"]
mod strings;

use atto_assembly_validator::structured::{Program, plan_tenant, plan_tenant_module};
use atto_nominal_attoassembly::{Actor, Limits, compile_within};
use machine::Effect;
use std::path::Path;
use strings::Item;

fn actors(name: &str, limits: &Limits) -> Vec<(Actor, Program)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/actors")
        .join(name)
        .with_extension("atto");
    let program = atto_nominal_source::parse_file(&path).expect("a checked program");
    let actors = compile_within(&program, limits).expect("compiles");
    // What a host checks. The compiler has to count as the validator does, or it would promise too much.
    let modules: Vec<&[u8]> = actors.iter().map(|actor| &actor.module[..]).collect();
    let plans = plan_tenant_module(&modules).unwrap_or_else(|error| panic!("{name}: {error}"));
    for (actor, plan) in actors.iter().zip(&plans) {
        assert_eq!(actor.steps, plan.bodies().map(<[_]>::len).sum::<usize>(), "{}", actor.name);
    }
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

fn array<T: Clone + Into<Item>>(all: &[T]) -> Item {
    all.into()
}

/// What the WebAssembly compiler makes of the same functions, as `what n text|answer`.
const ERRORS: &str = include_str!("actors/errors.out");

#[test]
fn an_actor_reads_what_it_catches() {
    assert_eq!(ERRORS.lines().count(), 60);
    for limits in [Limits::default(), LITTLE] {
        let actors = actors("errors", &limits);
        for line in ERRORS.lines() {
            let (asked, answer) = line.split_once('|').expect("an answer");
            let mut words = asked.splitn(3, ' ');
            let mut next = || words.next().expect("a word");
            let message = [0, 1].map(|_| Item::from(next().parse::<i64>().expect("a number")));
            let message = [message.as_slice(), &[next().into()]].concat();
            let (actor, plan) = &actors[usize::from(asked.as_bytes()[0] >= b'4')];
            let given = strings::ask(plan, &actor.reply_words, &mut strings::nothing(plan), &message, 50_000_000);
            assert_eq!(given, Ok(vec![answer.into()]), "{asked}");
        }
    }
}

/// What the same functions answer as WebAssembly: `what n|answer`.
const GRIDS: &str = include_str!("actors/grids.out");

#[test]
fn arrays_hold_arrays() {
    assert_eq!(GRIDS.lines().count(), 56);
    let little = Limits { turn: 1 << 14, ..LITTLE };
    for limits in [Limits::default(), little] {
        let actors = actors("grids", &limits);
        for line in GRIDS.lines() {
            let (asked, answer) = line.split_once('|').expect("an answer");
            let (actor, plan) = &actors[usize::from(asked.as_bytes()[0] >= b'7')];
            let message: Vec<Item> = asked.split(' ').map(|n| n.parse::<i64>().expect("a number").into()).collect();
            let given = strings::ask(plan, &actor.reply_words, &mut strings::nothing(plan), &message, 50_000_000);
            assert_eq!(given, Ok(vec![answer.into()]), "{asked}");
        }
    }
}

#[test]
fn an_actor_gets_and_gives_arrays() {
    for limits in [Limits::default(), LITTLE] {
        let actors = actors("baskets", &limits);
        let (actor, plan) = &actors[0];
        let mut kept = strings::nothing(plan);
        let mut ask = |what: i64, items: &[Item], owner: &str, numbers: &[i64], labels: &[&str]| {
            let message = [what.into(), array(items), owner.into(), array(numbers), array(labels)];
            strings::ask(plan, &actor.reply_words, &mut kept, &message, 50_000_000)
        };
        let item = |name: &str, count: i64, fresh: i64| [Item::from(name), count.into(), fresh.into()];
        let none: [i64; 0] = [];
        let items = [item("pear", 3, 1), item("", 0 - 4, 0), item("ä€𝄞", 5, 1)].concat();
        assert_eq!(
            ask(1, &items, "Ann", &[7, 8], &[]),
            Ok(vec![
                array(&["Ann's_pear", "Ann's_", "Ann's_ä€𝄞"]),
                23.into(),
                array(&[6i64, -8, 10]),
                array(&[0i64, 1, 0])
            ])
        );
        let nothing = Ok(vec![array(&none), 0.into(), array(&none), array(&none)]);
        assert_eq!(ask(1, &[], "", &[], &[]), nothing);
        assert_eq!(ask(0, &items, "Ann", &[], &["x"]), nothing);
        let lines: Vec<String> = (0..6)
            .map(|at| format!("{}:{}................", at * 500, ["one", "two", ""][at * 500 % 3]))
            .collect();
        let counts: Vec<i64> = (0..6).map(|at| at * 500 + 3).collect();
        assert_eq!(
            ask(2, &[], "", &[1, 2], &["one", "two", ""]),
            Ok(vec![array(&lines), (7500 + 18 + 3).into(), array(&counts), array(&none)])
        );
        assert_eq!(
            ask(3, &items, "", &[2], &[]),
            Ok(vec![array(&["ä€𝄞"]), 2.into(), array(&none), array(&none)])
        );
        let line = "1000Ann................";
        assert_eq!(
            ask(4, &items, "Ann", &[], &[]),
            Ok(vec![
                array(&[line, "and", &format!("{line}!")]),
                1000.into(),
                array(&[1000i64, 5]),
                array(&[1i64])
            ])
        );
        assert_eq!(ask(3, &items, "", &[3], &[]), Err(machine::Failure::Trap));
        assert_eq!(ask(2, &[], "", &[1, 2], &[]), Err(machine::Failure::Trap));
        // No bool, and words that are no array.
        assert_eq!(ask(1, &item("pear", 3, 2), "", &[], &[]), Err(machine::Failure::Trap));
        assert_eq!(ask(1, &item("pear", 3, 1)[..2], "", &[], &[]), Err(machine::Failure::Trap));
        let (words, tail) = strings::packed(&[1.into(), array(&items), "".into(), array(&none), array(&none)]);
        for (at, word) in [
            (1, 1 << 32),
            (1, 24 << 32 | 1 << 20),
            (3, 7 << 32),
            (3, 8 << 32 | tail.len() as i64),
            (4, -1),
        ] {
            let mut words = words.clone();
            words[at] = word;
            let given = machine::turn_with_tail(plan, &words, &tail, None, &mut strings::nothing(plan), 1_000_000);
            assert_eq!(given.map(|done| done.reply), Err(machine::Failure::Trap), "{at} {word}");
        }
        // A string of an element that ends behind the message.
        let mut broken = tail.clone();
        broken[4] = 200;
        let given = machine::turn_with_tail(plan, &words, &broken, None, &mut strings::nothing(plan), 1_000_000);
        assert_eq!(given.map(|done| done.reply), Err(machine::Failure::Trap));
    }
}

#[test]
fn an_actor_keeps_arrays() {
    for limits in [Limits::default(), LITTLE] {
        let actors = actors("baskets", &limits);
        let (_, plan) = &actors[2];
        let seen = &actors[1].0.message_words;
        let mut kept = strings::nothing(plan);
        let (mut a, mut log, mut marks, mut turns, mut total): (Vec<i64>, String, Vec<i64>, i64, i64) = Default::default();
        let steps = [
            (0, 9),
            (1, 4),
            (1, 6),
            (5, 77),
            (4, 1),
            (2, 0),
            (0, 0),
            (3, 40),
            (1, 8),
            (4, 2),
            (2, 0),
            (5, 1),
            (3, 1),
            (0, 0),
        ];
        for (what, number) in steps {
            let more = [number, turns, 1];
            let (words, tail) = strings::packed(&[what.into(), number.into(), array(&more), 1.into(), "".into()]);
            let done = machine::turn_with_tail(plan, &words, &tail, None, &mut kept, 10_000_000);
            match what {
                1 => {
                    a.push(number);
                    marks.push((number > 5).into());
                }
                2 => {
                    (0..20).for_each(|at| a.push((at * 100).to_string().len() as i64 + 24));
                    log = "1900........................".into();
                }
                3 => a = vec![number, number + 1, 7],
                4 if a.len() < 6 => {
                    assert_eq!(done, Err(machine::Failure::Trap));
                    continue;
                }
                4 => {
                    a[0] = number;
                    a[5] = 1;
                }
                5 => log += &format!("+{number}"),
                _ => {}
            }
            total += more.iter().sum::<i64>();
            turns += 1;
            let done = done.unwrap_or_else(|failure| panic!("{what} {number}: {failure:?}"));
            let Some(Effect::SendTail(_, words, tail)) = done.effects.last() else {
                panic!("{:?}", done.effects)
            };
            let wanted = vec![
                total.into(),
                array(&a),
                log.as_str().into(),
                array(&marks),
                array(&vec![2i64; marks.len()]),
            ];
            assert_eq!(strings::opened(words, tail, seen), wanted, "{what} {number}");
        }
    }
}

/// What `churn` in lists.atto gives.
fn churned(word: &str, rounds: i64) -> String {
    let (mut rows, mut lost): (Vec<String>, Vec<String>) = Default::default();
    let mut gone = 0;
    for i in 0..rounds {
        rows.push(format!("{word}{i}"));
        if rows.len() > 10 {
            let last = rows.pop().expect("a row");
            if lost.len() == 4 {
                lost = vec![last];
            } else {
                lost.push(last + "!");
            }
            let place = i as usize % 10;
            rows[place] = rows[place].replace('1', "") + ".";
            if rows[place].chars().count() > 20 {
                rows[place] = "new".into();
            }
            gone += 1;
        }
    }
    let lost: String = lost.iter().map(|lost| format!("[{lost}]")).collect();
    let rows = rows.iter().map(|row| {
        let size = row.chars().count();
        format!(",{row}:{size}{}", if size > 3 { "L" } else { "" })
    });
    format!("{lost}{rounds}/{gone}{}", rows.collect::<String>())
}

fn pascal(lines: i64) -> i64 {
    let next = |line: Vec<i64>| {
        let inner = line.windows(2).map(|two| (two[0] + two[1]) % 1000);
        [1].into_iter().chain(inner).chain([1]).collect()
    };
    (0..lines).fold(vec![1], |line, _| next(line)).iter().sum()
}

#[test]
fn an_actor_does_everything_with_arrays() {
    for turn in [1 << 12, 1 << 14, 1 << 16] {
        let limits = Limits { turn, ..LITTLE };
        let actors = actors("lists", &limits);
        let [(actor, plan)] = actors.as_slice() else { panic!("one actor") };
        let mut kept = strings::nothing(plan);
        let mut ask = |what: i64, text: &str, number: i64| {
            let message = [what.into(), text.into(), number.into()];
            strings::ask(plan, &actor.reply_words, &mut kept, &message, 50_000_000)
        };
        let answer = |text: &str, number: i64| Ok(vec![Item::from(text), number.into()]);
        let failed = Err(machine::Failure::Trap);
        assert_eq!(ask(1, "", 0), answer("", 0));
        assert_eq!(ask(1, "", 100), answer("", 328350));
        assert_eq!(ask(2, "", 6), answer("-3_0_5_5_6_7_9_", 7));
        assert_eq!(ask(3, "€", 1), answer("[ä€][€][][€€]€€€", 4));
        assert_eq!(ask(3, "ab", 4), answer("[äab][ab][][abab]ababnone", 4));
        assert_eq!(ask(3, "", i64::MIN), answer("[ä][][][]none", 4));
        assert_eq!(ask(3, "", i64::MAX), answer("[ä][][][]none", 4));
        // As in cases.tsv, where the actor runs natively.
        assert_eq!(
            churned("row", 25),
            "[row22][row23!][row24!]25/15,row0..:6L,row..:5L,row2..:6L,row3..:6L,row4..:6L,row5.:5L,row6.:5L,row7.:5L,row8.:5L,row9.:5L"
        );
        for rounds in [0, 1, 10, 11, 25, 700] {
            assert_eq!(
                ask(4, "row", rounds),
                answer(&churned("row", rounds), 0),
                "{rounds} rounds in {turn}"
            );
        }
        assert_eq!(ask(5, "n", 7), answer("rows5,n0,n1,n3,n4,n6", 8));
        assert_eq!(ask(6, "", 40), answer("", pascal(40)));
        assert_eq!(ask(7, "", 4), answer("", 16));
        for outside in [5, -1, i64::MAX, i64::MIN] {
            assert_eq!(ask(7, "", outside), Err(machine::Failure::Trap));
            assert_eq!(ask(8, "", outside), failed);
        }
        assert_eq!(ask(8, "", 3), answer("", 9));
        assert_eq!(ask(9, "", 3), answer("truefalsetrue", 121));
        assert_eq!(ask(9, "", 4), answer("falsetruetrue", 112));
        for text in ["", "b", "a,_b,_,_c", ",_", "abcb_ä,_€", "bb"] {
            let backwards = text.split('b').fold(String::new(), |out, part| format!("{part}.{out}"));
            let mut parts: Vec<String> = text.split(",_").map(String::from).collect();
            parts[0] += &"x".repeat(200);
            let shown: String = parts.iter().map(|part| format!("[{part}]")).collect();
            let found = parts.len() * 100 + text.split('b').count();
            assert_eq!(ask(11, text, 200), answer(&(backwards + &shown), found as i64));
        }
        let letters = ["", "a", "aä€𝄞z", "\u{7f}\u{80}\u{7ff}\u{800}\u{ffff}\u{10000}\u{10ffff}", "\0b"];
        let points = [0, 0x7f, 0x80, 0x7ff, 0x800, 0xd7ff, 0xe000, 0xffff, 0x10000, 0x10ffff];
        for text in letters {
            let backwards: String = text.chars().rev().collect();
            for point in points {
                let one = char::from_u32(point).expect("a character");
                assert_eq!(ask(12, text, point.into()), answer(&format!("{backwards}A{one}B"), 3));
            }
            for point in [-1, 0xd800, 0xdfff, 0x110000, i64::MAX, i64::MIN] {
                assert_eq!(ask(12, text, point), answer(&backwards, -1));
            }
        }
        assert_eq!(ask(13, "abc", 0), failed);
        for rounds in 1..200 {
            let (last, now) = (if rounds == 1 { -2 } else { rounds - 2 }, rounds - 1);
            let expected = format!("{last}{},{}[bag][{now}]{}[bag][{now}]", 2 * last, 2 * now, 2 * now);
            assert_eq!(ask(10, "", rounds), answer(&expected, 0), "{rounds} rounds in {turn}");
        }
        // 1,000 numbers need 8,000 bytes, and up to three times as much while the array grows.
        assert_eq!(ask(1, "", 1000), if turn > 1 << 13 { answer("", 332833500) } else { failed });
    }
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

/// Counts of programs compared and refused for their size, of answers, of turns that fail as they must, and not clear.
fn random(seed: u64, count: usize, limits: &Limits) -> [usize; 5] {
    let mut random = random_numbers::Random(seed);
    let mut counts = [0; 5];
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
            let Some(expected) = program.turn(n, one, two, &mut state) else {
                counts[4] += 1;
                continue;
            };
            let given = strings::ask(
                &plan,
                &actor.reply_words,
                &mut kept,
                &[n.into(), one.into(), two.into()],
                50_000_000,
            );
            let about = || format!("message {at} {n} {one:?} {two:?} of {}", about());
            match expected {
                Ok((text, sum, all)) => {
                    assert_eq!(given, Ok(vec![text.into(), sum.into(), all.into()]), "{}", about());
                    counts[2] += 1;
                }
                Err(_) => {
                    assert_eq!(given, Err(machine::Failure::Trap), "{}", about());
                    counts[3] += 1;
                }
            }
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
    let all: Vec<[usize; 5]> = std::thread::scope(|scope| {
        let runs: Vec<_> = (1..=8u64)
            .map(|seed| scope.spawn(move || random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15), 150, &limits)))
            .collect();
        runs.into_iter().map(|run| run.join().expect("the same answers")).collect()
    });
    let sum = all.iter().fold([0; 5], |sum, run| std::array::from_fn(|at| sum[at] + run[at]));
    let [compared, refused, answers, failures, unclear] = sum;
    println!("strings: {compared} programs, {refused} too large, {answers} answers, {failures} failures, {unclear} not clear");
    assert!(compared > 800 && answers > 3000 && failures > 100);
}

/// Counts of programs compared and refused for their size, of answers, of turns that fail as they must, and not clear.
fn random_with_arrays(seed: u64, count: usize, limits: &Limits) -> [usize; 5] {
    let mut random = random_numbers::Random(seed);
    let mut counts = [0; 5];
    for number in 0..count {
        let program = random_arrays::program(&mut random);
        let source = program.source();
        let about = || format!("program {number} of seed {seed}\n{source}");
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("arrays{seed}-{}.atto", limits.turn));
        std::fs::write(&path, &source).expect("write");
        let checked = atto_nominal_source::parse_file(&path).unwrap_or_else(|error| panic!("{error}: {}", about()));
        let (actor, out) = match compile_within(&checked, limits) {
            Ok(mut actors) => (actors.pop().expect("an actor"), actors.pop().map(|out| out.message_words)),
            Err(error) if error.contains("E_NOMINAL_ATTOASSEMBLY_LIMIT") => {
                counts[1] += 1;
                continue;
            }
            Err(error) => panic!("{error}: {}", about()),
        };
        let plan = plan_tenant(&actor.module).unwrap_or_else(|error| panic!("{error}: {}", about()));
        counts[0] += 1;
        let (mut state, mut kept) = (program.first(), strings::nothing(&plan));
        if actor.start_words.is_some() {
            let started = machine::turn_with_tail(&plan, &[], &[], Some(true), &mut kept, 1_000_000);
            started.unwrap_or_else(|failure| panic!("{failure:?}: {}", about()));
        }
        for (at, n) in NUMBERS.into_iter().enumerate() {
            let texts = |from: usize| (0..from % 4).map(move |more| TEXTS[(from + more * 3) % 8].to_string());
            let sent = random_arrays::Sent {
                n,
                one: TEXTS[at].into(),
                two: TEXTS[(at * 3 + number) % 8].into(),
                x: (0..(at + number) % 5).map(|more| n + more as i64 * 3).collect(),
                w: texts(at + number).collect(),
                p: texts(at + 2).zip([n, 9, -2]).collect(),
            };
            let Some(expected) = program.turn(&sent, &mut state) else {
                counts[4] += 1;
                continue;
            };
            counts[if expected.is_ok() { 2 } else { 3 }] += 1;
            let pairs = sent
                .p
                .iter()
                .flat_map(|(text, number)| [Item::from(text.clone()), Item::from(*number)]);
            let message = [
                n.into(),
                sent.one.into(),
                sent.two.into(),
                array(&sent.x),
                array(&sent.w),
                Item::Array(pairs.collect()),
                1.into(),
            ];
            let message = if program.general { &message[..] } else { &message[..6] };
            let given = if program.general {
                let (words, tail) = strings::packed(message);
                machine::turn_with_tail(&plan, &words, &tail, None, &mut kept, 50_000_000).map(|done| {
                    let Some(Effect::SendTail(_, words, tail)) = done.effects.last() else {
                        panic!("{:?}: {}", done.effects, about())
                    };
                    strings::opened(words, tail, out.as_ref().expect("the other actor"))
                })
            } else {
                strings::ask(&plan, &actor.reply_words, &mut kept, message, 50_000_000)
            };
            assert_eq!(given, expected.map_err(|()| machine::Failure::Trap), "message {at} of {}", about());
        }
    }
    counts
}

#[test]
fn random_arrays_mean_what_the_language_says() {
    let limits = Limits {
        turn: 1 << 16,
        state: 1 << 10,
        start: 1 << 10,
    };
    let all: Vec<[usize; 5]> = std::thread::scope(|scope| {
        let runs: Vec<_> = (1..=8u64)
            .map(|seed| scope.spawn(move || random_with_arrays(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15), 150, &limits)))
            .collect();
        runs.into_iter().map(|run| run.join().expect("the same answers")).collect()
    });
    let [compared, refused, answers, failed, unclear] = all.iter().fold([0; 5], |sum, run| std::array::from_fn(|at| sum[at] + run[at]));
    println!("arrays: {compared} programs, {refused} too large, {answers} answers, {failed} failures, {unclear} not clear");
    assert!(compared > 800 && answers > 2000);
}
