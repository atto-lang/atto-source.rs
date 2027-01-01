//! Faithful port of `atto-source.forge/tests/typed_ai_native_v1_test.cpp`.
//!
//! Every `CHECK` in the C++ test is reproduced here, in the same order,
//! with a running counter. The final assertion pins the total at the
//! C++ test's reported `NATIVE_HOST_CHECKS=262381`, so any drift in the
//! port (a dropped case, a changed loop bound) fails loudly.

use atto_typed_ai::{decode, Field, Kind, Phase, Plan, Record, Status, MAX_INPUT};

const GOOD: &[u8] = br#"{"name":"Alice","active":true,"age":42}"#;

fn fields() -> [Field<'static>; 3] {
    [
        Field {
            name: "age",
            kind: Kind::Integer,
        },
        Field {
            name: "name",
            kind: Kind::String,
        },
        Field {
            name: "active",
            kind: Kind::Boolean,
        },
    ]
}

struct Counter(usize);

impl Counter {
    fn check(&mut self, cond: bool, what: &str) {
        self.0 += 1;
        assert!(cond, "check #{n} failed: {what}", n = self.0);
    }
}

#[test]
fn forge_native_port() {
    let mut c = Counter(0);
    let plan = Plan::new(&fields());
    let mut out = Record::default();

    c.check(decode(GOOD, &plan, false, &mut out) == Status::Ok, "decode good");
    c.check(
        out.count == 3 && out.values[0].integer == 42 && out.values[2].boolean,
        "good values",
    );
    c.check(out.values[1].string_bytes() == b"Alice", "good name");

    c.check(
        decode(
            br#"{"age":-9223372036854775808,"name":"\uD83D\uDE00","active":false}"#,
            &plan,
            false,
            &mut out,
        ) == Status::Ok,
        "decode min + surrogate pair",
    );
    c.check(out.values[0].integer == i64::MIN && out.values[1].length == 4, "min + emoji length");

    c.check(
        decode(
            br#"{"age":9223372036854775807,"name":"\u0000","active":true}"#,
            &plan,
            false,
            &mut out,
        ) == Status::Ok,
        "decode max + nul",
    );
    c.check(
        out.values[0].integer == i64::MAX && out.values[1].length == 1 && out.values[1].string[0] == 0,
        "max + nul value",
    );

    let bad: &[&[u8]] = &[
        br#"{}"#,
        br#"{"age":1,"age":2,"name":"x","active":true}"#,
        br#"{"age":1,"\u0061ge":2,"name":"x","active":true}"#,
        br#"{"age":9223372036854775808,"name":"x","active":true}"#,
        br#"{"age":-9223372036854775809,"name":"x","active":true}"#,
        br#"{"age":01,"name":"x","active":true}"#,
        br#"{"age":1.2,"name":"x","active":true}"#,
        br#"{"age":1e1,"name":"x","active":true}"#,
        br#"{"age":"1","name":"x","active":true}"#,
        br#"{"age":1,"name":"\uD800","active":true}"#,
        br#"{"age":1,"name":"\uDC00","active":true}"#,
        br#"{"age":1,"name":"\uD800\u0000","active":true}"#,
        br#"{"age":1,"name":"x","active":null}"#,
        br#"{"age":1,"name":"x","active":true,}"#,
        br#"{"age":1,"name":"x","active":true}x"#,
        br#"{"age":1,"name":"x","active":true"#,
        br#"{"age":1,"name":"x","extra":true}"#,
        b"{\"age\":1,\"name\":\"\xc0\x80\",\"active\":true}",
        b"{\"age\":1,\"name\":\"\xed\xa0\x80\",\"active\":true}",
        b"{\"age\":1,\"name\":\"\xf4\x90\x80\x80\",\"active\":true}",
    ];
    for bad_input in bad {
        c.check(decode(bad_input, &plan, false, &mut out) != Status::Ok, "bad input rejected");
        // A failed decode leaves the previous output unchanged.
        c.check(out.values[0].integer == i64::MAX, "output unchanged on failure");
    }

    c.check(
        decode(br#"{"age":1,"name":"x","active":true,}"#, &plan, true, &mut out) == Status::Ok && out.repaired,
        "recover trailing comma",
    );
    c.check(
        decode(br#"{"age":1,"name":"x",}"#, &plan, true, &mut out) != Status::Ok,
        "recover still requires all fields",
    );

    let duplicate = [
        Field {
            name: "age",
            kind: Kind::Integer,
        },
        Field {
            name: "age",
            kind: Kind::String,
        },
    ];
    c.check(
        decode(GOOD, &Plan::new(&duplicate), false, &mut out) == Status::Schema,
        "duplicate plan is schema",
    );
    c.check(
        decode(GOOD, &Plan::new(&[]), false, &mut out) == Status::Schema,
        "empty plan is schema",
    );

    for split in 1..GOOD.len() {
        let mut r = atto_typed_ai::Request::new(&plan, false, MAX_INPUT, 2, 1, 100);
        c.check(r.append(1, 0, &GOOD[..split]) == Status::Ok, "split first append");
        c.check(r.append(1, 1, &GOOD[split..]) == Status::Ok, "split second append");
        c.check(r.finish(1, 2, &mut out) == Status::Ok, "split finish");
        c.check(out.values[0].integer == 42 && r.phase() == Phase::Committed, "split committed");
        c.check(r.cancel(1) == Status::Terminal, "cancel after commit is terminal");
    }

    for n in 0..GOOD.len() {
        c.check(decode(&GOOD[..n], &plan, false, &mut out) != Status::Ok, "proper prefix rejected");
    }

    let mut mutation = [0u8; 128];
    for i in 0..GOOD.len() {
        for b in 0..=255u8 {
            mutation[..GOOD.len()].copy_from_slice(GOOD);
            mutation[i] = b;
            let mut before = Record {
                count: 99,
                ..Record::default()
            };
            let s = decode(&mutation[..GOOD.len()], &plan, false, &mut before);
            c.check(
                if s == Status::Ok { before.count == 3 } else { before.count == 99 },
                "mutation either decodes or leaves output untouched",
            );
        }
    }

    let mut retry = atto_typed_ai::Request::new(&plan, false, GOOD.len(), 64, 2, 100);
    c.check(retry.append(1, 2, b"{") == Status::Ok, "retry seed append");
    c.check(
        retry.retry(1, 3) == Status::Ok && retry.epoch() == 2 && retry.used() == 1,
        "retry advances epoch, keeps credit",
    );
    c.check(retry.append(1, 4, GOOD) == Status::Stale, "old epoch is stale");
    c.check(
        retry.append(2, 4, GOOD) == Status::Budget && retry.phase() == Phase::Failed,
        "retry does not replenish byte credit",
    );

    let mut cancel = atto_typed_ai::Request::new(&plan, false, MAX_INPUT, 2, 1, 100);
    c.check(cancel.append(1, 0, GOOD) == Status::Ok, "cancel seed append");
    c.check(cancel.cancel(1) == Status::Ok, "cancel ok");
    c.check(
        cancel.finish(1, 1, &mut out) == Status::Terminal && cancel.phase() == Phase::Cancelled,
        "finish after cancel is terminal",
    );

    let mut timeout = atto_typed_ai::Request::new(&plan, false, MAX_INPUT, 2, 1, 100);
    c.check(timeout.append(1, 99, GOOD) == Status::Ok, "timeout seed append");
    c.check(
        timeout.finish(1, 100, &mut out) == Status::Terminal && timeout.phase() == Phase::TimedOut,
        "finish at deadline times out",
    );

    let invalid = atto_typed_ai::Request::new(&plan, false, 0, 1, 1, 100);
    c.check(invalid.phase() == Phase::Failed, "zero byte limit is failed");

    // The request owns a descriptor copy: mutating the source after
    // construction must not change the bound plan.
    let mut name = String::from("age");
    let source = [
        Field {
            name: &name,
            kind: Kind::Integer,
        },
        Field {
            name: "name",
            kind: Kind::String,
        },
        Field {
            name: "active",
            kind: Kind::Boolean,
        },
    ];
    let mutable_source = Plan::new(&source);
    let mut bound = atto_typed_ai::Request::new(&mutable_source, false, MAX_INPUT, 2, 1, 100);
    name.replace_range(..1, "x");
    c.check(bound.append(1, 0, GOOD) == Status::Ok, "bound append after source mutation");
    c.check(bound.finish(1, 1, &mut out) == Status::Ok, "bound finish after source mutation");

    // Independently model all length-five histories over seven commands.
    // 7^5 histories compare status, epoch, credit and phase after each command.
    for history in 0..16_807u32 {
        let mut r = atto_typed_ai::Request::new(&plan, false, GOOD.len() + 1, 3, 2, 100);
        let mut phase = Phase::Open;
        let mut epoch: u32 = 1;
        let mut attempts: u32 = 1;
        let mut chunks: u32 = 0;
        let mut used: usize = 0;
        let mut current: u32 = 0;
        let mut word = history;
        for step in 0..5u64 {
            let cmd = word % 7;
            word /= 7;
            let mut expected = Status::Ok;
            if cmd == 4 {
                expected = Status::Stale;
            } else if phase != Phase::Open {
                expected = Status::Terminal;
            } else if cmd == 6 {
                phase = Phase::TimedOut;
                expected = Status::Terminal;
            } else if cmd == 3 {
                phase = Phase::Cancelled;
            } else if cmd == 2 {
                if attempts == 2 || used == GOOD.len() + 1 || chunks == 3 {
                    phase = Phase::Failed;
                    expected = Status::Budget;
                } else {
                    attempts += 1;
                    epoch += 1;
                    current = 0;
                }
            } else if cmd == 5 {
                if current == 1 {
                    phase = Phase::Committed;
                } else {
                    phase = Phase::Failed;
                    expected = Status::Syntax;
                }
            } else {
                let n = if cmd == 0 { GOOD.len() } else { 1 };
                if chunks == 3 || n > GOOD.len() + 1 - used {
                    phase = Phase::Failed;
                    expected = Status::Budget;
                } else {
                    used += n;
                    chunks += 1;
                    current = if current == 0 && cmd == 0 { 1 } else { 2 };
                }
            }
            let e = r.epoch();
            let mut result = Record {
                count: 99,
                ..Record::default()
            };
            let actual = match cmd {
                0 => r.append(e, step, GOOD),
                1 => r.append(e, step, b"{"),
                2 => r.retry(e, step),
                3 => r.cancel(e),
                4 => r.append(0, step, GOOD),
                5 => r.finish(e, step, &mut result),
                _ => r.append(e, 100, GOOD),
            };
            // Failed final parse may return a detailed syntax/type/field error.
            c.check(
                actual == expected || (cmd == 5 && expected == Status::Syntax && matches!(actual, Status::Field | Status::Type)),
                "history status matches model",
            );
            c.check(
                r.phase() == phase && r.used() == used && r.epoch() == epoch as u64,
                "history phase/credit/epoch match model",
            );
            c.check(
                result.count == if cmd == 5 && actual == Status::Ok { 3 } else { 99 },
                "history result count matches model",
            );
        }
    }

    assert_eq!(c.0, 262_381, "ported check count must match the C++ test");
}
