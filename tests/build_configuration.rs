//! `#[cfg]`, `#[cfg_attr]`, `#[test]` and `#[derive]`. Programs that must run are run in Node.
use atto_compiler::build_config::{operating_system, with, BuildConfig};
use atto_compiler::{atto_test, compile, compile_js, compile_with_diagnostics, compile_with_imports, parser::LanguageVersion, Diagnostic};
use std::{io::Write, path::Path, process::{Command, Stdio}};

const MAIN: &str = "pub fnc main(): int { return 42; }";

/// What `main` returns, or `None` when the program stops with an error.
fn run_wasm(wasm: &[u8]) -> Option<String> {
    let script = "const i=new WebAssembly.Instance(new WebAssembly.Module(require('fs').readFileSync(0)),{});\
        try{process.stdout.write(String(i.exports.main()))}catch(e){process.exit(3)}";
    let mut node = Command::new("node").args(["-e", script]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    node.stdin.take().unwrap().write_all(wasm).unwrap();
    let out = node.wait_with_output().unwrap();
    match out.status.code() { Some(0) => Some(String::from_utf8(out.stdout).unwrap()), Some(3) => None, other => panic!("{other:?}") }
}

fn run(source: &str) -> String {
    run_wasm(&compile(source).unwrap_or_else(|e| panic!("{e}\n{source}"))).expect("main returns")
}

fn rejects(source: &str, code: &str) -> Diagnostic {
    let e = compile(source).expect_err(source);
    assert_eq!(e.code, code, "{e}\n{source}");
    e
}

fn config(change: impl FnOnce(&mut BuildConfig)) -> BuildConfig {
    let mut c = BuildConfig::default();
    change(&mut c);
    c
}

/// Compiles two declarations of `f`, one for each result of `condition`.
fn holds(condition: &str, config: &BuildConfig) -> bool {
    let source = format!("#[cfg({condition})] fnc f(): int {{ return 1; }}\n#[cfg(!({condition}))] fnc f(): int {{ return 0; }}\n\
        pub fnc main(): int {{ return f(); }}");
    with(config.clone(), || run(&source)) == "1"
}

#[test]
fn a_condition_reads_the_build_configuration() {
    let plain = BuildConfig::default();
    let other = config(|c| {
        c.test = true;
        c.release = true;
        c.os = operating_system("linux");
        c.features.insert("net".into(), true);
        c.features.insert("gui".into(), false);
    });
    for (condition, without, with_other) in [
        ("test", false, Some(true)), ("debug", true, Some(false)), ("release", false, Some(true)),
        ("!test", true, Some(false)), ("not test", true, Some(false)),
        ("test && release", false, Some(true)), ("test and debug", false, Some(false)),
        ("test || debug", true, Some(true)), ("release or test", false, Some(true)),
        // `&&` binds more strongly than `||`.
        ("debug || test && release", true, Some(true)), ("(debug || test) && release", false, Some(true)),
        ("target.arch == #wasm32", true, Some(true)), ("target.backend != #llvm", true, Some(true)),
        ("target.backend eq #wasm", true, Some(true)), ("target.backend neq #wasm", false, Some(false)),
    ] {
        assert_eq!(holds(condition, &plain), without, "{condition}");
        if let Some(expected) = with_other { assert_eq!(holds(condition, &other), expected, "{condition}"); }
    }
    assert!(holds("target.os == #linux && feature: \"net\"", &other));
    assert!(holds("target.os != #windows && !(feature: \"gui\")", &other));
    // JavaScript output is another backend, and has no processor.
    let source = |c: &str| format!("#[cfg({c})] fnc f(): int {{ return 1; }}\npub fnc main(): int {{ return f(); }}");
    compile_js(&source("target.backend == #js")).unwrap();
    atto_compiler::compile_js_namespace_file_v2(&source("target.backend == #js")).unwrap();
    assert_eq!(compile_js(&source("target.arch == #wasm32")).unwrap_err().code, "E_CFG_UNKNOWN");
}

#[test]
fn an_unknown_setting_is_an_error_and_not_false() {
    let source = |c: &str| format!("#[cfg({c})] fnc f(): int {{ return 1; }}\n{MAIN}");
    for c in ["tset", "target.cpu == #wasm32", "target.os == #plan9", "target.os == #linux", "feature: \"net\"",
        // The other side already decides the result, but the name is still wrong.
        "debug || tset", "test && feature: \"net\""] {
        rejects(&source(c), "E_CFG_UNKNOWN");
    }
    for c in ["target.os == \"linux\"", "feature: net"] { rejects(&source(c), "E_CFG_TYPE"); }
    for c in ["target.os", "target", "test test", "(test", "test &&", "feature \"net\"", "1 == 1", "test & & debug", "test | debug"] {
        assert!(["E_ATTRIBUTE_SYNTAX", "E_SYNTAX"].contains(&compile(&source(c)).expect_err(c).code), "{c}");
    }
    rejects(&source(""), "E_ATTRIBUTE_ARGUMENT");
    rejects(&source("test, debug"), "E_ATTRIBUTE_ARGUMENT");
    rejects(&format!("#[cfg] {MAIN}"), "E_ATTRIBUTE_ARGUMENT");
    rejects(&source(&format!("{}test{}", "(".repeat(40), ")".repeat(40))), "E_SOURCE_LIMIT");
}

#[test]
fn an_excluded_declaration_is_not_in_the_program() {
    let plain = compile(MAIN).unwrap();
    for item in [
        "fnc f(): int { return missing(); }", "pub fnc f(Missing m): Missing { return m; }", "define class C as\n  Missing m;\n  pub f(): int { return 1; }\nend",
        "define struct S as\n  int x;\nend", "define enum E as\n  A\n  B { int n }\nend", "define trait T as\n  pub f(): int;\nend",
        "define interface I as\n  f(): int;\nend", "define module M as\n  define class C as end\n  pub fnc f(): int { return 1; }\nend",
        "define module M {\n  pub fnc f(): int { return missing(); }\n}",
        "define actor A as\n  receive(ActorMail<Missing> mail): void { return; }\nend", "define serial actor A receives int as\n  int n = 0;\nend",
        "define supervisor S as\nend", "import fnc missing from \"./missing\";", "@deprecated fnc f(): int { return 1; }",
    ] {
        for source in [format!("#[cfg(test)] {item}\n{MAIN}"), format!("@cfg(debug) @cfg(test) {item}\n{MAIN}"), format!("#[cfg(debug), cfg(test)]\n{item}\n{MAIN}")] {
            assert_eq!(compile(&source).unwrap_or_else(|e| panic!("{e}\n{source}")), plain, "{source}");
        }
    }
    // Members, and the whole file.
    assert_eq!(run(&format!("define class C as\n  #[cfg(test)] pub int n = 1;\n  #[cfg(debug)] pub int n = 42;\n\
        #[cfg(test)] pub f(): int {{ return 1; }}\n  @cfg(debug) pub f(): int {{ return self.n; }}\nend\n\
        pub fnc main(): int {{ val c = new C(); return c.f(); }}")), "42");
    assert_eq!(compile(&format!("#![cfg(test)]\n{MAIN}")).unwrap_err().code, compile("").unwrap_err().code);
    assert_eq!(run(&format!("#![cfg(debug)]\n{MAIN}")), "42");
}

#[test]
fn cfg_reports_what_it_cannot_leave_out() {
    rejects(&format!("define enum E as\n  #[cfg(test)] A\n  B\nend\n{MAIN}"), "E_ATTRIBUTE_UNSUPPORTED");
    rejects(&format!("define enum E as\n  A {{ int n }}\n  #[cfg(test)] B\n  C\nend\n{MAIN}"), "E_ATTRIBUTE_UNSUPPORTED");
    for body in ["#[cfg(test)] return 1;", "@cfg(debug) return 1;", "@cfg(debug) int n = 1;", "val a = 1; #[cfg(test)] val b = 1;",
        "if true { #[cfg(test)] int n = 1; }", "#[test] fnc t(): void { return; }"] {
        rejects(&format!("pub fnc main(): int {{ {body} return 42; }}"), "E_ATTRIBUTE_TARGET");
        rejects(&format!("define module M {{\n  pub fnc f(): int {{ {body} return 42; }}\n}}\n{MAIN}"), "E_ATTRIBUTE_TARGET");
    }
    // After a body and inside braces that belong to a type or a module.
    assert_eq!(run(&format!("define module M {{\n  pub fnc f(): int {{ if true {{ return 1; }} return 2; }}\n  #[cfg(test)] fnc g(): int {{ return missing(); }}\n}}\n{MAIN}")), "42");
    assert!(compile(&format!("#[cfg(test)] fnc f(): int {{ return 1;\n{MAIN}")).is_err());
}

#[test]
fn cfg_attr_applies_attributes() {
    let source = |a: &str| format!("{a} fnc old(): int {{ return 42; }}\npub fnc main(): int {{ return old(); }}");
    let warnings = |a: &str| compile_with_diagnostics(&source(a), LanguageVersion::Legacy).unwrap_or_else(|e| panic!("{e}: {a}")).1.len();
    assert_eq!(warnings("#[cfg_attr(debug, deprecated)]"), 1);
    assert_eq!(warnings("@cfg_attr(debug, doc(\"Old.\"), deprecated(\"why\"),)"), 1);
    assert_eq!(warnings("#[cfg_attr(release, deprecated)]"), 0);
    assert_eq!(warnings("#[cfg_attr(debug, cfg_attr(debug, deprecated))]"), 1);
    assert_eq!(warnings("#[cfg_attr(debug, cfg_attr(release, deprecated))]"), 0);
    rejects(&source("#[cfg_attr(debug, cfg(test))]"), "E_UNBOUND");
    // The same rules as for the attribute itself.
    rejects(&source("#[cfg_attr(debug, deprecated), deprecated]"), "E_ATTRIBUTE_DUPLICATE");
    rejects(&source("#[cfg_attr(debug, override(1))]"), "E_ATTRIBUTE_ARGUMENT");
    rejects(&source("#[cfg_attr(release, no_such_name)]"), "E_ATTRIBUTE_UNKNOWN");
    rejects(&source("#[cfg_attr(debug)]"), "E_ATTRIBUTE_ARGUMENT");
    rejects(&source("#[cfg_attr(tset, deprecated)]"), "E_CFG_UNKNOWN");
}

#[test]
fn the_configuration_reaches_imported_files_and_caches() {
    let library = "#[cfg(release)] pub fnc value(): int { return 1; }\n#[cfg(debug)] pub fnc value(): int { return 2; }";
    let main = "import fnc value from \"./lib\";\npub fnc main(): int { return value(); }";
    let build = || run_wasm(&compile_with_imports(main, Path::new("main.atto"), |_| Ok(library.into())).unwrap()).unwrap();
    let release = config(|c| c.release = true);
    // The same text, again and again: no cache may keep the other result.
    for _ in 0..2 {
        assert_eq!(build(), "2");
        assert_eq!(with(release.clone(), build), "1");
    }
    use atto_compiler::{incremental::{build_key, IncrementalCompiler}, linker::LinkUnit};
    let units = [LinkUnit { path: "main.atto", source: "#[cfg(release)] fnc f(): int { return 1; }\n#[cfg(debug)] fnc f(): int { return 2; }\n\
        pub fnc main(): int { return f(); }", package: "p" }];
    assert_ne!(build_key("main.atto", &units).unwrap(), with(release.clone(), || build_key("main.atto", &units).unwrap()));
    let mut cached = IncrementalCompiler::default();
    for _ in 0..2 {
        assert_eq!(run_wasm(&cached.compile("main.atto", &units).unwrap()).unwrap(), "2");
        assert_eq!(run_wasm(&with(release.clone(), || cached.compile("main.atto", &units)).unwrap()).unwrap(), "1");
    }
}

const TESTS: &str = "fnc twice(int n): int { return n * 2; }\n\
    #[test] fnc doubles(): void { if twice(2) != 4 { throw new Error(\"wrong\"); } return; }\n\
    #[test]\nfnc fails(): void { if twice(2) != 5 { throw new Error(\"wrong\"); } return; }\n\
    #[cfg(test)]\ndefine module Tests as\n  #[test] fnc smoke(): void { return; }\n  @test pub fnc open(): void { return; }\nend\n\
    pub fnc main(): int { return twice(21); }\n";

#[test]
fn a_test_exists_only_in_a_test_build_and_runs_alone() {
    assert_eq!(compile(TESTS).unwrap(), compile("fnc twice(int n): int { return n * 2; }\npub fnc main(): int { return twice(21); }").unwrap());
    let plain = BuildConfig::default();
    let tests = atto_test::find(TESTS, &plain).unwrap();
    assert_eq!(tests.cases().iter().map(|c| (c.name.as_str(), c.pos.line)).collect::<Vec<_>>(),
        [("doubles", 2), ("fails", 4), ("Tests.smoke", 7), ("Tests.open", 8)]);
    let results: Vec<bool> = tests.cases().iter().map(|c| {
        run_wasm(&tests.compile(c, &plain, compile).unwrap_or_else(|e| panic!("{e}: {}", c.name))).is_some()
    }).collect();
    assert_eq!(results, [true, false, true, true]);
    // A test may not use what the build leaves out, and its error names the right line.
    let broken = "#[test] fnc a(): void { return; }\n#[test] fnc b(): void { missing(); return; }";
    let tests = atto_test::find(broken, &plain).unwrap();
    assert_eq!(tests.compile(&tests.cases()[0], &plain, compile).unwrap_err().pos.line, 2);
}

#[test]
fn a_test_has_a_fixed_shape() {
    for test in ["fnc t(int n): void { return; }", "fnc t(): int { return 1; }", "fnc t() { return; }", "fnc t<T>(): void { return; }"] {
        rejects(&format!("#[test] {test}\n{MAIN}"), "E_TEST_SIGNATURE");
    }
    rejects(&format!("#[test] susp fnc t(): void {{ return; }}\n{MAIN}"), "E_ATTRIBUTE_UNSUPPORTED");
    rejects(&format!("define class C as\n  #[test] pub t(): void {{ return; }}\nend\n{MAIN}"), "E_ATTRIBUTE_TARGET");
    rejects(&format!("#[test] define class C as end\n{MAIN}"), "E_ATTRIBUTE_TARGET");
    rejects(&format!("#[test(1)] fnc t(): void {{ return; }}\n{MAIN}"), "E_ATTRIBUTE_ARGUMENT");
    let twice = "#[test] fnc t(): void { return; }\n#[test] fnc t(): void { return; }";
    assert_eq!(atto_test::find(twice, &BuildConfig::default()).err().unwrap().code, "E_DUPLICATE");
}

#[test]
fn derive_eq_compares_every_field() {
    let class = "define enum Color as\n  Red\n  Blue\nend\n#[derive(Eq)]\ndefine class P as\n  pub int n;\n  private string s;\n  pub bool b = true;\n\
        pub Color c;\n  pub float f;\n  constructor(int n, string s, Color c, float f) { self.n = n; self.s = s; self.c = c; self.f = f; }\nend\n";
    let equal = |a: &str, b: &str| run(&format!("{class}pub fnc main(): int {{\n  val a = new P({a});\n  val b = new P({b});\n\
        if a.equals(b) {{ return 1; }}\n  return 0;\n}}")) == "1";
    let a = "1, \"x\", Color.Red, 1.5";
    assert!(equal(a, a));
    for b in ["2, \"x\", Color.Red, 1.5", "1, \"y\", Color.Red, 1.5", "1, \"x\", Color.Blue, 1.5", "1, \"x\", Color.Red, 2.5"] {
        assert!(!equal(a, b), "{b}");
    }
    assert_eq!(run("@derive(Eq) define struct Q as\n  int x;\n  int y;\nend\npub fnc main(): int {\n  val a = new Q(1, 2);\n\
        val b = new Q(1, 2);\n  val c = new Q(1, 3);\n  if a.equals(b) && !a.equals(c) { return 42; }\n  return 0;\n}"), "42");
    assert_eq!(run("#[derive(Eq)] define class E as end\npub fnc main(): int { val a = new E(); if a.equals(a) { return 42; } return 0; }"), "42");
}

#[test]
fn derive_refuses_what_it_cannot_make() {
    let class = |a: &str| format!("{a} define class C as\n  pub int n = 1;\nend\n{MAIN}");
    for name in ["Debug", "Clone", "Hash"] {
        assert!(rejects(&class(&format!("#[derive({name})]")), "E_ATTRIBUTE_UNSUPPORTED").message.contains(name));
    }
    rejects(&class("#[derive(Eq, Eq)]"), "E_ATTRIBUTE_DUPLICATE");
    rejects(&class("#[derive(Eq)] #[derive(Eq)]"), "E_ATTRIBUTE_DUPLICATE");
    rejects(&class("#[derive]"), "E_ATTRIBUTE_ARGUMENT");
    rejects(&format!("#[derive(Eq)] {MAIN}"), "E_ATTRIBUTE_TARGET");
    rejects(&format!("#[derive(Eq)] define enum E as\n  A\n  B\nend\n{MAIN}"), "E_ATTRIBUTE_UNSUPPORTED");
    rejects(&format!("#[derive(Eq)] define class C as\n  pub equals(C other): bool {{ return true; }}\nend\n{MAIN}"), "E_DUPLICATE");
}

#[test]
fn the_command_line_builds_and_runs_tests() {
    let dir = std::env::temp_dir().join(format!("atto-build-configuration-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.atto");
    let attoc = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_attoc")).args(args).current_dir(&dir).output().unwrap();
    std::fs::write(&source, TESTS).unwrap();
    let built = attoc(&["--test", "main.atto", "-o", "out"]);
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/run-atto-tests.mjs");
    let ran = Command::new("node").arg(script).arg(dir.join("out")).output().unwrap();
    let text = String::from_utf8(ran.stdout).unwrap();
    assert_eq!(ran.status.code(), Some(1), "{text}");
    assert!(text.contains("pass  Tests.smoke\n") && text.contains("FAIL  fails  (line 4)\n") && text.ends_with("3 passed, 1 failed\n"), "{text}");

    std::fs::write(&source, "#[cfg(release && feature: \"net\" && target.os == #macos)] pub fnc main(): int { return 42; }").unwrap();
    assert!(attoc(&["--release", "--feature=net", "--target-os=macos", "main.atto", "-o", "a.wasm"]).status.success());
    for args in [&["--feature=net=off", "--release", "--target-os=macos"][..], &["--release", "--target-os=macos"], &["--feature=net", "--feature=net"], &["--feature="], &["--feature=net=maybe"]] {
        assert!(!attoc(&[args, &["main.atto", "-o", "b.wasm"]].concat()).status.success(), "{args:?}");
        assert!(!dir.join("b.wasm").exists());
    }
    std::fs::write(&source, MAIN).unwrap();
    assert_eq!(attoc(&["--test", "main.atto", "-o", "none"]).status.code(), Some(1));
    assert!(!dir.join("none").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}
