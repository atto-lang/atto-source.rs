//! Interfaces as loans in the frontend copied from atto-source.cranelift. Its
//! tests/nominal_interfaces.rs has the full set and runs the programs; these
//! cases check that the copy LLVM code is generated from has the same rules.
use atto_nominal_source::parse;

const SOURCES: &str = "
define interface Source as left(): int; next(mut self)(): int; end
define interface Named as id(): int; end
define interface Both extends Source, Named as end
define interface Out<T> as send(mut self)(T value): Result<bool, int>; end
define class Up implements Source, Out<int> as
  let mut int n = 0;
  pub left(): int { return 9 - self.n; }
  pub next(mut self)(): int { self.n = self.n + 1; return self.n; }
  pub send(mut self)(int value): Result<bool, int> { self.n = value; return Ok(true); }
end
define class Down implements Both as
  let mut int n = 100;
  pub left(): int { return self.n; }
  pub next(mut self)(): int { self.n = self.n - 1; return self.n; }
  pub id(): int { return 7; }
end
define class Other as pub let int q = 1; end
fnc peek(Source s): int { return s.left(); }
fnc pull(mut Source s): int { return s.next(); }
fnc both(mut Both b): int { return pull(borrow! b) + peek(b) + b.id(); }
fnc push<T>(mut Out<T> out, T value): bool {
  match out.send(value) over on Ok(sent) -> { return sent; } on Err(code) -> { return false; } end
}
";

fn check(body: &str) -> Result<(), String> {
    let source = format!("{SOURCES} pub fnc main(): int {{ {body} }}");
    parse(&source, &[])
        .map(drop)
        .map_err(|error| error.to_string())
}

#[test]
fn objects_are_lent_as_the_interfaces_they_implement() {
    for body in [
        "val up = new Up(); return pull(borrow! up) + peek(up);",
        "val down = new Down(); return both(borrow! down);",
        "val up = new Up(); if push<int>(borrow! up, 4) do return 1; fi return 0;",
        "val Source s = new Up(); s.next(); return peek(s);",
    ] {
        check(body).unwrap_or_else(|error| panic!("{body}\n{error}"));
    }
}

#[test]
fn a_loan_as_an_interface_is_still_a_loan() {
    for (body, expected) in [
        (
            "val o = new Other(); return pull(borrow! o);",
            "does not implement",
        ),
        (
            "val up = new Up(); return both(borrow! up);",
            "does not implement",
        ),
        (
            "val up = new Up(); return pull(up);",
            "E_BORROW_MUT_REQUIRED",
        ),
        (
            "val up = new Up(); val view = borrow! up; return pull(borrow! view);",
            "readonly loan",
        ),
    ] {
        let found = check(body).expect_err(body);
        assert!(found.contains(expected), "{body}: {found}");
    }
}
