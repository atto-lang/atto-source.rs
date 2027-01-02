//! Dotted module names, compiled to Wasm and executed
//! (atto-spec import-selectors-v1, sections 2 and 4).
use atto_compiler::linker::{compile_linked, LinkUnit};
use atto_compiler::{compile, Diagnostic};
use std::io::Write;
use std::process::{Command, Stdio};

const BAZ: &str = "define pub module foo.bar.baz as\n\
    pub fnc twice(int n): int { return scale(n, 2); }\n\
    fnc scale(int n, int by): int { return n * by; }\nend\n";
const BAR: &str = "import module foo.bar.baz as inner from \"./baz.atto\";\n\
    define pub module foo.bar {\n\
    pub fnc four(int n): int { return inner.twice(inner.twice(n)); }\n}\n";
const FOO: &str = "define pub module foo { pub fnc one(): int { return 1; } }\n";

fn link(main: &str, others: &[(&str, &str)]) -> Result<Vec<u8>, Diagnostic> {
    let mut units = vec![LinkUnit { path: "main.atto", package: "app", source: main }];
    units.extend(others.iter().map(|(path, source)| LinkUnit { path, package: "app", source }));
    compile_linked("main.atto", &units)
}
fn runs(bytes: &[u8], expected: i64) {
    let script = format!("const fs=require('node:fs'); WebAssembly.instantiate(fs.readFileSync(0),{{}})\
        .then(({{instance}})=>{{const got=instance.exports.main();if(got!=={expected}n)throw Error(`got ${{got}}`);}})\
        .catch(e=>{{console.error(e);process.exitCode=1;}});");
    let mut child = Command::new("node").arg("-e").arg(script)
        .stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("node runs the guest");
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}
fn code(result: Result<Vec<u8>, Diagnostic>) -> &'static str {
    result.expect_err("invalid module use must not compile").code
}

#[test]
fn file_local_modules_accept_both_body_forms() {
    for (open, close) in [("as", "end"), ("{", "}")] {
        let source = format!(
            "define module foo.bar.baz {open}\n\
               fnc scale(int n, int by): int {{ return n * by; }}\n\
               pub fnc twice(int n): int {{ return scale(n, 2); }}\n{close}\n\
             define module foo {open} pub fnc one(): int {{ return 1; }} {close}\n\
             fnc shadow(int bar): int {{ return bar + foo.one(); }}\n\
             pub fnc main(): int {{ return foo.bar.baz.twice(20) + shadow(1); }}\n");
        runs(&compile(&source).unwrap(), 42);
    }
}

#[test]
fn module_classes_resolve_through_a_dotted_name() {
    let source = "define module geo.shapes {\n\
          define pub class Box as\n\
            pub final int size;\n\
            pub constructor(int size) { self.size = size; }\n\
          end\n\
        }\n\
        pub fnc main(): int { val geo.shapes.Box box = new geo.shapes.Box(42); return box.size; }\n";
    runs(&compile(source).unwrap(), 42);
}

#[test]
fn imported_dotted_modules_link_and_run() {
    let main = "import module foo.bar.baz from \"./baz.atto\";\n\
        import module foo.bar from \"./bar.atto\";\n\
        import module foo from \"./foo.atto\";\n\
        pub fnc main(): int { return foo.bar.baz.twice(10) + foo . bar . four(5) + foo.one() + 1; }\n";
    let files = [("baz.atto", BAZ), ("bar.atto", BAR), ("foo.atto", FOO)];
    runs(&link(main, &files).unwrap(), 42);
    let alias = "import module foo.bar.baz as math from \"./baz.atto\";\n\
        pub fnc main(): int { return math.twice(21); }\n";
    runs(&link(alias, &files[..1]).unwrap(), 42);
}

#[test]
fn private_unknown_and_ambiguous_paths_are_rejected() {
    let files = [("baz.atto", BAZ)];
    let main = |body: &str| format!(
        "import module foo.bar.baz from \"./baz.atto\";\npub fnc main(): int {{ {body} }}\n");
    link(&main("return foo.bar.baz.twice(1);"), &files).unwrap();
    assert_eq!(code(link(&main("return foo.bar.baz.scale(1, 2);"), &files)), "E_PRIVATE");
    for call in ["foo.bar.twice(1)", "bar.baz.twice(1)", "baz.twice(1)"] {
        code(link(&main(&format!("return {call};")), &files));
    }
    assert_eq!(code(link(&main("val int foo = 1; return foo.bar.baz.twice(foo);"), &files)),
        "E_MODULE_PATH_AMBIGUOUS");
    let wrong = "import module foo.bar from \"./baz.atto\";\npub fnc main(): int { return foo.bar.twice(1); }\n";
    assert_eq!(code(link(wrong, &files)), "E_UNBOUND");
    let aliased = "import module foo.bar.baz as math from \"./baz.atto\";\n\
        pub fnc main(): int { return foo.bar.baz.twice(1); }\n";
    code(link(aliased, &files));
}

