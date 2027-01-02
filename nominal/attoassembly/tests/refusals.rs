//! What AttoAssembly cannot express is refused by name, and never compiled to something else.
use std::path::Path;

fn refusal(name: &str, source: &str) -> String {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name).with_extension("atto");
    std::fs::write(&path, source).expect("write");
    let program = atto_nominal_source::parse_file(&path).unwrap_or_else(|error| panic!("{name}: {error}"));
    match atto_nominal_attoassembly::compile(&program) {
        Ok(_) => panic!("{name} must be refused"),
        Err(error) => error,
    }
}

#[test]
fn unsupported_parts_are_refused_by_name() {
    let main = "pub fnc main(): int { return 0; }\n";
    let actor = |state: &str, message: &str, body: &str, more: &str| {
        format!(
            "define actor A as\n  state {{ {state} }}\n  receive(ActorMail<{message}> mail): void using state.read, state.write {{ {body} }}\n{more}end\n{main}"
        )
    };
    let quiet = "let int n = 0;";
    let deeper = "fnc deeper(int n): int { return deeper(n + 1) + 1; }\n";
    let cases = [
        (
            "recursion",
            deeper.to_string() + &actor(quiet, "int", "val int x = deeper(mail.value); if x > 0 do return; fi", ""),
            "recursion",
        ),
        (
            "recursion_before_a_cleanup",
            "fnc again(int n): int { try { if n == 0 { return 0; } return again(n - 1); } finally { val int x = n + 1; } }\n".to_string()
                + &actor(quiet, "int", "val int x = again(mail.value); if x > 0 do return; fi", ""),
            "recursion",
        ),
        ("text_state", actor("let String s = \"\";", "int", "", ""), "a state field"),
        (
            "text_message",
            actor(quiet, "String", "", ""),
            "a message that is not one int or bool",
        ),
        (
            "enum_with_fields",
            "define enum Shape { Dot, Circle { radius: int } }\n".to_string() + &actor(quiet, "Shape", "", ""),
            "a message that is not one int or bool",
        ),
        (
            "enum_with_an_option",
            "define enum Shape { Dot, Circle { radius: Option<int> } }\n".to_string()
                + &actor(
                    quiet,
                    "int",
                    "val Shape s = Shape.Circle { radius: Some(mail.value) }; do match s over on Dot -> { return; } on _ -> { } end",
                    "",
                ),
            "another kind than int, bool and reference",
        ),
        ("union", actor(quiet, "int | bool", "", ""), "more than one message type"),
        (
            "sequence",
            actor(quiet, "int", "if mail.sequence > 3 do return; fi", ""),
            "mail.sequence",
        ),
        (
            "array",
            actor(quiet, "int", "val Array<int> a = new Array<int>(); a.add(1);", ""),
            "an array",
        ),
        (
            "double",
            actor(quiet, "int", "val double d = 1.5; if d > 2.0 do return; fi", ""),
            "double",
        ),
        ("print", actor(quiet, "int", "stdio.println(1);", ""), "printing or a clock"),
        (
            "computed_error",
            actor(
                quiet,
                "int",
                "try { if mail.value > 1 do throw! new Error(to_string(mail.value)); fi } catch (e) { return; }",
                "",
            ),
            "an error that is not made of constants",
        ),
        (
            "error_message",
            actor(
                quiet,
                "int",
                "try { if mail.value > 1 do throw! new Error(\"x\"); fi } catch (e) { if e.code == 7 do return; fi }",
                "",
            ),
            "a field of an error",
        ),
        (
            "text_option",
            "fnc name(int n): Option<String> { if n > 1 { return Some(to_string(n)); } return None; }\n".to_string()
                + &actor(quiet, "int", "if name(mail.value).is_some() do return; fi", ""),
            "a string",
        ),
        (
            "error_of_a_result",
            "fnc next(int n): int { return n + 1; }\n".to_string()
                + &actor(
                    quiet,
                    "int",
                    "let Result<int, Error> r = trap! next(mail.value); do match r over on Ok(v) -> { } on Err(e) -> { if e.code == 7 { return; } } end",
                    "",
                ),
            "a field of an error",
        ),
        ("end", actor(quiet, "int", "", "  tear_down(): void { }\n"), "tear_down"),
        (
            "start",
            actor(
                quiet,
                "int",
                "",
                "  on_start(): void using state.write { self.handle_state(critical-write |s| -> { s.n += 1; }); }\n",
            ),
            "init or on_start",
        ),
        ("none", main.to_string(), "declares no actor"),
    ];
    for (name, source, expected) in cases {
        let error = refusal(name, &source);
        assert!(
            error.starts_with("E_NOMINAL_ATTOASSEMBLY_") && error.contains(expected),
            "{name}: {error}"
        );
    }
}

/// The checker's own numbers of values and steps are not limits of the format, so the compiler has to count.
#[test]
fn programs_that_are_too_large_are_refused() {
    let actor = |helpers: &str, body: &str| {
        format!(
            "{helpers}define actor A as\n  state {{ let int n = 0; }}\n  receive(ActorMail<int> mail): void using state.write {{\n{body}  }}\nend\npub fnc main(): int {{ return 0; }}\n"
        )
    };
    let store = |value: &str| format!("    self.handle_state(critical-write |s| -> {{ set s.n <- {value}; }});\n");
    // Each variable is used after all of them have a value.
    let declared: String = (0..20)
        .map(|at| format!("    val int v{at} = mail.value * {at} + {at};\n"))
        .collect();
    let sum = (0..20).map(|at| format!("v{at}")).collect::<Vec<_>>().join(" + ");
    let error = refusal("values", &actor("", &(declared + &store(&sum))));
    assert!(error.contains("keeps at the same time"), "{error}");
    // Every function calls the one before it four times.
    let mut helpers = "fnc f0(int n): int { return n + 1; }\n".to_string();
    for at in 1..8 {
        let before = at - 1;
        helpers += &format!("fnc f{at}(int n): int {{ return f{before}(f{before}(f{before}(f{before}(n)))); }}\n");
    }
    let error = refusal("steps", &actor(&helpers, &store("f7(mail.value)")));
    assert!(error.contains("steps of one function"), "{error}");
}
