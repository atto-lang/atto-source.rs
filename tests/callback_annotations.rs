use atto_compiler::compile;
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn run(src: &str, n: i32) {
    let wasm = compile(src).unwrap_or_else(|e| panic!("{e}\n{src}"));
    let mut p=Command::new("node").args(["-e","const i=new WebAssembly.Instance(new WebAssembly.Module(require('fs').readFileSync(0)),{});require('assert/strict').equal(i.exports.main(), BigInt(process.argv[1]));",&n.to_string()]).stdin(Stdio::piped()).spawn().unwrap();
    p.stdin.take().unwrap().write_all(&wasm).unwrap();
    assert!(p.wait().unwrap().success());
}
fn single(attr: &str, body: &str) -> String {
    format!("fnc apply({attr} Fnc<int,int> callback, int x): int {{\n{body}\n}}\nfnc twice(int n): int {{return n * 2;}}\npub fnc main(): int {{return apply(twice,21);}}")
}
fn reject(src: &str, code: &str) {
    let e = compile(src).expect_err("unexpected executable");
    assert_eq!(e.code, code, "{e}\n{src}");
}
#[test]
fn contextual_const() {
    for at in ["@once", "@ once", "@optional", "@ after", "@exactly_one_of"] {
        let name = at.trim_start_matches('@').trim();
        run(
            &format!("pub fnc main(): int {{ int {at} = 42; return {name}; }}"),
            42,
        );
    }
    run(
        &single("@once", "int @once = 1; return callback(x) + once;"),
        43,
    );
}
#[test]
fn scalar() {
    let src = single(
        "@once @serial @noescape @nonreentrant",
        "return callback(x);",
    );
    run(&src, 42);
    let twice = single("@exactly(2)", "return callback(x) + callback(x);");
    run(&twice, 84);
    for attr in [
        "@some",
        "@many",
        "@at_most(2)",
        "@at_least(1)",
        "@between(1,3)",
    ] {
        assert_eq!(
            compile(&single(attr, "return callback(x) + callback(x);")).unwrap(),
            compile(&twice).unwrap()
        );
    }
    run(&single("@never", "return x;"), 21);
    run(
        &single("@optional", "if false { return callback(x); } return x;"),
        21,
    );
    run(
        &single(
            "@once",
            "if true { return callback(x); } else { return callback(1); }",
        ),
        42,
    );
}
#[test]
fn violations() {
    let e = compile(&single(
        "@once",
        "val a = callback(x);\nreturn callback(a);",
    ))
    .unwrap_err();
    assert_eq!((e.code, e.pos.line), ("E_CALLBACK_MAX", 3));
    reject(
        &single("@once", "if true { return callback(x); } return x;"),
        "E_CALLBACK_MIN",
    );
    reject(&single("@never", "return callback(x);"), "E_CALLBACK_MAX");
    for a in [
        "@once @optional",
        "@once @once",
        "@at_most(-1)",
        "@between(3,2)",
        "@exactly(0)",
        "@once(1)",
        "@after(absent)",
        "@before(callback)",
        "@unknown",
        "@at_least(4294967296)",
    ] {
        reject(&single(a, "return callback(x);"), "E_CALLBACK_ANNOTATION");
    }
}
fn pair(header: &str, attrs: &str, body: &str) -> String {
    format!(
        "{header} fnc choose({attrs}, int x): int {{ {body} }}
fnc plus(int v): int {{return v + 1;}}
fnc twice(int v): int {{return v * 2;}}
pub fnc main(): int {{return choose(plus,twice,20);}}"
    )
}
#[test]
fn order() {
    let attrs = "@once @before(b) Fnc a, @once @after(a) Fnc b";
    run(&pair("", attrs, "return b(a(x));"), 42);
    reject(&pair("", attrs, "return a(b(x));"), "E_CALLBACK_ORDER");
    reject(
        &pair(
            "",
            "@optional Fnc a, @after(a) Fnc b",
            "if false {val ignored = a(x);} return b(x);",
        ),
        "E_CALLBACK_ORDER",
    );
}
#[test]
fn outcomes() {
    let attrs = "@optional Fnc a, @optional Fnc b";
    let group = "@exactly_one_of(a,b)";
    run(
        &pair(group, attrs, "if x < 10 {return a(x);} else {return b(x);}"),
        40,
    );
    reject(
        &pair(group, attrs, "return a(x) + b(x);"),
        "E_CALLBACK_GROUP",
    );
    reject(
        &pair(group, attrs, "if true {return a(x);} return 7;"),
        "E_CALLBACK_GROUP",
    );
}
#[test]
fn zero_arg() {
    run("fnc execute(@once Fnc callback): int {return callback!;} fnc answer(): int {return 42;} pub fnc main(): int {return execute(answer);}",42);
}

