//! Built-in annotations and attributes: `@name`, `#[name]` and `#![name]`.
//! Programs that must run are run in Node, and each rejected program checks its error code.
use atto_compiler::{compile, compile_with_diagnostics, compile_with_imports, parser::LanguageVersion, Diagnostic};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn run(source: &str, expected: i32) {
    let wasm = compile(source).unwrap_or_else(|e| panic!("{e}\n{source}"));
    let script = "const i=new WebAssembly.Instance(new WebAssembly.Module(require('fs').readFileSync(0)),{});\
        require('assert/strict').equal(i.exports.main(), BigInt(process.argv[1]));";
    let mut node = Command::new("node").args(["-e", script, &expected.to_string()])
        .stdin(Stdio::piped()).spawn().unwrap();
    node.stdin.take().unwrap().write_all(&wasm).unwrap();
    assert!(node.wait().unwrap().success(), "{source}");
}

fn rejects(source: &str, code: &str) -> Diagnostic {
    let e = compile(source).expect_err(source);
    assert_eq!(e.code, code, "{e}\n{source}");
    e
}

fn warnings(source: &str) -> Vec<(&'static str, u32)> {
    let (_, found) = compile_with_diagnostics(source, LanguageVersion::Legacy).unwrap_or_else(|e| panic!("{e}\n{source}"));
    found.iter().map(|w| (w.code, w.pos.line)).collect()
}

const MAIN: &str = "pub fnc main(): int { return 42; }";

fn child(method: &str) -> String {
    format!("define class Root as\n  pub value(): int {{ return 1; }}\nend\n\
        define class Child extends Root as\n  {method}\nend\n\
        pub fnc main(): int {{ val c = new Child(); return c.value(); }}")
}

#[test]
fn override_is_an_annotation() {
    let body = "value(): int { return 42; }";
    let keyword = compile(&child(&format!("pub override {body}"))).unwrap();
    for form in ["@override pub", "@override\n  pub", "#[override] pub", "@Override pub", "@override() pub",
        "@override @doc(\"Answers.\") pub", "#[override, inline] pub"] {
        let source = child(&format!("{form} {body}"));
        assert_eq!(compile(&source).unwrap_or_else(|e| panic!("{e}\n{source}")), keyword, "{form}");
        run(&source, 42);
    }
    run(&child(&format!("@override pub mtd {body}")), 42);
}

#[test]
fn override_is_checked() {
    rejects(&child("@override pub other(): int { return 42; }"), "E_OVERRIDE");
    rejects(&child("pub value(): int { return 42; }"), "E_OVERRIDE_REQUIRED");
    rejects(&child("@override pub override value(): int { return 42; }"), "E_ATTRIBUTE_DUPLICATE");
    rejects(&child("@override @override pub value(): int { return 42; }"), "E_ATTRIBUTE_DUPLICATE");
    rejects(&child("@override #[override] pub value(): int { return 42; }"), "E_ATTRIBUTE_DUPLICATE");
    rejects(&child("@override(1) pub value(): int { return 42; }"), "E_ATTRIBUTE_ARGUMENT");
    rejects(&format!("@override define class A as end\n{MAIN}"), "E_ATTRIBUTE_TARGET");
    rejects("@override pub fnc main(): int { return 42; }", "E_OVERRIDE");
}

#[test]
fn final_stops_extension_and_override() {
    let root = |class: &str, method: &str| format!("{class} define class Root as\n  {method} pub value(): int {{ return 1; }}\nend\n");
    let child = "define class Child extends Root as\n  @override pub value(): int { return 42; }\nend\n";
    let main = "pub fnc main(): int { val c = new Child(); return c.value(); }";
    run(&format!("{}{child}{main}", root("", "")), 42);
    rejects(&format!("{}{child}{main}", root("@final", "")), "E_FINAL");
    rejects(&format!("{}{child}{main}", root("", "@final")), "E_FINAL");
    // The final method is two levels up.
    let middle = "define class Middle extends Root as end\n";
    let low = child.replace("extends Root", "extends Middle");
    rejects(&format!("{}{middle}{low}{main}", root("", "@final")), "E_FINAL");
    run(&format!("{}pub fnc main(): int {{ val r = new Root(); return r.value() + 41; }}", root("@final", "@final")), 42);
}

