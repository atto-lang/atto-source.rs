//! A variable may have the name of an imported file: `let mut counter = new Counter();`.
use atto_compiler::linker::{compile_linked, LinkUnit};

const COUNTER: &str = "use namespace net.counter;
define pub class Counter as pub let int n = 1; pub add(mut self, int by): int { self.n = self.n + by; return self.n; } end
pub fnc start(): int { return 1; }";

fn compile(main: &str) -> Result<Vec<u8>, atto_compiler::Diagnostic> {
    let unit = |path, source| LinkUnit { path, package: "demo@1.0.0", source };
    compile_linked("src/main.atto", &[unit("src/main.atto", main), unit("src/net/counter.atto", COUNTER)])
}

#[test]
fn a_variable_or_parameter_may_be_named_like_the_file() {
    for body in [
        "pub fnc main(): int { let mut counter = new Counter(); return counter.add(2); }",
        "pub fnc main(): int { val Counter counter = new Counter(); return counter.add(2); }",
        "fnc go(mut Counter counter): int { return counter.add(2); } pub fnc main(): int { let mut c = new Counter(); return go(borrow! mut c); }",
    ] {
        compile(&format!("import class Counter from \"./net/counter.atto\"; {body}")).unwrap_or_else(|d| panic!("{body}: {d}"));
    }
}

#[test]
fn a_file_still_has_to_be_imported_under_the_name_that_is_used() {
    let d = compile("import class Counter from \"./net/counter.atto\"; pub fnc main(): int { let c = new Counter(); return counter.start(); }").unwrap_err();
    assert_eq!(d.code, "E_VISIBILITY", "{d}");
}