#[test]
fn identity_and_retention() {
    let s = single("@once", "return callback(x);");
    run(&s.replace("apply(twice,", "apply(twice::ref,"), 42);
    run(&format!("define {s}"), 42);
    reject(
        &s.replace("return apply", "val twice = 1; return apply"),
        "E_CALLBACK_PROFILE",
    );
    reject(
        &s.replace("return callback(x);", "val twice = 7; return callback(x);"),
        "E_CALLBACK_PROFILE",
    );
    reject(
        &s.replace(
            "return callback(x);",
            "val leak = callback; return callback(x);",
        ),
        "E_CALLBACK_PROFILE",
    );
    reject(
        &s.replace("return callback(x);", "while true { return callback(x); }"),
        "E_CALLBACK_PROFILE",
    );
    reject(
        &pair("", "@once Fnc a, @once Fnc b", "return b(a(x));")
            .replace("choose(plus,twice", "choose(plus,plus"),
        "E_CALLBACK_PROFILE",
    );
    reject(
        &pair(
            "",
            "@once @after(b) Fnc a, @once @after(a) Fnc b",
            "return a(b(x));",
        ),
        "E_CALLBACK_ORDER",
    );
}
#[test]
fn specialization_does_not_share_budgets_between_calls() {
    run(
        "fnc execute(@once Fnc callback): int { return callback!; }
    fnc first(): int { return 1; }
    fnc second(): int { return 40; }
    pub fnc main(): int {return execute(first) + execute(first) + execute(second);}",
        42,
    );
}
#[test]
fn zero_arg_statement() {
    run(
        "define fnc execute(@once Fnc callback): void { callback!; }
    fnc on_finish(): void { return; }
    pub fnc main(): int { execute(on_finish); return 42; }",
        42,
    );
}
#[test]
fn documentation_examples() {
    run(
        "fnc apply(@once @noescape Fnc<int,int> callback, int x): int {
        int @once = 1;
        return callback(x) + once;
    }
    fnc double_value(int n): int { return n * 2; }
    pub fnc main(): int { return apply(double_value, 21); }",
        43,
    );
    run(
        "fnc process(@once Fnc prepare, @once @after(prepare) Fnc execute): void {
        prepare!;
        execute!;
    }
    fnc first(): void { return; }
    fnc second(): void { return; }
    pub fnc main(): int {process(first,second);return 42;}",
        42,
    );
    run(
        "@exactly_one_of(success, failure)
    fnc choose(@optional Fnc success, @optional Fnc failure, int x): int {
        if x < 10 { return success(x); } else { return failure(x); }
    }
    fnc first(int v): int {return v + 1;}
    fnc second(int v): int {return v * 2;}
    pub fnc main(): int {return choose(first,second,21);}",
        42,
    );
}

fn local(capture: &str, body: &str, caller: &str) -> String {
    format!(
        "fnc apply(@once @noescape Fnc<int,int> callback, int x): int {{ {body} }}
    pub fnc main(): int {{ {capture} val adjust = |n| : int -> n + offset; {caller} }}"
    )
}

