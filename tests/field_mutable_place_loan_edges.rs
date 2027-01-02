//! Edge cases for mutable field loans after porting them to the current checker.
use atto_compiler::compile;

const PERSON: &str = "define class Person as\n pub let int age = 30;\n pub let int size = 1;\n pub get(): int { return self.age; }\nend\nfnc id(int x): int { return x; }\n";

fn code(body: &str) -> &'static str {
    match compile(&format!("{PERSON}pub fnc main(): int {{\n let mut person = new Person();\n{body}\n}}")) {
        Ok(_) => "ok",
        Err(d) => d.code,
    }
}

#[test]
fn live_field_loans_allow_loops_calls_and_sibling_reads() {
    for body in [
        "let a = borrow! mut person.age;\n while a < 42 { set a <- a + 1; }\n return person.age;",
        "let a = borrow! mut person.age;\n a += 12;\n return id(a);",
        "let a = borrow! mut person.age;\n if person.size eq 1 { set a <- 42; }\n return a;",
        "let a = borrow! mut person.age;\n set a <- 42;\n return person.get();",
    ] {
        assert_eq!(code(body), "ok", "{body}");
    }
}

#[test]
fn the_owner_cannot_be_used_whole_while_a_field_is_loaned() {
    for body in [
        "let a = borrow! mut person.age;\n val n = person.get();\n set a <- 42;\n return n;",
        "let a = borrow! mut person.age;\n val other = borrow! person;\n set a <- 42;\n return other.age;",
        "let a = borrow! mut person.age;\n set person <- new Person();\n set a <- 42;\n return a;",
        "let a = borrow! mut person.age;\n val b = borrow! mut a;\n set a <- 42;\n return a;",
        "let a = borrow! mut person.age;\n drop! a;\n return person.age;",
    ] {
        assert_eq!(code(body), "E_BORROW", "{body}");
    }
    assert_eq!(code("let a = borrow! mut person.age;\n set a <- true;\n return a;"), "E_TYPE");
}
