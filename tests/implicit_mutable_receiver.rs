//! atto-spec decisions/2026-12-31-method-receivers-and-field-writes.md:
//! `self` is implicit, and the body decides whether a method changes the object.
use atto_compiler::compile;

fn code(source: &str) -> &'static str {
    match compile(source) {
        Ok(_) => "ok",
        Err(error) => error.code,
    }
}

const COUNTER: &str = r#"
define class Counter as
  let int count = 0;
  add HEADER: int { self.count = self.count + n; return self.count; }
  pub twice(int n): int { self.add(n); return self.add(n); }
  pub read(): int { return self.count; }
end
"#;
const OWNER: &str = if cfg!(feature = "local-owner-permissions") { "val mut" } else { "let" };
/// The binding that may not change its object. The feature refuses a plain `let` too.
const READONLY: &str = if cfg!(feature = "local-owner-permissions") { "let" } else { "const" };

fn main(body: &str) -> String {
    format!("pub fnc main(): int {{ {} }}", body.replace("let c", &format!("{OWNER} c")))
}

#[test]
fn every_receiver_form_compiles_to_the_same_guest() {
    let program = |header: &str, name: &str| {
        let class = COUNTER.replace("HEADER", header).replacen("add", "pub add", 1);
        let class = if name == "self" { class } else {
            class.replace("{ self.count = self.count + n; return self.count; }",
                &format!("{{ {name}.count = {name}.count + n; return {name}.count; }}"))
        };
        compile(&(class + &main("let c = new Counter(); c.add(3); return c.twice(4);")))
            .unwrap_or_else(|error| panic!("{header}: {error}"))
    };
    let implicit = program("(int n)", "self");
    for (header, name) in [("(mut self)(int n)", "self"), ("(mut self, int n)", "self"), ("(mut this)(int n)", "this")] {
        assert_eq!(program(header, name), implicit, "{header}");
    }
}

#[test]
fn a_changing_method_needs_a_writable_owner() {
    let class = COUNTER.replace("HEADER", "(int n)");
    let readonly = |call: &str| format!("pub fnc main(): int {{ {READONLY} c = new Counter(); return {call}; }}");
    assert_eq!(code(&(class.clone() + &readonly("c.twice(1)"))), "E_OWNERSHIP");
    assert_eq!(code(&(class.clone() + &readonly("c.read()"))), "ok");
    let loan = main("let c = new Counter(); val loan = borrow! c; val x = c.twice(1); return x + loan.read();");
    assert_eq!(code(&(class + &loan)), "E_BORROW");
}

#[test]
fn a_written_readonly_receiver_is_a_checked_promise() {
    for (header, receiver) in [("(self)(int n)", "self"), ("(self, int n)", "self"), ("(this)(int n)", "this")] {
        let class = COUNTER.replace("HEADER", header)
            .replace("self.count = self.count + n; return self.count;",
                &format!("{receiver}.count = {receiver}.count + n; return {receiver}.count;"));
        assert_eq!(code(&(class + &main("return 0;"))), "E_OWNERSHIP", "{header}");
    }
    let through_a_call = COUNTER.replace("HEADER", "(int n)").replace("pub read()", "pub read(self)()")
        .replace("{ return self.count; }", "{ return self.add(1); }");
    assert_eq!(code(&(through_a_call + &main("return 0;"))), "E_OWNERSHIP");
}

#[test]
fn only_let_fields_are_writable() {
    for (field, want) in [("let int f = 1;", "ok"), ("int f = 1;", "E_OWNERSHIP"), ("val int f = 1;", "E_IMMUTABLE"),
        ("final int f = 1;", "E_IMMUTABLE"), ("const int f = 1;", "E_IMMUTABLE"),
        ("let string f = \"a\";", "E_UNSUPPORTED_TYPE")] {
        let value = if field.contains("string") { "\"b\"" } else { "2" };
        let source = format!("define class C as {field} pub set_it(): void {{ self.f = {value}; return; }} end ")
            + &main("return 0;");
        assert_eq!(code(&source), want, "{field}");
    }
}

#[test]
fn a_changing_class_may_hold_text_and_enums() {
    let source = r#"
define enum Phase as
  Idle
  Busy
end
define class Job as
  final string name;
  let Phase phase = Phase.Idle;
  constructor(string name) { self.name = name; }
  pub start(string by): string { self.phase = Phase.Busy; return self.name + " by " + by; }
  pub busy(): bool { return self.phase eq Phase.Busy; }
end
"#.to_owned() + &main("let c = new Job(\"scan\"); stdio.println(c.start(\"Ana\")); if c.busy() do return 1; fi return 0;");
    assert_eq!(code(&source), "ok");
}