#[test]
fn deprecated_warns_at_each_use() {
    let source = "@deprecated(\"it rounds down\", use_instead: \"add\", since: \"1.2\")\n\
        fnc old_add(int a, int b): int { return a + b; }\n\
        fnc add(int a, int b): int { return a + b; }\n\
        pub fnc main(): int {\n  val x = old_add(1, 1);\n  return old_add(x, add(20, 20));\n}";
    assert_eq!(warnings(source), [("W_DEPRECATED", 5), ("W_DEPRECATED", 6)]);
    let (_, found) = compile_with_diagnostics(source, LanguageVersion::Legacy).unwrap();
    assert_eq!(found[0].message, "'old_add' is deprecated since 1.2: it rounds down; use 'add' instead");
    run(source, 42);
    // The declaration may use itself, and unused code gives no warning.
    assert_eq!(warnings(&format!("@deprecated fnc f(int n): int {{ if n < 1 {{ return 0; }} return f(n - 1); }}\n{MAIN}")), []);
}

#[test]
fn deprecated_methods_follow_the_type() {
    let source = "define class Old as\n  @deprecated pub value(): int { return 21; }\nend\n\
        define class New as\n  pub value(): int { return 21; }\nend\n\
        pub fnc main(): int {\n  val a = new Old();\n  val b = new New();\n  val x = a.value();\n  return x + b.value();\n}";
    assert_eq!(warnings(source), [("W_DEPRECATED", 10)]);
    let class = "@deprecated(\"use New\")\ndefine class Old as\n  pub value(): int { return 42; }\nend\n\
        pub fnc main(): int {\n  val a = new Old();\n  return a.value();\n}";
    assert_eq!(warnings(class).first(), Some(&("W_DEPRECATED", 6)));
}

#[test]
fn an_inherited_method_keeps_its_attributes() {
    let source = |attribute: &str| format!("fnc old(): int {{ return 21; }}\n\
        define class Root as\n  {attribute} pub value(): int {{ return old(); }}\nend\n\
        define class Child extends Root as end\n\
        pub fnc main(): int {{\n  val c = new Child();\n  val r = new Root();\n  return c.value() + r.value();\n}}");
    assert_eq!(warnings(&source("@deprecated")), [("W_DEPRECATED", 9), ("W_DEPRECATED", 9)]);
    // Inheriting a final method does not override it.
    run(&source("@final"), 42);
    // The body of the method is in both classes, but gives one warning.
    assert_eq!(warnings(&format!("@deprecated {}", source(""))), [("W_DEPRECATED", 3)]);
}

#[test]
fn attributes_work_inside_a_module() {
    let source = |a: &str| format!("define module M as\n  {a} pub fnc value(): int {{ return 42; }}\nend\n\
        pub fnc main(): int {{\n  return M.value();\n}}");
    run(&source(""), 42);
    let (_, found) = compile_with_diagnostics(&source("@deprecated"), LanguageVersion::Legacy).unwrap();
    assert_eq!(found.iter().map(|w| (w.code, w.pos.line)).collect::<Vec<_>>(), [("W_DEPRECATED", 5)]);
    assert!(found[0].message.contains("'value' is deprecated"), "{}", found[0].message);
}

#[test]
fn must_use_warns_when_a_result_is_dropped() {
    let source = |call: &str| format!("@must_use(\"it changes nothing\")\nfnc twice(int n): int {{ return n * 2; }}\n\
        pub fnc main(): int {{\n  {call}\n  return 42;\n}}");
    assert_eq!(warnings(&source("twice(1);")), [("W_UNUSED_RESULT", 4)]);
    assert_eq!(warnings(&source("val n = twice(1);")), []);
    let method = "define class A as\n  @must_use pub value(): int { return 1; }\nend\n\
        pub fnc main(): int {\n  val a = new A();\n  a.value();\n  return 42;\n}";
    assert_eq!(warnings(method), [("W_UNUSED_RESULT", 6)]);
    // A type can ask for the same.
    let class = |call: &str| format!("@must_use define class Ticket as\n  pub int n = 1;\nend\n\
        fnc make(): Ticket {{ return new Ticket(); }}\n\
        pub fnc main(): int {{\n  {call}\n  return 42;\n}}");
    assert_eq!(warnings(&class("make();")), [("W_UNUSED_RESULT", 6)]);
    assert_eq!(warnings(&class("val t = make();")), []);
}