#[test]
fn immutable_local_callback_snapshot() {
    for binding in ["@offset = 1;", "@ offset = 1;"] {
        reject(
            &local(binding, "return callback(x);", "return apply(adjust,41);"),
            "E_CONST_SIGIL_TYPE",
        );
    }
    for binding in [
        "val offset = 1;",
        "const offset = 1;",
        "int @offset = 1;",
        "int @ offset = 1;",
    ] {
        run(
            &local(
                binding,
                "return callback(x);",
                "return apply(adjust::ref,41);",
            ),
            42,
        );
    }
    run(
        &local(
            "val offset = 1;",
            "return callback(x);",
            "return apply(adjust,19) + apply(adjust,21);",
        ),
        42,
    );
    run(
        "fnc invoke(@once Fnc action): int { return action!; }
        pub fnc main(): int { int @once = 42; val answer = || -> once; return invoke(answer); }",
        42,
    );
}

#[test]
fn local_outcome_and_order() {
    let src = "fnc process(@once Fnc a, @once @after(a) Fnc b, int x): int { return b(a(x)); }
        pub fnc main(): int { val offset = 1; val first = |n| -> n + offset;
        val second = |int v| -> v * 2; return process(first,second,20); }";
    run(src, 42);
    reject(&src.replace("b(a(x))", "a(b(x))"), "E_CALLBACK_ORDER");
    reject(
        &src.replace("first,second", "first,first"),
        "E_CALLBACK_PROFILE",
    );
    run(
        "@exactly_one_of(a,b) fnc choose(@optional Fnc a, @optional Fnc b, int x): int {
        if x < 1 {return a(x);} else {return b(x);} }
        pub fnc main(): int { val left_side = |v| -> v + 2; val right_side = |v| -> v * 2;
        return choose(left_side,right_side,21); }",
        42,
    );
}

#[test]
fn local_rejections() {
    let good = local(
        "val offset = 1;",
        "return callback(x);",
        "return apply(adjust,41);",
    );
    reject(
        &good.replace("return callback(x);", "return callback(x) + callback(x);"),
        "E_CALLBACK_MAX",
    );
    for s in [
        good.replace("val offset", "let offset"),
        good.replace("val offset = 1;", ""),
        good.replace("return apply", "val leak = adjust; return apply"),
        good.replace("return apply", "val adjust = 42; return apply"),
        good.replace("n + offset", "n + apply(adjust,1)"),
        good.replace("|n| : int -> n + offset", "|| -> 1"),
        good.replace("return apply", "val other = adjust(1); return apply"),
    ] {
        assert!(compile(&s).is_err(), "{s}");
    }
}

#[test]
fn ordinary_local_lambdas_remain_independent() {
    let s = single("@once", "return callback(x);").replace(
        "return apply(twice,21);",
        "val extra = |n| -> n + 1; return apply(twice,20) + extra(1);",
    );
    run(&s, 42);
}

#[test]
fn immutable_sigil_requires_type_but_keyword_infers() {
    for binding in [
        "@offset = 1;",
        "@ offset = 1;",
        "@once = 1;",
        "@ offset = 1 as int;",
    ] {
        reject(
            &format!("pub fnc main(): int {{ {binding} return 1; }}"),
            "E_CONST_SIGIL_TYPE",
        );
    }
    for binding in [
        "int @offset = 1;",
        "int @ offset = 1;",
        "const offset = 1;",
        "@offset: int = 1;",
    ] {
        run(
            &format!("pub fnc main(): int {{ {binding} return offset; }}"),
            1,
        );
    }
}
#[test]
fn local_callback_scope_and_neighbor() {
    run("fnc unrelated(int adjust): int {return adjust;}
    fnc apply(@once Fnc<int,int> callback, int x): int {return callback(x);}
    pub fnc main(): int { val extra = |x| -> x+1; val adjust = |x| -> x+2; return apply(adjust,39)+extra(0); }",42);
}
