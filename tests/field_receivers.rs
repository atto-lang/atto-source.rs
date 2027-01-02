//! Methods declared outside their class that read or write its fields:
//! atto-spec decisions/2026-12-31-method-receivers-and-field-writes.md.
use atto_compiler::compile;

const ADD: &str = "add(int by): int { self.count = self.count + by; return self.count; }";

fn program(receiver: &str, method: &str, main: &str) -> String {
    format!("define class Counter as let int count = 2; end
        pub mtd ({receiver}) {method}
        pub fnc main(): int {{ {main} }}")
}
fn code(source: &str) -> String {
    compile(source).map_or_else(|error| error.code.to_string(), |_| "ok".to_string())
}

#[test]
fn every_writing_receiver_compiles_to_the_same_guest() {
    let main = "val c = new Counter(); return c.add(40);";
    let guest = compile(&program("mut self: Counter", ADD, main)).unwrap();
    for receiver in ["mut Counter self", "Counter", "Counter _"] {
        assert_eq!(compile(&program(receiver, ADD, main)).unwrap(), guest, "{receiver}");
    }
    let arrow = ADD.replace("self.count = self.count + by", "set self.count <- self.count + by");
    assert_eq!(compile(&program("mut Counter self", &arrow, main)).unwrap(), guest);
}

#[test]
fn a_receiver_written_without_mut_is_a_checked_promise() {
    let main = "val c = new Counter(); return c.add(40);";
    for receiver in ["self: Counter", "Counter self"] {
        for method in [ADD.to_string(),
            ADD.replace("self.count = self.count + by", "set self.count <- self.count + by")] {
            assert_eq!(code(&program(receiver, &method, main)), "E_OWNERSHIP", "{receiver}: {method}");
        }
        // Through another method that changes the object.
        let indirect = program(receiver, "via(int by): int { return self.add(by); }",
            "val c = new Counter(); return c.via(40);") + &format!(" pub mtd (Counter) {ADD}");
        assert_eq!(code(&indirect), "E_OWNERSHIP", "{receiver}");
        assert_eq!(code(&program(receiver, "read(): int { return self.count; }",
            "const c = new Counter(); return c.read();")), "ok", "{receiver}");
    }
}

#[test]
fn const_and_plain_let_objects_refuse_a_writing_method() {
    for receiver in ["mut self: Counter", "mut Counter self", "Counter"] {
        for binding in ["val", "val mut", "const mut", "let mut"] {
            let source = program(receiver, ADD, &format!("{binding} c = new Counter(); return c.add(40);"));
            assert_eq!(code(&source), "ok", "{binding} with ({receiver})");
        }
        for binding in ["const", "let"] {
            assert_eq!(code(&program(receiver, ADD, &format!("{binding} c = new Counter(); return c.add(40);"))),
                "E_IMMUTABLE", "{binding} with ({receiver})");
        }
    }
}

#[test]
fn const_and_plain_let_objects_cannot_be_lent_for_writing() {
    let source = |binding: &str, lend: &str| format!("define class Counter as
          pub let int count = 2;
          pub {ADD}
        end
        fnc bump(mut Counter c): int {{ return c.add(40); }}
        pub fnc main(): int {{ {binding} c = new Counter(); {lend} }}");
    for lend in ["return bump(borrow! c);", "val w = borrow! mut c; return w.add(40);"] {
        for binding in ["val", "let mut"] { assert_eq!(code(&source(binding, lend)), "ok", "{binding}: {lend}"); }
        for binding in ["const", "let"] { assert_eq!(code(&source(binding, lend)), "E_IMMUTABLE", "{binding}: {lend}"); }
    }
}

#[test]
fn a_mut_receiver_needs_no_fields_but_does_need_self() {
    let source = |receiver: &str| format!("define class Empty as end
        pub mtd ({receiver}) add(int a, b: int): int {{ return a + b; }}
        pub fnc main(): int {{ val e = new Empty(); return e.add(2, 40); }}");
    for receiver in ["mut self: Empty", "mut Empty self"] {
        assert_eq!(code(&source(receiver)), "ok", "{receiver}");
    }
    for receiver in ["mut Empty", "mut Empty _"] {
        assert_eq!(code(&source(receiver)), "E_SYNTAX", "{receiver}");
    }
}

#[test]
fn val_does_not_replace_ownership_checks() {
    for (main, expected) in [
        ("val c = new Counter(); val l = borrow! c; val x = c.add(1); return x + l.count;", "E_BORROW"),
        ("val c = new Counter(); val d = take! c; return c.add(1);", "E_MOVED"),
        ("val c = new Counter(); c = new Counter(); return c.add(1);", "E_IMMUTABLE"),
    ] {
        let source = program("mut self: Counter", ADD, main).replace("let int count", "pub let int count");
        assert_eq!(code(&source), expected, "{main}");
    }
}
