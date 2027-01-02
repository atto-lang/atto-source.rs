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

#[test]
fn fixed_aliases_share_start_success_and_order() {
    let source = |a: &str, b: &str| {
        single(
            a,
            &format!("val forward = callback::ref; val again = forward::ref; {b}"),
        )
    };
    let direct = compile(&single("@once", "return callback(x);")).unwrap();
    let via = source("@once @noescape", "return again(x);");
    assert_eq!(compile(&via).unwrap(), direct);
    run(&via, 42);
    for attr in ["@once", "@optional"] {
        reject(
            &source(attr, "return forward(callback(x));"),
            "E_CALLBACK_MAX",
        );
        reject(
            &source(attr, "if x < 10 { val y = again(x); } return forward(x);"),
            "E_CALLBACK_MAX",
        );
    }
    reject(&source("@never", "return again(x);"), "E_CALLBACK_MAX");
    reject(
        &source("@once", "if x < 10 { return x; } return forward(x);"),
        "E_CALLBACK_MIN",
    );
    run(
        &source(
            "@once",
            "if x < 10 { return callback(x); } return again(x);",
        ),
        42,
    );
    let attrs = "@once @before(b) Fnc a, @once @after(a) Fnc b";
    let chain = |body: &str| {
        pair(
            "",
            attrs,
            &format!("val first = a::ref; val second = b::ref; {body}"),
        )
    };
    run(&chain("return second(first(x));"), 42);
    reject(&chain("return first(second(x));"), "E_CALLBACK_ORDER");
    let alt = |body: &str| {
        pair(
            "@exactly_one_of(a,b)",
            "@optional Fnc a, @optional Fnc b",
            &format!("val yes = a::ref; val no = b::ref; {body}"),
        )
    };
    run(&alt("if x < 10 { return yes(x); } return no(x);"), 40);
    reject(&alt("return no(yes(x));"), "E_CALLBACK_GROUP");
    run(
        "fnc invoke(@once Fnc callback): int { val forward = callback::ref; return forward!; }
        fnc answer(): int {return 42;} pub fnc main(): int {return invoke(answer);}",
        42,
    );
}

#[test]
fn fixed_aliases_reject_shadowing_escape_and_rebinding() {
    for body in [
        "val x = callback::ref; return x(1);",
        "val callback = callback::ref; return callback(x);",
        "val forward = future::ref; val future = callback::ref; return forward(x);",
        "val forward = callback::ref; val forward = callback::ref; return forward(x);",
        "val forward = callback::ref; val leaked = forward; return callback(x);",
        "val forward = callback::ref; return forward;",
        "val forward = callback::ref; let forward = 1; return callback(x);",
        "val forward = callback::ref; if x < 2 {val forward = 2;} return forward(x);",
        "let forward = callback::ref; return forward(x);",
    ] {
        assert!(compile(&single("@once", body)).is_err(), "{body}");
    }
}