#[test]
fn an_object_cannot_be_passed_to_its_own_changing_method() {
    let source = r#"
define class Box as
  pub let int n = 1;
  pub absorb(Box other): void { self.n = self.n + other.n; return; }
end
"#.to_owned() + &main("let c = new Box(); return c.n;");
    assert_eq!(code(&source), "E_UNSUPPORTED_TYPE");
}

#[test]
fn receivers_are_written_once_and_never_overload() {
    let class = |methods: &str| format!("define class C as let int f = 0; {methods} end ") + &main("return 0;");
    for twice in ["(mut self)(mut self)", "(mut this)(mut self)", "(self)(self, int n)", "(mut self)(self)"] {
        assert_eq!(code(&class(&format!("x{twice}: int {{ return 1; }}"))), "E_DUPLICATE_RECEIVER", "{twice}");
    }
    for form in ["(int n)", "(mut self)(int n)", "(mut self, int n)", "(mut this)(int n)"] {
        let pair = format!("x(int n): int {{ return n; }} x{form}: int {{ return n; }}");
        assert_eq!(code(&class(&pair)), "E_DUPLICATE", "{form}");
        let overload = format!("x(): int {{ return 1; }} x{form}: int {{ return n; }}");
        assert_eq!(code(&class(&overload)), "ok", "{form}");
    }
    assert_eq!(code(&class("x(mut this)(): int { return self.f; }")), "E_UNBOUND");
}