#[test]
fn lint_levels() {
    let source = |file: &str, main: &str| format!("{file}\n@deprecated fnc old(): int {{ return 42; }}\n\
        {main}\npub fnc main(): int {{ return old(); }}");
    assert_eq!(warnings(&source("", "")), [("W_DEPRECATED", 4)]);
    assert_eq!(warnings(&source("", "#[allow(deprecated, reason: \"moved next week\")]")), []);
    assert_eq!(warnings(&source("#![allow(deprecated)]", "")), []);
    assert_eq!(warnings(&source("", "#[expect(deprecated)]")), []);
    assert_eq!(warnings(&source("", "#[expect(deprecated, unused_result)]")), [("W_EXPECT_UNMET", 3)]);
    assert_eq!(warnings(&source("#![deny(deprecated)]", "@allow(deprecated)")), []);
    rejects(&source("#![deny(deprecated)]", ""), "E_DEPRECATED");
    rejects(&source("", "@deny(deprecated)"), "E_DEPRECATED");
    rejects(&source("#![forbid(deprecated)]", "@allow(deprecated)"), "E_LINT_FORBIDDEN");
    rejects(&source("", "@allow(no_such_lint)"), "E_LINT_UNKNOWN");
    run(&format!("#![deny(unsafe)]\n{MAIN}"), 42);
    rejects(&format!("#![allow(unsafe)]\n{MAIN}"), "E_ATTRIBUTE_AUTHORITY");
    rejects(&format!("{MAIN}\n#![deny(unsafe)]"), "E_ATTRIBUTE_POSITION");
}

#[test]
fn an_actor_can_require_its_supervisor() {
    let source = |annotation: &str, spawn: &str| format!("{annotation}\ndefine actor Worker as\n  \
        receive(ActorMail<int> mail): void {{ return; }}\nend\n\
        pub fnc main(): int {{\n  val w = {spawn};\n  w.send(1);\n  return 0;\n}}");
    compile(&source("@supervised_by(workers)", "spawn Worker() under workers")).unwrap();
    compile(&source("", "spawn Worker()")).unwrap();
    let e = rejects(&source("@supervised_by(workers)", "spawn Worker()"), "E_SUPERVISOR_REQUIRED");
    assert_eq!(e.pos.line, 6);
    rejects(&source("@supervised_by(Root)", "spawn Worker() under workers"), "E_SUPERVISOR_SELECTION");
    rejects(&source("@supervised_by", "spawn Worker() under workers"), "E_ATTRIBUTE_ARGUMENT");
    assert_eq!(warnings(&source("#[turn_cycles(4)]", "spawn Worker()")), [("W_NO_EFFECT", 1)]);
    rejects(&source("#[turn_cycles(0)]", "spawn Worker()"), "E_ATTRIBUTE_ARGUMENT");
}

#[test]
fn a_known_attribute_without_an_implementation_is_refused() {
    let actor = |a: &str| format!("{a}\ndefine actor Worker as\n  receive(ActorMail<int> mail): void {{ return; }}\nend\n{MAIN}");
    for a in ["#[mailbox_capacity(1024)]", "#[restart(#permanent)]", "@restart(#transient)",
        "#[restart_limit(3, within: 10s)]", "#[urgent_mail(Msg.Ack, capacity: 64)]", "@turn_deadline(50ms)",
        "#[turn_cycles(1), restart(#permanent)]"] {
        let e = rejects(&actor(a), "E_ATTRIBUTE_UNSUPPORTED");
        assert_eq!(e.pos.line, 1, "{a}");
    }
    rejects(&format!("#[bench] {MAIN}"), "E_ATTRIBUTE_UNSUPPORTED");
    rejects(&format!("@deprecated define enum E as A, B end\n{MAIN}"), "E_ATTRIBUTE_UNSUPPORTED");
}

#[test]
fn mistakes_are_named() {
    assert!(rejects(&child("@overide pub value(): int { return 42; }"), "E_ATTRIBUTE_UNKNOWN").message.contains("'override'"));
    rejects(&format!("#[no_such_thing] {MAIN}"), "E_ATTRIBUTE_UNKNOWN");
    rejects(&format!("#[] {MAIN}"), "E_ATTRIBUTE_SYNTAX");
    rejects(&format!("#[inline {MAIN}"), "E_ATTRIBUTE_SYNTAX");
    rejects(&format!("#[inline(#sometimes)] {MAIN}"), "E_ATTRIBUTE_ARGUMENT");
    rejects(&format!("@doc(42) {MAIN}"), "E_ATTRIBUTE_ARGUMENT");
    rejects(&format!("@doc {MAIN}"), "E_ATTRIBUTE_ARGUMENT");
    rejects(&format!("@deprecated(reason: \"a\", reason: \"b\") {MAIN}"), "E_ATTRIBUTE_ARGUMENT");
    rejects(&format!("@deprecated(why: \"a\") {MAIN}"), "E_ATTRIBUTE_ARGUMENT");
    rejects("pub fnc main(): int { #[inline] return 42; }", "E_ATTRIBUTE_TARGET");
}