// Compare the compiler against concrete traces, independently of interval joins.
// Each arm can fall through to a common call or return before it.
#[test]
fn concrete_paths_match_alias_budget() {
    let arm = |count: usize, early: bool| {
        let mut body = String::new();
        if count > 0 {
            body.push_str("val y = forward(x); ");
        }
        if count > 1 {
            body.push_str("val z = callback(y); ");
        }
        if early {
            body.push_str("return x; ");
        }
        body
    };
    for (attr, min, max) in [
        ("@once", 1, 1),
        ("@never", 0, 0),
        ("@optional", 0, 1),
        ("@between(1,2)", 1, 2),
    ] {
        for a in 0..=2 {
            for b in 0..=2 {
                for early in [false, true] {
                    for tail in [false, true] {
                        let end = if tail {
                            "return forward(x);"
                        } else {
                            "return x;"
                        };
                        let body = format!(
                            "val forward = callback::ref; if x < 10 {{ {} }} else {{ {} }} {end}",
                            arm(a, early),
                            arm(b, false)
                        );
                        let paths = [a + usize::from(tail && !early), b + usize::from(tail)];
                        let expected = paths.iter().all(|n| (min..=max).contains(n));
                        let result = compile(&single(attr, &body));
                        assert_eq!(
                            result.is_ok(),
                            expected,
                            "{attr} {body} {paths:?} {:?}",
                            result.as_ref().err()
                        );
                        if let Err(e) = result {
                            assert!(
                                matches!(e.code, "E_CALLBACK_MIN" | "E_CALLBACK_MAX"),
                                "{e} {body}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn counted_loop_budget_matrix() {
    for n in [0, 1, 2, 3, 64] {
        let body = format!("val forward = callback::ref; for (let i = 2; i < {}; i++) {{ val y = forward(i); }} return x;", n+2);
        for (annotation, min, max) in [
            ("@never", 0, 0),
            ("@once", 1, 1),
            ("@optional", 0, 1),
            ("@exactly(2)", 2, 2),
            ("@between(1,3)", 1, 3),
            ("@some", 1, 64),
            ("@many", 0, 64),
        ] {
            let src = single(annotation, &body);
            if n < min {
                reject(&src, "E_CALLBACK_MIN");
            } else if n > max {
                reject(&src, "E_CALLBACK_MAX");
            } else {
                compile(&src).unwrap_or_else(|e| panic!("{e} {src}"));
            }
        }
    }
    run(
        &single(
            "@exactly(3)",
            "for (let i = 0; i < 3; i++) { val y = callback(i); } return x;",
        ),
        21,
    );
    run(
        &single(
            "@once",
            "for (let i = 0; i < 3; i++) { if i < 1 { return callback(x); } } return callback(x);",
        ),
        42,
    );
    reject(
        &single(
            "@once",
            "for (let i = 0; i < 2; i++) { if i < 1 {return x;} } return callback(x);",
        ),
        "E_CALLBACK_MIN",
    );
}

#[test]
fn counted_loop_order_and_outcomes() {
    let attrs = "@once Fnc a, @once @after(a) Fnc b";
    let body = |n| format!("for (let i = 0; i < {n}; i++) {{ val y = a(i); }} return b(x);");
    run(&pair("", attrs, &body(1)), 40);
    reject(&pair("", attrs, &body(0)), "E_CALLBACK_ORDER");
    reject(&pair("", attrs, &body(2)), "E_CALLBACK_MAX");
    reject(
        &pair(
            "@exactly_one_of(a,b)",
            "@optional Fnc a, @optional Fnc b",
            &body(1),
        ),
        "E_CALLBACK_GROUP",
    );
    reject(
        &pair(
            "",
            "@many Fnc a, @after(a) Fnc b",
            "for (let i = 0; i < 2; i++) { if x < 10 {val y = a(i);} } return b(x);",
        ),
        "E_CALLBACK_ORDER",
    );
}

#[test]
fn unsupported_loop_paths_and_recursion_fail_closed() {
    for control in [
        "let i = 0; i < x+1; i++",
        "let i = 0; i < 65; i++",
        "let i = 0; i < 3; i--",
        "let i = 0; i < 3; set i <- i + 2",
        "let i = 0; x < 2; i++",
        "let i = 0; i < 3; x++",
    ] {
        reject(
            &single(
                "@many",
                &format!("for ({control}) {{ val y = callback(x); }} return x;"),
            ),
            "E_CALLBACK_PROFILE",
        );
    }
    for stmt in [
        "set i <- 0;",
        "break;",
        "continue;",
        "for (let j = 0; j < 2; j++) {continue;}",
        "val y = apply(callback,x);",
    ] {
        for end in [0, 2] {
            assert!(
                compile(&single(
                    "@many",
                    &format!("for (let i = 0; i < {end}; i++) {{ {stmt} }} return x;")
                ))
                .is_err(),
                "{stmt}"
            );
        }
    }
    reject(
        &single("@once", "return callback(x);").replace("n * 2", "twice(n)"),
        "E_CALLBACK_PROFILE",
    );
}

#[test]
fn callback_call_preserves_caller_loan_checks() {
    let program = |body: &str| {
        format!(
            "fnc apply(@once @noescape Fnc<int,int> callback, int x): int {{return callback(x);}}
        fnc twice(int n): int {{return n * 2;}}
        define class Cell as pub let int value = 21; end
        pub fnc main(): int {{ let c = new Cell(); val loan = borrow! c; {body} }}"
        )
    };
    run(&program("return apply(twice,loan.value);"), 42);
    reject(
        &program("c.value = 1; return apply(twice,loan.value);"),
        "E_BORROW",
    );
    reject(
        &program("val capture = |n| -> n + loan.value; return apply(capture,21);"),
        "E_BORROW",
    );
    run(
        &program("val double = |n| -> n*2; return apply(double::ref,loan.value);"),
        42,
    );
    reject(
        &program("val double = |n| -> n*2; c.value = 1; return apply(double,loan.value);"),
        "E_BORROW",
    );
    run(
        &program("val double = |loan| -> loan*2; return apply(double,loan.value);"),
        42,
    );
}

// If code generation drops the last invocation or executes an extra one,
// the checked integer overflow occurs on the wrong side of this boundary.
#[test]
fn counted_loop_preserves_trapping_callback_execution() {
    let guest = |n| {
        single(
            &format!("@exactly({n})"),
            &format!("for (let i = 0; i < {n}; i++) {{ val y = callback(i); }} return x;"),
        )
        .replace("n * 2", "n + 9223372036854775806")
    };
    run(&guest(2), 21);
    let bytes = compile(&guest(3)).unwrap();
    let script = r#"
        const assert = require('node:assert/strict');
        const bytes = require('node:fs').readFileSync(0);
        const guest = new WebAssembly.Instance(new WebAssembly.Module(bytes), {}).exports;
        assert.throws(() => guest.main(), WebAssembly.RuntimeError);
        assert.equal(guest.panic_code.value, 1);
    "#;
    let mut child = Command::new("node")
        .args(["-e", script])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn dynamic_loop_separates_repeatable_and_returning_paths() {
    let repeat =
        "val forward = callback::ref; for (let i = 0; i < x; i++) {val y = forward(i);} return x;";
    for tag in [
        "@once",
        "@optional",
        "@exactly(3)",
        "@at_most(4294967295)",
        "@never",
    ] {
        reject(&single(tag, repeat), "E_CALLBACK_MAX");
    }
    reject(&single("@some", repeat), "E_CALLBACK_MIN");
    run(&single("@many", repeat), 21);
    run(
        &single("@some", &repeat.replace("return x;", "return callback(x);")),
        42,
    );
    let early = single("@once","val forward = callback::ref; for (let i = 0; i < x; i++) {if i < 1 {return forward(x);}} return callback(1);");
    for (x, want) in [(-1, 2), (0, 2), (21, 42)] {
        run(&early.replace("twice,21", &format!("twice,{x}")), want);
    }
    reject(
        &single(
            "@once",
            "for (let i = 0; i < x; i++) {return callback(i);} return x;",
        ),
        "E_CALLBACK_MIN",
    );
}

#[test]
fn dynamic_order_and_joint_outcomes_use_all_entries() {
    let ordered = "@many @before(b) Fnc a, @once Fnc b";
    let body = "for (let i = 0; i < x; i++) {val t = a(i);} return b(x);";
    reject(&pair("", ordered, body), "E_CALLBACK_ORDER");
    run(
        &pair("", ordered, &format!("val done_first = a(x); {body}")),
        40,
    );
    let role = "@many Fnc a, @many Fnc b";
    let group = "@exactly_one_of(a,b)";
    reject(&pair(group, role, body), "E_CALLBACK_GROUP");
    run(
        &pair(
            group,
            role,
            "for (let i = 0; i < x; i++) {if i < 1 {return a(x);}} return b(x);",
        ),
        21,
    );
    reject(&pair("","@many Fnc a, @optional Fnc b",
        "for (let i = 0; i < x; i++) {if i < 2 {val y = b(i);} else {return b(i);} } return a(x);"),"E_CALLBACK_MAX");
}

#[test]
fn nested_iterations_multiply_counts_without_resetting_aliases() {
    for outer in [0, 1, 2, 4] {
        for inner in [0, 1, 3] {
            let n = outer * inner;
            let body = format!("val f = callback::ref; for (let i = 0; i < {outer}; i++) {{for (let j = 0; j < {inner}; j++) {{val y = f(j);}}}} return x;");
            let tag = if n == 0 {
                "@never".to_string()
            } else {
                format!("@exactly({n})")
            };
            let src = single(&tag, &body);
            compile(&src).unwrap_or_else(|e| panic!("{e} {src}"));
            reject(
                &single(&format!("@exactly({})", n + 1), &body),
                "E_CALLBACK_MIN",
            );
            if n > 0 {
                reject(
                    &single(&format!("@at_most({})", n - 1), &body),
                    "E_CALLBACK_MAX",
                );
            }
        }
    }
    let dynamic = "for (let i = 0; i < x; i++) { for (let j = 0; j < i; j++) {val y = callback(j);} } return x;";
    reject(&single("@optional", dynamic), "E_CALLBACK_MAX");
    run(&single("@many", dynamic), 21);
    let huge = single("@many", "for (let i = 0; i < 64; i++) {for (let j = 0; j < 64; j++) {for (let k = 0; k < 64; k++) {val y = callback(k);}}} return x;");
    let e = compile(&huge).unwrap_err();
    assert_eq!(e.code, "E_CALLBACK_PROFILE");
    assert!(e.to_string().contains("work limit"), "{e}");
}

#[test]
fn transitive_order_requires_completed_predecessors() {
    let src = |body: &str| {
        format!("fnc chain(@once Fnc start, @many @after(start) Fnc middle, @once @after(middle) Fnc finish, int x): int {{
        val step = middle::ref; {body}
    }}
    fnc begin_value(int n): int {{return n+1;}}
    fnc double_value(int n): int {{return n*2;}}
    fnc end_value(int n): int {{return n;}}
    pub fnc main(): int {{return chain(begin_value::ref,double_value,end_value::ref,20);}}")
    };
    run(&src("return finish(step(start(x)));"), 42);
    reject(&src("return start(finish(step(x)));"), "E_CALLBACK_ORDER");
    reject(
        &src("val y = start(x); for (let i = 0; i < x; i++) {val z = step(i);} return finish(y);"),
        "E_CALLBACK_ORDER",
    );
    run(&src("val y = step(start(x)); for (let i = 0; i < x; i++) {val z = step(i);} return finish(y);"),42);
}

#[test]
fn indirect_recursion_and_alias_escape_in_dynamic_body_are_rejected() {
    let src = single("@once", "return callback(x);").replace("n * 2", "other(n)");
    reject(
        &format!("{} fnc other(int n): int {{return twice(n);}}", src),
        "E_CALLBACK_PROFILE",
    );
    let src = single(
        "@many",
        "val f = callback::ref; for (let i = 0; i < x; i++) {val escaped = f;} return x;",
    );
    reject(&src, "E_CALLBACK_PROFILE");
}

fn relay(outer: &str, inner: &str, body: &str) -> String {
    format!("fnc relay({outer} Fnc<int,int> action, int value): int {{return apply(action::ref,value);}}
    fnc apply({inner} Fnc<int,int> callback, int x): int {{ {body} }}
    fnc twice(int n): int {{return n * 2;}}
    pub fnc main(): int {{return relay(twice,21);}}")
}

#[test]
fn forwarding_preserves_guest_and_invocation_identity() {
    let s = relay("@once @noescape", "@once", "return callback(x);");
    assert_eq!(
        compile(&s).unwrap(),
        compile(&single("@once", "return callback(x);")).unwrap()
    );
    run(&s, 42);
    let chain = format!(
        "fnc route(@optional Fnc<int,int> handle, int arg): int {{return relay(handle,arg);}} {}",
        s.replace(
            "return relay(twice,21);",
            "val offset = 1; val adjust = |n| -> n + offset; return route(adjust::ref,41);"
        )
    );
    run(&chain, 42);
    reject(
        &chain.replace("@once @noescape", "@many"),
        "E_CALLBACK_ANNOTATION",
    );
    reject(
        &s.replace("return callback(x);", "return callback(callback(x));"),
        "E_CALLBACK_MAX",
    );
    reject(
        &s.replace("return callback(x);", "return x;"),
        "E_CALLBACK_MIN",
    );
}

#[test]
fn forwarding_checks_declared_intervals_in_the_correct_direction() {
    let cases = [
        ("@never", 0, 0),
        ("@optional", 0, 1),
        ("@once", 1, 1),
        ("@many", 0, 99),
        ("@some", 1, 99),
        ("@exactly(2)", 2, 2),
        ("@between(1,2)", 1, 2),
    ];
    for (outer, l, h) in cases {
        for (inner, a, b) in cases {
            let body = match a {
                0 => "return x;",
                1 => "return callback(x);",
                _ => "return callback(callback(x));",
            };
            let src = relay(outer, inner, body);
            if l <= a && b <= h {
                compile(&src).unwrap_or_else(|e| panic!("{src} {e}"));
            } else {
                reject(&src, "E_CALLBACK_ANNOTATION");
            }
        }
    }
}

#[test]
fn forwarding_rejects_cycles_substitution_and_escape() {
    let src = relay("@once", "@once", "return callback(x);");
    for bad in [
        src.replace("return callback(x);", "return relay(callback,x);"),
        src.replace("apply(action::ref,value)", "relay(action,value)"),
        src.replace("apply(action::ref,value)", "apply(twice,value)"),
        src.replace("apply(action::ref,value)", "apply(action,value+1)"),
        src.replace("return apply", "val seen = action(value); return apply"),
        src.replace(
            "return relay(twice,21);",
            "val escaped = relay::ref; return relay(twice,21);",
        ),
        src.replace("int value", "int action"),
        src.replace("fnc relay", "pub fnc relay"),
        src.replace(
            "return relay(twice,21);",
            "val relay = 1; return relay(twice,21);",
        ),
        src.replace("action::ref", "action::arity"),
    ] {
        assert!(compile(&bad).is_err(), "{bad}");
    }
}

#[test]
fn forwarding_preserves_order_and_joint_outcomes_by_slot() {
    let order="fnc relay(@once Fnc<int,int> first, @once @after(first) Fnc<int,int> second, int value): int {return pipeline(first,second::ref,value);}
    fnc pipeline(@once @before(b) Fnc<int,int> a, @once Fnc<int,int> b, int x): int {return b(a(x));}
    fnc plus(int n): int {return n+1;}
    fnc twice(int n): int {return n*2;}
    pub fnc main(): int {return relay(plus,twice,20);}";
    run(order, 42);
    reject(&order.replace("@before(b)", ""), "E_CALLBACK_ORDER");
    reject(&order.replace("b(a(x))", "a(b(x))"), "E_CALLBACK_ORDER");
    assert!(
        compile(&order.replace("pipeline(first,second::ref", "pipeline(first,first::ref")).is_err()
    );
    reject(
        &order.replace("plus,twice,20", "plus,plus::ref,20"),
        "E_CALLBACK_PROFILE",
    );
    let group = order
        .replace("@once @after(first)", "@optional")
        .replace("@once @before(b)", "@optional")
        .replace("@once", "@optional")
        .replace("fnc relay", "@exactly_one_of(first,second) fnc relay")
        .replace("fnc pipeline", "@exactly_one_of(b,a) fnc pipeline")
        .replace("return b(a(x));", "if x < 1 {return a(x);} return b(x);");
    run(&group, 40);
    reject(
        &group.replace("@exactly_one_of(b,a)", ""),
        "E_CALLBACK_PROFILE",
    );
    reject(
        &group.replace("return b(x);", "return b(a(x));"),
        "E_CALLBACK_GROUP",
    );
}

#[test]
fn forwarded_loop_uses_original_bound_and_return_paths() {
    let s=relay("@once","@once","val f = callback::ref; for (let i = 0; i < x; i++) { if i < 1 {return f(i);} } return callback(1);");
    run(&s, 0);
    run(&s.replace("twice,21", "twice,0"), 2);
    reject(
        &s.replace("return f(i);", "val y = f(i);"),
        "E_CALLBACK_MAX",
    );
    reject(
        &s.replace("return callback(1);", "return 1;"),
        "E_CALLBACK_MIN",
    );
}

#[test]
fn forwarding_depth_and_disconnected_implementations_fail_closed() {
    let mut src = relay("@once", "@once", "return callback(x);");
    let mut previous = "relay".to_owned();
    for n in 3..=9 {
        let name = format!("wrapper_{n}");
        src = src.replace(
            &format!("return {previous}(twice,21);"),
            &format!("return {name}(twice,21);"),
        );
        src=format!("fnc {name}(@once Fnc<int,int> action, int value): int {{return {previous}(action,value);}} {src}");
        previous = name;
        if n == 8 {
            run(&src, 42);
        }
    }
    reject(&src, "E_CALLBACK_PROFILE");
    let disconnected = relay("@once", "@once", "return callback(x);")
        .replace("apply(action::ref,value)", "action(value)");
    reject(&disconnected, "E_CALLBACK_PROFILE");
}

fn staged_relay() -> String {
    relay("@once", "@once", "return callback(x);").replace(
        "return apply(action::ref,value);",
        "val prepared = value + 1; return apply(action::ref,prepared) - 2;",
    )
}

#[test]
fn scalar_work_is_evaluated_in_chain_order() {
    let s = staged_relay().replace("n * 2", "n * 3");
    run(&s, 64);
    run(
        &s.replace(
            "return relay(twice,21);",
            "return relay(twice,2) * 3 + apply(twice,7);",
        ),
        42,
    );
    run(
        &s.replace(
            "return relay(twice,21);",
            "val add = |v| -> v+1; return relay(add::ref,42);",
        ),
        42,
    );
    let chain=format!("fnc outer(@optional Fnc<int,int> op, int arg): int {{ val scaled = arg * 2; return relay(op,scaled) * 3; }} {}",
        s.replace("relay(twice,21)", "outer(twice,2)"));
    run(&chain, 39);
    run(
        &s.replace("relay(twice,21)", "relay(twice,relay(twice,1))"),
        13,
    );
}

#[test]
fn each_callback_target_retains_its_own_adapter() {
    let s = staged_relay()
        .replace(
            "pub fnc main",
            "fnc triple(int n): int {return n * 3;} pub fnc main",
        )
        .replace(
            "relay(twice,21)",
            "relay(twice,4) + relay(triple,5) + relay(twice,9)",
        );
    run(&s, 42);
    run(
        &staged_relay()
            .replace(" - 2;", ";")
            .replace("twice,21", "twice,20"),
        42,
    );
    run(
        &relay("@once", "@once", "return callback(x);")
            .replace("::ref,value);", "::ref,value) + 2;")
            .replace("twice,21", "twice,20"),
        42,
    );
}

#[test]
fn scalar_work_cannot_widen_or_redirect_a_contract() {
    let src = staged_relay();
    reject(
        &src.replace("apply(@once", "apply(@optional"),
        "E_CALLBACK_ANNOTATION",
    );
    reject(
        &src.replace("return callback(x);", "return callback(callback(x));"),
        "E_CALLBACK_MAX",
    );
    for bad in [
        src.replace("value + 1", "action(value)"),
        src.replace("value + 1", "value + action(value)"),
        src.replace(" - 2;", " + action(value);"),
        src.replace("::ref,prepared", "::ref,value"),
        src.replace("prepared", "action"),
        src.replace("prepared", "value"),
        src.replace("prepared", "twice"),
        src.replace("val prepared", "let prepared"),
        src.replace(" - 2;", "; return 0;"),
    ] {
        assert!(compile(&bad).is_err(), "{bad}");
    }
}

#[test]
fn scalar_work_traps_are_observable_even_with_unused_values() {
    let s = staged_relay().replace("n * 2", "42");
    for src in [
        s.replace("value + 1", "value + 9223372036854775807"),
        s.replace(" - 2;", " + 9223372036854775807;"),
        staged_relay()
            .replace("n * 2", "n + 9223372036854775786")
            .replace(" - 2;", " * 0;"),
    ] {
        let bytes = compile(&src).unwrap_or_else(|e| panic!("{e} {src}"));
        let mut child = Command::new("node")
            .args([
                "-e",
                r#"
            const assert=require('node:assert/strict');
            const m=new WebAssembly.Module(require('node:fs').readFileSync(0));
            const g=new WebAssembly.Instance(m,{}).exports;
            assert.throws(()=>g.main(), WebAssembly.RuntimeError);
            assert.equal(g.panic_code.value,1);
        "#,
            ])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        assert!(child.wait().unwrap().success(), "{src}");
    }
}

fn milestone_run(src: &str, expected: i32) {
    run(src, expected);
    let js = atto_compiler::compile_js(src).unwrap();
    let mut child = Command::new("node")
        .args(["--input-type=module", "-"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(),"{js}\nimport assert from 'node:assert/strict'; assert.equal(instantiate().exports.main(),{expected}n);").unwrap();
    assert!(child.wait().unwrap().success(), "{src}");
}
fn milestone_reject(src: &str, code: &str) {
    reject(src, code);
    assert_eq!(
        atto_compiler::compile_js(src).unwrap_err().code,
        code,
        "{src}"
    );
}

#[test]
fn milestone_requires_completed_outer_val() {
    let program = |body| single("@once @after_init(prepared)", body);
    milestone_run(
        &program("val prepared = x - 1; return callback(prepared) + 2;"),
        42,
    );
    for body in [
        "val prepared = callback(x); return prepared;",
        "val f = callback::ref; val prepared = f(x); return prepared;",
        "if x < 2 { return callback(x); } val prepared = x; return callback(prepared);",
    ] {
        milestone_reject(&program(body), "E_CALLBACK_ORDER");
    }
    for body in [
        "return callback(x);",
        "let prepared = x; return callback(prepared);",
        "if x < 2 { val prepared = x; } return callback(x);",
        "val prepared = x; val prepared = x; return callback(prepared);",
    ] {
        milestone_reject(&program(body), "E_CALLBACK_ANNOTATION");
    }
    milestone_reject(
        &single("@never @after_init(absent)", "return x;"),
        "E_CALLBACK_ANNOTATION",
    );
}

#[test]
fn milestone_composes_with_other_edges_and_forwarding() {
    let attrs = "@once Fnc a, @once @after(a) @after_init(prepared) Fnc b";
    milestone_run(
        &pair("", attrs, "val prepared = a(x); return b(prepared);"),
        42,
    );
    milestone_reject(
        &pair("", attrs, "val prepared = b(a(x)); return prepared;"),
        "E_CALLBACK_ORDER",
    );
    milestone_reject(
        &pair("", attrs, "val prepared = x; return a(b(prepared));"),
        "E_CALLBACK_ORDER",
    );
    let chain = staged_relay()
        .replace("relay(@once", "relay(@once @after_init(prepared)")
        .replace("apply(@once", "apply(@once @after_init(inner_value)")
        .replace(
            "return callback(x);",
            "val inner_value = x; return callback(inner_value);",
        );
    milestone_run(&chain, 42);
    milestone_reject(
        &chain.replace("after_init(prepared)", "after_init(inner_value)"),
        "E_CALLBACK_ANNOTATION",
    );
    milestone_reject(
        &chain.replace(
            "val inner_value = x; return callback(inner_value);",
            "val inner_value = callback(x); return inner_value;",
        ),
        "E_CALLBACK_ORDER",
    );
}

#[test]
fn milestone_gates_conditional_and_repeated_calls() {
    let src = single(
        "@optional @after_init(prepared)",
        "if x < 1 { return 0; } val prepared = x; return callback(prepared);",
    );
    milestone_run(&src, 42);
    milestone_run(&src.replace("twice,21", "twice,0"), 0);
    let looped = single(
        "@exactly(2) @after_init(prepared)",
        "val prepared = x; for (let i = 0; i < 2; i++) { val y = callback(prepared); } return x;",
    );
    milestone_run(&looped, 21);
    milestone_reject(
        &looped
            .replace("val prepared = x; ", "")
            .replace("callback(prepared); }", "callback(x); } val prepared = x;"),
        "E_CALLBACK_ORDER",
    );
}