#[test]
fn interfaces_and_implementations_agree_on_the_receiver() {
    let write = "self.n = 2; return self.n;";
    let contract = |required: &str, written: &str, body: &str| code(&(format!(r#"
define interface Hits as hit{required}: int; end
define class Real implements Hits as
  let int n = 0;
  pub hit{written}: int {{ {body} }}
end
"#) + &main("return 0;")));
    for required in ["(mut self)()", "(mut self)", "(mut this)()"] {
        assert_eq!(contract(required, "()", write), "ok", "{required}");
        assert_eq!(contract(required, "(mut self)()", "return 1;"), "ok", "{required}");
        assert_eq!(contract(required, "()", "return 1;"), "E_INTERFACE", "{required}");
    }
    for required in ["()", "(self)()", "(self)"] {
        assert_eq!(contract(required, "()", "return 1;"), "ok", "{required}");
        assert_eq!(contract(required, "(self)", "return 1;"), "ok", "{required}");
        assert_eq!(contract(required, "()", write), "E_INTERFACE", "{required}");
    }
}

#[test]
fn an_override_keeps_the_promise_of_a_readonly_base_method() {
    let family = |base: &str, body: &str| code(&(format!(r#"
define class Base as pub hit{base}: int {{ return 1; }} end
define class Child extends Base as
  let int n = 0;
  pub override hit(): int {{ {body} }}
end
"#) + &main("return 0;")));
    let write = "self.n = 2; return self.n;";
    assert_eq!(family("()", write), "ok");
    assert_eq!(family("(self)()", "return 2;"), "ok");
    assert_eq!(family("(self)()", write), "E_OWNERSHIP");
}

#[test]
fn set_writes_a_field_like_a_plain_assignment() {
    let program = |write: &str, receiver: &str, binding: &str| format!(r#"
define class Counter as
  let int count = 9;
  pub hit{receiver}: int {{ {write} return self.count; }}
end
pub fnc main(): int {{ {binding} c = new Counter(); return c.hit(); }}"#);
    for (set, plain) in [("set self.count <- 4;", "self.count = 4;"), ("set self.count = 4;", "self.count = 4;"),
        ("set self.count += 2;", "self.count = self.count + 2;"), ("set self.count -= 2;", "self.count = self.count - 2;"),
        ("set self.count *= 2;", "self.count = self.count * 2;"), ("set self.count++;", "self.count = self.count + 1;"),
        ("set self.count--;", "self.count = self.count - 1;"),
        ("self.count += 2;", "self.count = self.count + 2;"), ("self.count -= 2;", "self.count = self.count - 2;"),
        ("self.count *= 2;", "self.count = self.count * 2;"), ("self.count -= 1 + 3 * 2;", "self.count = self.count - (1 + 3 * 2);")] {
        assert_eq!(compile(&program(set, "()", OWNER)).unwrap_or_else(|e| panic!("{set}: {e}")),
            compile(&program(plain, "()", OWNER)).unwrap(), "{set}");
        assert_eq!(code(&program(set, "()", READONLY)), "E_OWNERSHIP", "{set}");
        assert_eq!(code(&program(set, "(self)()", OWNER)), "E_OWNERSHIP", "{set}");
    }
    assert_eq!(code(&program("set self <- 4;", "()", OWNER)), "E_RESERVED");
    let unmarked = program("set self.count <- 4;", "()", OWNER).replace("let int count", "int count");
    assert_eq!(code(&unmarked), "E_OWNERSHIP");
}

#[test]
fn a_compound_write_is_the_operation_and_the_write() {
    for (short, long) in [("x -= 2;", "set x <- x - 2;"), ("x *= 3;", "set x <- x * 3;"), ("x -= y * 2;", "set x <- x - y * 2;"),
        ("a[1] -= 2;", "a[1] = a[1] - 2;"), ("a[y] *= 3;", "a[y] = a[y] * 3;")] {
        let program = |write: &str| main(&format!("let int x = 7; val int y = 1; let mut a = [4, 5, 6]; {write} return x + a[1] + y;"));
        assert_eq!(compile(&program(short)).unwrap_or_else(|e| panic!("{short}: {e}")), compile(&program(long)).unwrap(), "{short}");
    }
    for (write, expected) in [("y -= 1;", "E_IMMUTABLE"), ("x - = 1;", "E_SYNTAX"), ("x + 1 -= 1;", "E_ASSIGN_TARGET"), ("x -= true;", "E_TYPE")] {
        assert_eq!(code(&main(&format!("let int x = 7; val int y = 1; {write} return x + y;"))), expected, "{write}");
    }
}

#[test]
fn a_mutable_method_written_first_in_a_class_needs_no_special_shape() {
    let source = r#"
define class Cell as
  let int f = 1;
  pub put(mut self)(int a): void { self.f = a; }
  pub get(): int { return self.f; }
end
"#.to_owned() + &main("let c = new Cell(); c.put(7); return c.get();");
    assert_eq!(code(&source), "ok");
}

#[test]
fn array_compound_assignment_needs_referent_access() {
    for binding in ["val", "let mut", "const mut", "let", "const"] {
        let source = main(&format!("{binding} a = [4, 5, 6]; a[1] -= 2; return a[1];"));
        let result = compile(&source);
        let legacy = binding == "let" && !cfg!(feature = "local-owner-permissions");
        if matches!(binding, "val" | "let mut" | "const mut") || legacy {
            result.unwrap_or_else(|e| panic!("{binding}: {e}"));
        } else {
            let error = result.unwrap_err();
            assert_eq!(error.code, "E_OWNERSHIP", "{binding}");
            assert!(error.message.contains("let mut or val"), "{}", error.message);
        }
    }
}

/// atto-spec language/implicit-argument-borrow-v1.md, resolution step 2: the
/// receiver is lent before the arguments are evaluated, until the call starts.
#[test]
fn an_argument_cannot_read_the_object_that_the_method_changes() {
    let class = COUNTER.replace("HEADER", "(int n)").replace("  let int count", "  pub let int count")
        .replace("  add ", "  pub add ")
        .replace("end\n", "  pub own_field(): int { return self.add(self.count); }\n  \
            pub own_method(): int { return self.add(self.read()); }\n  \
            pub same(int n): int { return n; }\n  \
            pub reads(): int { return self.same(self.count) + self.same(self.read()); }\nend\n");
    let without = |method: &str| class.lines().filter(|line| !line.contains(method)).collect::<Vec<_>>().join("\n") + "\n";
    let good = without("own_");
    let look = "pub fnc look(Counter c): int { return c.read(); }\n";
    let checked = |body: &str| code(&format!("{good}\n{look}{}", main(body)));
    assert_eq!(code(&(without("own_method") + &main("return 0;"))), "E_BORROW", "self.add(self.count)");
    assert_eq!(code(&(without("own_field") + &main("return 0;"))), "E_BORROW", "self.add(self.read())");
    for (argument, want) in [
        ("c.count", "E_BORROW"), ("c.read()", "E_BORROW"), ("look(borrow! c)", "E_BORROW"), ("c.add(1)", "E_BORROW"),
        ("1 + c.count", "E_BORROW"), ("d.count", "ok"), ("d.read()", "ok"), ("d.add(1)", "ok"), ("look(borrow! d)", "ok"),
    ] {
        let body = format!("let c = new Counter(); {OWNER} d = new Counter(); return c.add({argument});");
        assert_eq!(checked(&body), want, "c.add({argument})");
    }
    // Read first, and the loan ends with the call.
    assert_eq!(checked("let c = new Counter(); const n = c.count; c.add(n); return c.add(c.same(1) - 1);"), "E_BORROW");
    assert_eq!(checked("let c = new Counter(); const n = c.count; c.add(n); return c.same(c.count) + c.count;"), "ok");
}