#[test]
fn malformed_headers_and_mixed_closers_are_rejected() {
    for header in ["foo. as BODY end", ".foo as BODY end", "foo..bar as BODY end",
        "foo.bar { BODY end", "foo.bar as BODY }", "a.b.c.d.e.f.g.h.i as BODY end"] {
        let module = header.replace("BODY", "pub fnc one(): int { return 1; }");
        code(compile(&format!("define module {module}\npub fnc main(): int {{ return 1; }}\n")));
    }
    for name in ["class", "foo.class", "match.foo", "foo.unless.bar"] {
        for (open, close) in [("as", "end"), ("{", "}")] {
            let source = format!("define module {name} {open} pub fnc one(): int {{ return 1; }} {close}\n\
                pub fnc main(): int {{ return 1; }}\n");
            assert_eq!(code(compile(&source)), "E_RESERVED", "{source}");
        }
    }
    runs(&compile("define module foo.sync as pub fnc one(): int { return 1; } end\n\
        pub fnc main(): int { return foo.sync.one(); }\n").unwrap(), 1);
    // namespaced-exports-v1 keeps export targets to one identifier.
    code(compile("define module foo.bar as pub fnc one(): int { return 1; } end\n\
        export pub module foo.bar;\npub fnc main(): int { return 1; }\n"));
}

const PATH: &str = "define module foo.bar { pub fnc one(): int { return 1; } }\n";

#[test]
fn a_name_counts_only_in_its_own_callable() {
    for source in [
        "define class Counter as\n\
           let int count = 40;\n\
           pub plus(mut self)(int foo) -> int { return self.count + foo; }\n\
           pub path(mut self)() -> int { return self.count + foo.bar.one(); }\n\
         end\n\
         pub fnc main(): int { val c = new Counter(); return c.plus(1) + foo.bar.one(); }\n",
        "fnc foo(): int { return 41; }\npub fnc main(): int { return foo() + foo.bar.one(); }\n",
    ] {
        if let Err(error) = compile(&format!("{PATH}{source}")) {
            assert_ne!(error.code, "E_MODULE_PATH_AMBIGUOUS", "{source}");
        }
    }
    let function = "fnc foo(): int { return 41; }\npub fnc main(): int { return foo() + foo.bar.one(); }\n";
    runs(&compile(&format!("{PATH}{function}")).unwrap(), 42);
}

#[test]
fn fields_and_names_shared_with_a_short_module_are_ambiguous() {
    let class = |method: &str| format!("{PATH}define class Counter as\n\
        let int foo = 41;\n{method} {{ return self.foo + foo.bar.one(); }}\nend\n\
        pub fnc main(): int {{ return 1; }}\n");
    for method in ["pub fnc path(mut self): int", "pub path(mut self)() -> int", "path() -> int"] {
        assert_eq!(code(compile(&class(method))), "E_MODULE_PATH_AMBIGUOUS", "{method}");
    }
    let short = "define module foo { pub fnc two(): int { return 2; } }\n";
    let main = |body: &str| format!("{PATH}{short}pub fnc main(): int {{ {body} }}\n");
    runs(&compile(&main("return foo.two() * 20 + foo.bar.one() * 2;")).unwrap(), 42);
    assert_eq!(code(compile(&main("val int foo = 41; return foo + foo.bar.one();"))),
        "E_MODULE_PATH_AMBIGUOUS");
}

#[test]
fn a_plain_module_name_is_free_where_its_path_is_unused() {
    let plain = "define module foo { pub fnc f(): int { return 40; } }\n";
    for body in ["fnc g(int foo): int { return foo.f(); } pub fnc main(): int { return g(1); }",
                 "pub fnc main(): int { const int foo = 1; return foo.f() + foo; }"] {
        assert_eq!(code(compile(&format!("{plain}{body}"))), "E_MODULE_PATH_AMBIGUOUS", "{body}");
    }
    runs(&compile(&format!("{plain}fnc g(int foo): int {{ return foo; }}\n\
        fnc h(): int {{ const int foo = 1; return foo; }}\n\
        pub fnc main(): int {{ return foo.f() + g(1) + h(); }}\n")).unwrap(), 42);
}
