//! Import-free primitive names: every spelling of a width is one type
//! (atto-spec automatic-prelude-v1).
use atto_compiler::compile;

const PROGRAMS: &[&str] = &[
    "fnc add(@ a, b: @): @ { return a + b; } pub fnc main(): @ { val @ x = 40; return add(x, 2); }",
    "fnc f(Option<@> x): int { do match x over on Some(v) -> { return v; } on None -> { return 1; } end return 2; } \
     pub fnc main(): int { return f(Some(42)); }",
    "define class Box1 as pub val @ v; constructor(@ v) { self.v = v; } end \
     pub fnc main(): int { val b = new Box1(42); return b.v; }",
    "type Count = @; fnc f(Count x): @ { return x; } pub fnc main(): int { return f(42); }",
];

#[test]
fn int_i64_and_int64_are_one_type() {
    let mut accepted = 0;
    for program in PROGRAMS {
        let want = compile(&program.replace('@', "int"));
        accepted += usize::from(want.is_ok());
        for name in ["i64", "int64"] {
            let got = compile(&program.replace('@', name));
            match (&want, &got) {
                (Ok(want), Ok(got)) => assert!(want == got, "{name}: {program}"),
                (Err(want), Err(got)) => assert_eq!(want.code, got.code, "{name}: {program}"),
                _ => panic!("{name}: {program}: {:?} {:?}", want.err(), got.err()),
            }
        }
    }
    assert!(accepted >= 2, "only {accepted} programs compile with int");
}

#[test]
fn spellings_mix() {
    let same = |a: &str, b: &str| {
        assert!(compile(a).unwrap() == compile(b).unwrap(), "{b}");
    };
    same(
        "fnc f(int a, int b): int { return a + b; } pub fnc main(): int { val int x = f(40, 2); return x; }",
        "fnc f(i64 a, int64 b): int { return a + b; } pub fnc main(): int64 { val i64 x = f(40, 2); return x; }",
    );
    same(
        "fnc f(bool a): int { if a then return 42; fi return 1; } pub fnc main(): int { return f(true); }",
        "fnc f(boolean a): int { if a then return 42; fi return 1; } pub fnc main(): int { return f(true); }",
    );
}

#[test]
fn other_widths_are_refused_alike() {
    for (alias, name) in [
        ("int8", "i8"), ("int16", "i16"), ("int32", "i32"), ("uint8", "u8"),
        ("uint16", "u16"), ("uint32", "u32"), ("uint64", "u64"), ("uint", "u64"),
    ] {
        for program in ["fnc f(@ x): int { return 1; } pub fnc main(): int { return 42; }",
            "pub fnc main(): int { val @ x = 1; return 42; }"] {
            let want = compile(&program.replace('@', name)).expect_err(name);
            let got = compile(&program.replace('@', alias)).expect_err(alias);
            assert_eq!((want.code, want.message), (got.code, got.message), "{alias}: {program}");
        }
    }
    // Case matters, and a primitive takes no type argument.
    for name in ["Int64", "int64<int>"] {
        assert!(compile(&format!("pub fnc main(): int {{ val {name} x = 1; return 42; }}")).is_err(), "{name}");
    }
}

#[test]
fn members_and_text_keep_their_spelling() {
    use atto_compiler::lexer::{lex, Tok};
    let word = |t: &Tok| match t { Tok::Ident(s) | Tok::Str(s) => Some(s.clone()), _ => None };
    let words: Vec<_> = lex("x.int64 int64 \"int64\" boolean").unwrap().iter().filter_map(|t| word(&t.tok)).collect();
    assert_eq!(words, ["x", "int64", "int", "int64", "bool"]);
    // The dot of `end.` does not make the next word a member.
    let words: Vec<_> = lex("end. int64").unwrap().iter().filter_map(|t| word(&t.tok)).collect();
    assert_eq!(words, ["end", "int"]);
}
