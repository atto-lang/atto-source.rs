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
fn narrow_aliases_are_checked_and_keep_their_identity() {
    for (alias, name, low, high) in [
        ("int8", "i8", -128i64, 127i64), ("uint8", "u8", 0, 255),
        ("int16", "i16", -32768, 32767), ("uint16", "u16", 0, 65535),
        ("int32", "i32", -2147483648, 2147483647), ("uint32", "u32", 0, 4294967295),
    ] {
        let program = format!("fnc step({name} n): {alias} {{ return n + 1; }}
            pub fnc main(): int {{
                val {name} lo = {low}; val {alias} hi = {high};
                let {alias} x = 39; set x <- x + 2; set x <- step(x);
                if x == 42 && lo < hi {{ return 42; }} return 1;
            }}");
        compile(&program).unwrap_or_else(|diag| panic!("{alias}: {diag:?}"));
        for bad in [low - 1, high + 1] {
            for spelling in [alias, name] {
                let source = format!("pub fnc main(): int {{ val {spelling} n = {bad}; return 42; }}");
                assert_eq!(compile(&source).unwrap_err().code, "E_INTEGER_RANGE");
            }
        }
    }
    for expr in ["a + b", "a == b", "b * a", "a + true"] {
        let source = format!("pub fnc main(): int {{ val i32 a = 1; val u32 b = 2; val c = {expr}; return 42; }}");
        assert!(compile(&source).is_err());
    }
}

#[test]
fn unsigned_64_requires_the_full_range() {
    for (alias, name) in [("uint64", "u64"), ("uint", "u64")] {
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

#[test]
fn double_names_binary64_without_reserving_value_names() {
    let guest = "fnc convert(@ n): f64 { return n + 0.5; } pub fnc main(): int { val @ x = 41.5; if convert(x) == 42.0 { return 42; } return 0; }";
    let canonical = compile(&guest.replace('@', "f64")).unwrap();
    assert!(compile(&guest.replace('@', "double")).unwrap() == canonical);
    compile("fnc double(int x): int { return x+x; } pub fnc main(): int { return double(21); }").unwrap();
}
