//! Function values (atto-spec decision 2026-12-31-function-types-and-async): a
//! named function or a lambda as a local, a parameter or a result.
use atto_compiler::{compile, compile_js, compile_with_imports, Diagnostic};
use std::io::Write;
use std::process::{Command, Stdio};

const RUN: &str = "let out='';const h=new Proxy({},{get:(_,n)=>()=>{out+=String(n)==='print_newline'?'.':''}});
const b=require('fs').readFileSync(0);
const r=new WebAssembly.Instance(new WebAssembly.Module(b),{atto:h}).exports.main();
process.stdout.write(out+String(r))";

/// What the program prints (one dot for each line) and then `main`'s value.
fn run(source: &str) -> String {
    execute(source, compile(source))
}

fn execute(source: &str, compiled: Result<Vec<u8>, Diagnostic>) -> String {
    let wasm = compiled.unwrap_or_else(|e| panic!("{source}\n{e}"));
    let mut child = Command::new("node").args(["-e", RUN])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("Node required");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{source}");
    String::from_utf8(out.stdout).unwrap()
}

fn refusal(source: &str) -> (&'static str, String) {
    let d = compile(source).expect_err(source);
    (d.code, d.message)
}

const BASE: &str = "fnc inc(int x): int { return x + 1; } fnc dec(int x): int { return x - 1; }
    fnc add(int a, int b): int { return a + b; }
    fnc on_41((int) => int f): int { return f(41); } ";

fn main_gives(body: &str, expected: &str) {
    assert_eq!(run(&format!("{BASE} pub fnc main(): int {{ {body} }}")), expected, "{body}");
}

#[test]
fn every_spelling_is_the_same_type() {
    for ty in [
        "fnc(int, int) => int", "fnc(int, int) -> int", "(int, int) => int", "(int, int) -> int", "(int, int). => int",
        "(int, int). -> int", "|int, int|. => int", "|int, int|. -> int", "Fnc<int, (int, int)>", "Fnc<int, .(int, int)>",
        "Fnc<int, (|int, int|)>",
    ] {
        let source = format!(
            "type Named = {ty};
             fnc add(int a, int b): int {{ return a + b; }}
             fnc keep({ty} f): {ty} {{ return f; }}
             fnc named(Named f): int {{ return f(20, 1); }}
             pub fnc main(): int {{ val {ty} f = keep(add); val g: {ty} = f; return named(g) * 2; }}"
        );
        assert_eq!(run(&source), "42", "{ty}");
    }
}

#[test]
fn functions_and_lambdas_are_values() {
    for (body, expected) in [
        ("return on_41(inc);", "42"),
        ("return on_41(|x| -> x + 1);", "42"),
        ("return on_41(|int x| : int -> { val int y = x; return inc(y); });", "42"),
        ("val f = inc; val g = f; return on_41(g) + f(0) + g(0);", "44"),
        ("val f = |int x| -> x + 1; return on_41(f) + f(0);", "43"),
        ("val f = |int x| : int -> inc(x) * 2; return f(20);", "42"),
        ("let fnc(int) => int f = inc; val a = f(40); set f <- dec; val b = f(44); set f <- |x| -> x * 0; return a + b + f(9);", "84"),
        ("val bool up = 3 > 2; val (int) => int f = up ? inc : dec; return f(41);", "42"),
        ("let int v = 0; for (let int i = 0; i < 42; i++) { val f = inc; set v <- f(v); } return v;", "42"),
        ("if true do val f = |int x| -> x + 1; return on_41(f); fi return 0;", "42"),
        ("val f = inc; return on_41(borrow! f) + on_41(copy! f) + on_41(take! f);", "126"),
    ] {
        main_gives(body, expected);
    }
}

#[test]
fn a_function_can_choose_and_keep_a_function() {
    let source = "
        fnc inc(int x): int { return x + 1; }
        fnc pick(bool up): (int) => int { if up do return inc; fi return |int x| -> x - 1; }
        fnc keep(rebind (int) => int f): (int) => int { return take! f; }
        pub fnc main(): int { val up = pick(true); val down = keep(pick(false)); return up(up(41)) * 10 + down(3); }";
    assert_eq!(run(source), "432");
}

