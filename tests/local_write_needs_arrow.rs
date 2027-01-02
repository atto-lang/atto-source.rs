//! A variable gets a new value with `set name <- value` only.
use atto_compiler::compile;

fn program(body: &str) -> String {
    format!(
        "define class Account as pub let int value = 0; end\n\
         pub fnc main(): int {{ let int x = 1; let mut Array<int> a = [1, 2]; let mut b = new Account(); {body} return x; }}"
    )
}

#[test]
fn the_old_forms_are_refused_in_every_position() {
    for body in [
        "x = 2;",
        "set x = 2;",
        "if x eq 1 then x = 2; fi",
        "while x < 3 do x = x + 1; done",
        "for (let int i = 0; i < 3; i = i + 1) { set x <- i; }",
        "for (let int i = 0; i < 3; set i = i + 1) { set x <- i; }",
        "defer x = 2;",
    ] {
        let error = compile(&program(body)).expect_err(body);
        assert_eq!(error.code, "E_ASSIGN_NEEDS_ARROW", "{body}: {error}");
        assert!(error.to_string().contains("` to give a variable a new value"), "{error}");
    }
}

#[test]
fn the_arrow_fields_elements_and_steps_still_work() {
    for body in [
        "set x <- 2;",
        "x += 1;",
        "a[0] = 5;",
        "b.value = 5;",
        "for (let int i = 0; i < 3; set i <- i + 1) { set x <- i; }",
    ] {
        compile(&program(body)).unwrap_or_else(|e| panic!("{body}: {e}"));
    }
}