#[test]
fn constants_and_strings_are_not_attributes() {
    run("pub fnc main(): int { int @deprecated = 42; return deprecated; }", 42);
    run("pub fnc main(): int { int @final = 42; return final; }", 42);
    run("pub fnc main(): int { val s = \"#[test] @override\"; return 42; }", 42);
    rejects("pub fnc main(): int { val s = #ready; return 42; }", "E_UNSUPPORTED");
}

#[test]
fn hints_and_documentation_change_nothing() {
    let plain = compile(MAIN).unwrap();
    for a in ["@doc(\"Runs.\")", "@since(\"1.0\")", "@inline", "#[inline(#never), cold]", "@hot"] {
        assert_eq!(compile(&format!("{a} {MAIN}")).unwrap(), plain, "{a}");
    }
    run("@pure fnc twice(int n): int { return n * 2; }\npub fnc main(): int { return twice(21); }", 42);
}

#[test]
fn bracket_form_reaches_the_older_passes() {
    let source = |a: &str| format!("{a}\nfnc f(x:int):int {{ return x; }}\npub fnc main():int {{ return f(42); }}");
    assert_eq!(compile(&source("#[noalloc, nocopy]")).unwrap(), compile(&source("@noalloc\n@nocopy")).unwrap());
    // That pass has its own program shape. It must not drop a lint attribute silently.
    rejects(&source("@noalloc @deprecated"), "E_ATTRIBUTE_PROFILE");
}

#[test]
fn an_earlier_rejected_source_leaves_nothing_behind() {
    compile("@deprecated fnc f(): int { return true; }\npub fnc main(): int { return f(); }").unwrap_err();
    assert_eq!(warnings("            fnc f(): int { return 42; }\npub fnc main(): int { return f(); }"), []);
}

/// Compiles `main.atto` with one other file, `lib.atto`.
fn with_library(library: &str, main: &str) -> Result<Vec<u8>, Diagnostic> {
    compile_with_imports(main, std::path::Path::new("main.atto"), |path| {
        assert!(path.ends_with("lib.atto"), "{path:?}");
        Ok(library.to_owned())
    })
}

#[test]
fn imported_declarations_never_lose_an_attribute() {
    let main = "import fnc twice from \"./lib\";\npub fnc main(): int { return twice(21); }";
    let library = "pub fnc twice(int n): int { return n * 2; }";
    let plain = with_library(library, main).unwrap();
    // A hint changes nothing. What needs a check is checked or refused.
    assert_eq!(with_library(&format!("@doc(\"Doubles.\") {library}"), main).unwrap(), plain);
    for (library, main, code) in [
        (format!("@deprecated {library}"), format!("#![deny(deprecated)]\n{main}"), ["E_DEPRECATED", "E_ATTRIBUTE_PROFILE", "E_ATTRIBUTE_POSITION"]),
        (format!("#![forbid(deprecated)]\n@allow(deprecated) {library}"), main.to_owned(), ["E_LINT_FORBIDDEN", "E_ATTRIBUTE_PROFILE", "E_ATTRIBUTE_POSITION"]),
        (library.to_owned(), format!("#![forbid(deprecated)]\n{}", main.replace("pub fnc", "@allow(deprecated) pub fnc")), ["E_LINT_FORBIDDEN", "E_ATTRIBUTE_PROFILE", "E_ATTRIBUTE_POSITION"]),
        (format!("@restart(#permanent) {library}"), main.to_owned(), ["E_ATTRIBUTE_UNSUPPORTED"; 3]),
    ] {
        let e = with_library(&library, &main).expect_err(&library);
        assert!(code.contains(&e.code), "{e}\n{library}\n{main}");
    }
}

#[test]
fn a_compiler_that_cannot_check_an_attribute_refuses_it() {
    let source = |a: &str| format!("{a}\n{MAIN}");
    for a in ["@deprecated", "#![deny(deprecated)]"] {
        for result in [atto_compiler::compile_verified_strict(&source(a)), atto_compiler::durable_counter_actor::compile(&source(a))] {
            assert_eq!(result.expect_err(a).code, "E_ATTRIBUTE_PROFILE", "{a}");
        }
        compile(&source(a)).unwrap();
        // A scan of the same source is not a compile.
        atto_compiler::lexer::scan(&source(a)).unwrap();
        assert_eq!(atto_compiler::lexer::lex(&source(a)).unwrap_err().code, "E_ATTRIBUTE_PROFILE");
    }
}