#[test]
fn every_scalar_type_and_void_work() {
    let source = "
        fnc size(string s): int { if s == \"abc\" do return 3; fi return 0; }
        fnc both(fnc(string) => int f, fnc(bool) => bool g, fnc(float) => float h): int {
          if g(h(1.5) > 2.5) do return f(\"abc\"); fi return 0;
        }
        fnc show(int x): void { stdio.println(\"x\"); return; }
        fnc twice(fnc(int) => void f): void { f(1); f(2); return; }
        pub fnc main(): int { twice(show); twice(|x| -> { stdio.println(\"y\"); }); return both(size, |b| -> b, |x| -> x * 2.0); }";
    assert_eq!(run(source), "....3");
}

#[test]
fn a_parameter_hides_a_function_of_the_same_name() {
    let source = format!("{BASE} fnc go(fnc(int, int) => int add): int {{ return add(50, 8); }} pub fnc main(): int {{ return go(|a, b| -> a - b); }}");
    assert_eq!(run(&source), "42");
}

#[test]
fn methods_recursion_overloads_and_errors_work() {
    for (source, expected) in [
        ("define class Crate as
            let int n = 20;
            pub map(self)(fnc(int) => int f): int { return f(self.n); }
            pub pick(self)(): fnc(int) => int { return |int x| -> x + 2; }
          end
          pub fnc main(): int { val b = new Crate(); val g = b.pick(); return b.map(|x| -> x * 2) + g(0); }", "42"),
        ("fnc fact(int n, fnc(int, int) => int mul): int { if n <= 1 do return 1; fi return mul(n, fact(n - 1, mul)); }
          pub fnc main(): int { return fact(4, |a, b| -> a * b); }", "24"),
        ("fnc f(int a): int { return a; } fnc f(int a, int b): int { return a + b; }
          fnc go(fnc(int, int) => int g): int { return g(40, 2); } pub fnc main(): int { return go(f); }", "42"),
        ("fnc bad(int x): int { if x > 1 do throw Error(\"no\"); fi return x; }
          fnc run((int) => int f, int x): int { try { return f(x); } catch (Error e) { return 41; } }
          pub fnc main(): int { return run(bad, 5) + run(bad, 1); }", "42"),
        ("fnc go(fnc(int, int) => int f): int { return f.call(20, 2) + f.apply((18, 2)); }
          pub fnc main(): int { return go(|a, b| -> a + b); }", "42"),
    ] {
        assert_eq!(run(source), expected, "{source}");
    }
}

#[test]
fn wrong_programs_are_refused() {
    for (body, code, text) in [
        ("return on_41(add);", "E_TYPE", "argument 1 of 'on_41': expected a function of type fnc(int)->int, found fnc(int,int)->int"),
        ("return on_41(|a, b| -> a);", "E_ARITY", "1 parameters, found 2"),
        ("return on_41(|bool a| -> 1);", "E_TYPE", "'a' must have type int"),
        ("return on_41(|x| : bool -> x > 1);", "E_TYPE", "gives bool, expected int"),
        ("return on_41(|x| -> x > 1);", "E_TYPE", "bool"),
        ("return on_41(41);", "E_TYPE", "argument 1 of 'on_41'"),
        ("val f = inc; return f(1, 2);", "E_ARITY", "expects 1 arguments, got 2"),
        ("val f = inc; return f(true);", "E_TYPE", "argument 1 of 'function value' has type bool"),
        ("val f = inc; set f <- dec; return 0;", "E_IMMUTABLE", "f"),
        ("val k = 1; return on_41(|x| -> x + k);", "E_CAPTURE", "'k'"),
        ("val f = inc; return on_41(|x| -> f(x));", "E_CAPTURE", "'f'"),
        ("let int k = 1; return on_41(|x| -> { set k <- x; return x; });", "E_CAPTURE", "'k'"),
        ("val f = |x| -> x + 1; return on_41(f);", "E_UNSUPPORTED", "parameter types"),
        ("val f = inc; val a = on_41(take! f); return f(1);", "E_MOVED", "f"),
        ("val f = inc; return f.name;", "E_", ""),
        ("val f = inc; val g = f; return f == g ? 1 : 0;", "E_TYPE", "not an operand"),
        ("val f = inc; return f + 1;", "E_TYPE", "not an operand"),
        ("val f = inc; stdio.println(f); return 0;", "E_UNSUPPORTED", "printing"),
        ("return inc;", "E_TYPE", "fnc(int)->int"),
    ] {
        let (found, message) = refusal(&format!("{BASE} pub fnc main(): int {{ {body} }}"));
        assert!(found.starts_with(code) && message.contains(text), "{body}\n{found}: {message}");
    }
    for (source, code) in [
        ("susp fnc s(int x): int { return x; } fnc go((int) => int f): int { return f(1); } pub fnc main(): int { return go(s); }", "E_UNSUPPORTED"),
        ("fnc inc(int x): int { return x; } define class A as let fnc(int) => int f = inc; end pub fnc main(): int { return 1; }", "E_UNSUPPORTED"),
        ("fnc f(int a): int { return a; } fnc f(int a, int b): int { return a; } pub fnc main(): int { val g = f; return 1; }", "E_TYPE"),
    ] {
        assert_eq!(refusal(source).0, code, "{source}");
    }
}

#[test]
fn a_pure_function_may_call_only_pure_values() {
    let program = |target: &str| {
        format!("{target} pure fnc go((int) => int f): int {{ return f(41); }} pub fnc main(): int {{ return go(one); }}")
    };
    assert_eq!(run(&program("pure fnc one(int x): int { return x; }")), "41");
    assert_eq!(refusal(&program("fnc one(int x): int { stdio.println(\"x\"); return x; }")).0, "E_PURE");
}

#[test]
fn output_is_stable_and_javascript_works() {
    let source = format!("{BASE} pub fnc main(): int {{ return on_41(inc) + on_41(|x| -> x); }}");
    assert_eq!(compile(&source).unwrap(), compile(&source).unwrap());
    compile_js(&source).unwrap();
    // A program without function values keeps its bytes: no enum, no dispatcher.
    let plain = compile("fnc inc(int x): int { return x + 1; } pub fnc main(): int { return inc(41); }").unwrap();
    assert!(!plain.windows(5).any(|w| w == b"$call"));
}

/// Compiles `main` with one other file, `./lib.atto`.
fn linked(main: &str, lib: &str) -> Result<Vec<u8>, Diagnostic> {
    compile_with_imports(main, std::path::Path::new("main.atto"), |path| {
        assert_eq!(path, std::path::Path::new("lib.atto"));
        Ok(lib.to_owned())
    })
}

const SQUARED: &str = "extension mtd (int self) squared() -> int { return self * self; } ";

#[test]
fn a_lambda_can_call_an_extension_method() {
    for body in ["return on_41(|int x| -> x.squared());", "val (int) => int f = |x| -> x.squared(); return f(41);",
        "val f = |int x|: int -> x.squared(); return f(41);"] {
        assert_eq!(run(&format!("{SQUARED} {BASE} pub fnc main(): int {{ {body} }}")), "1681", "{body}");
    }
}

#[test]
fn function_values_work_in_an_imported_file() {
    let main = "import fnc run from './lib.atto'; fnc on((int) => int f, int x): int { return f(x); }
        extension mtd (int self) squared() -> int { return self + 1; }
        pub fnc main(): int { return run(6) * 100 + on(|int y| -> y.squared(), 1); }";
    for ty in ["fnc(int) => int", "(int) => int", "(int). -> int", "|int|. => int", "Fnc<int, (int)>"] {
        let lib = format!("{SQUARED} fnc on({ty} f, int x): int {{ return f(x); }}
            pub fnc run(int x): int {{ return on(|int y| -> y.squared() + 6, x); }}");
        // Each file uses its own `squared`.
        assert_eq!(execute(&lib, linked(main, &lib)), "4202", "{ty}");
    }
}

#[test]
fn an_imported_function_is_passed_through_a_lambda() {
    let lib = "pub fnc inc(int x): int { return x + 1; }";
    let main = |value: &str| format!("import fnc inc from './lib.atto'; fnc on((int) => int f): int {{ return f(41); }}
        pub fnc main(): int {{ return on({value}); }}");
    let wrapped = main("|int x| -> inc(x)");
    assert_eq!(execute(&wrapped, linked(&wrapped, lib)), "42");
    let refused = linked(&main("inc"), lib).expect_err("only direct calls are linked");
    assert_eq!((refused.code, refused.message.as_str()), ("E_UNSUPPORTED", "imported function supports direct calls only"));
}
