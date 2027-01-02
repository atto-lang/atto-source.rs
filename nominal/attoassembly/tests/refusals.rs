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
    let sink = "define actor Sink as\n  receive(ActorMail<int> mail): void { }\nend\n";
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
        (
            "a_double_as_text",
            actor(quiet, "int", "val String s = to_string(1.5); if s == \"\" do return; fi", ""),
            "a double",
        ),
        (
            "a_reference_or_a_number",
            format!("{sink}define class Either as\n  pub val Result<ActorRef<Sink>, int> e;\nend\n") + &actor(quiet, "Either", "", ""),
            "a reference to an actor in the place of something else",
        ),
        (
            "a_list",
            "define class Node as\n  pub val int n;\n  pub val Option<Node> next;\nend\n".to_string()
                + &actor(
                    quiet,
                    "int",
                    "val Node a = new Node(1, None); if a.n > mail.value do return; fi",
                    "",
                ),
            "a class that holds itself",
        ),
        (
            "a_reference_that_changes",
            format!("{sink}{main}").replace(main, "")
                + &actor(
                    quiet,
                    "int",
                    "let ActorRef<Sink> to = spawn Sink(); for (let int i = 0; i < 3; i++) { if i == mail.value { set to <- spawn Sink(); } } to.send(1);",
                    "",
                ),
            "a variable reference to an actor",
        ),
        (
            "a_reference_that_goes_round",
            format!(
                "{sink}fnc again(int n, ActorRef<Sink> to): int {{ if n == 0 do return 0; fi val next = spawn Sink(); to.send(n); return again(n - 1, next); }}\n"
            ) + &actor(
                quiet,
                "int",
                "val int x = again(mail.value, spawn Sink()); if x > 0 do return; fi",
                "",
            ),
            "a variable reference to an actor",
        ),
        (
            "a_reference_from_a_function",
            format!("{sink}define class Box as\n  pub val ActorRef<Sink> to;\nend\nfnc made(): Box {{ return new Box(spawn Sink()); }}\n")
                + &actor(quiet, "int", "val Box b = made(); b.to.send(mail.value);", ""),
            "a function that returns a reference to an actor",
        ),
        (
            "a_reference_or_a_number_in_the_state",
            format!("{sink}define enum To {{ Count {{ n: int }}, One {{ to: ActorRef<Sink> }} }}\n")
                + &actor("let To to = To.Count { n: 1 };", "int", "", ""),
            "a state field that holds a reference in some cases and a number in others",
        ),
        (
            "many_references",
            sink.to_string()
                + &actor(
                    "let Option<ActorRef<Sink>> to = None;",
                    "int",
                    &(0..15)
                        .map(|at| format!("val a{at} = spawn Sink(); a{at}.send(1); "))
                        .collect::<String>(),
                    "",
                ),
            "places that start, receive or keep an actor: 16, and AttoAssembly allows 15",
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
            "an enum that holds an object or array",
        ),
        ("union", actor(quiet, "int | bool", "", ""), "more than one message type"),
        (
            "sequence",
            actor(quiet, "int", "if mail.sequence > 3 do return; fi", ""),
            "mail.sequence",
        ),
        (
            "array_of_arrays_in_a_message",
            "define class Big as pub val Array<Array<int>> all; end\n".to_string() + &actor(quiet, "Big", "", ""),
            "a message with an array of values that hold Array",
        ),
        (
            "array_of_arrays_of_doubles",
            actor(
                quiet,
                "int",
                "val Array<Array<double>> a = []; if a.size > mail.value do return; fi",
                "",
            ),
            "an array of values that hold double",
        ),
        (
            "array_of_doubles_in_a_message",
            "define class Big as pub val Array<double> all; end\n".to_string() + &actor(quiet, "Big", "", ""),
            "a message with an array of values that hold double",
        ),
        (
            "array_of_doubles_in_the_state",
            actor("let Array<double> a = [];", "int", "", ""),
            "a state field that holds Array",
        ),
        (
            "double",
            actor(quiet, "int", "val double d = 1.5; if d > 2.0 do return; fi", ""),
            "double",
        ),
        ("print", actor(quiet, "int", "stdio.println(1);", ""), "printing or a clock"),
        ("end", actor(quiet, "int", "", "  tear_down(): void { }\n"), "tear_down"),
        (
            "durable",
            actor(quiet, "int", "", "").replace("define actor", "define durable actor"),
            "a durable actor",
        ),
        (
            "a_protocol_actor",
            "define protocol Counting as\n  initial Idle\n  state Idle as on Start -> Done replies bool end\n  terminal state Done\nend\ndefine class Start implements UnaryRequest<bool> as pub val int base; end\ndefine actor A implements Counting as\n  state { let int n = 0; }\n  receive(ActorMail<Start> mail): void { mail.respond_with(true).unwrap(); }\nend\npub fnc main(): int { return 0; }\n".into(),
            "a protocol actor",
        ),
        ("output", actor(quiet, "int", "self.send(mail.value);", ""), "self.send"),
        (
            "an_array_taken_out_of_the_state",
            include_str!("actors/begins.atto").replace("s.all.add(s.total);", "let Array<int> a = take! s.all; set s.all <- take! a;"),
            "an array that leaves the state",
        ),
        (
            "a_tuple",
            actor(quiet, "int", "val (int, bool) t = (mail.value, mail.value > 3); if t[1] do return; fi", ""),
            "a tuple",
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

/// An actor with this receiver behind other declarations, and a change of its state.
fn actor(helpers: &str, body: &str) -> String {
    format!(
        "{helpers}define actor A as\n  state {{ let int n = 0; }}\n  receive(ActorMail<int> mail): void using state.write {{\n{body}  }}\nend\npub fnc main(): int {{ return 0; }}\n"
    )
}
/// Functions `f0` and up. Each calls the one before it four times.
fn quadrupling(count: usize) -> String {
    let more = (1..count).map(|at| format!("fnc f{at}(int n): int {{ return f{0}(f{0}(f{0}(f{0}(n)))); }}\n", at - 1));
    "fnc f0(int n): int { return n + 1; }\n".to_string() + &more.collect::<String>()
}
fn store(value: &str) -> String {
    format!("    self.handle_state(critical-write |s| -> {{ set s.n <- {value}; }});\n")
}

/// The checker's own numbers of values and steps are not limits of the format, so the compiler has to count.
#[test]
fn programs_that_are_too_large_are_refused() {
    // Each variable is used after all of them have a value.
    let declared: String = (0..70)
        .map(|at| format!("    val int v{at} = mail.value * {at} + {at};\n"))
        .collect();
    let names: Vec<String> = (0..70).map(|at| format!("v{at}")).collect();
    let sums: String = names.chunks(10).map(|names| store(&names.join(" + "))).collect();
    let error = refusal("values", &actor("", &(declared + &sums)));
    assert!(error.contains("keeps at the same time"), "{error}");
    // Sixteen words is the most, and a message that takes more is refused also where it is sent.
    let fields: String = (0..9).map(|at| format!("  pub val int f{at};\n")).collect();
    let values = ["1"; 9].join(", ");
    let wide = format!(
        "define class Half as\n{fields}end\ndefine class Wide as\n  pub val Half one;\n  pub val Half two;\nend\ndefine actor B as\n  receive(ActorMail<Wide> mail): void {{ }}\nend\n"
    );
    let error = refusal(
        "words",
        &actor(
            &wide,
            &format!("    val b = spawn B();\n    b.send(new Wide(new Half({values}), new Half({values})));\n"),
        ),
    );
    assert!(error.contains("values in a message: 18, and AttoAssembly allows 16"), "{error}");
    let spawns: String = (0..16)
        .map(|at| format!("    val b{at} = spawn B();\n    b{at}.send(1);\n"))
        .collect();
    let taker = "define actor B as\n  receive(ActorMail<int> mail): void { }\nend\n";
    let error = refusal("slots", &actor(taker, &spawns));
    assert!(error.contains("places that start, receive or keep an actor: 16"), "{error}");
    let helpers = quadrupling(8);
    let error = refusal("steps", &actor(&helpers, &store("f7(mail.value)")));
    assert!(error.contains("steps of one function with"), "{error}");
}

/// What is slow to compile has a limit of its own, and so has everything that a tenant brings.
#[test]
fn a_tenant_may_not_keep_a_compiler_busy() {
    let taker = "define actor B as\n  receive(ActorMail<int> mail): void { }\nend\n";
    // A block may not have as many statements as that.
    let sends = |n: usize| {
        let block = format!("    if (mail.value > 0) {{{}}}\n", " b.send(1);".repeat(100));
        format!(
            "    val string s = \"${{mail.value}}\";\n    val b = spawn B();\n{}",
            block.repeat(n)
        )
    };
    let error = refusal("sends", &actor(taker, &sends(11)));
    assert!(error.contains("steps of one function that send to actors"), "{error}");

    let many = |n: usize, body: &str| -> String {
        (0..n)
            .map(|at| format!("define actor M{at} as\n  receive(ActorMail<int> mail): void {{\n{body}  }}\nend\n"))
            .collect()
    };
    let error = refusal("actors", &actor(&many(64, ""), ""));
    assert!(error.contains("actors: 65, and AttoAssembly allows 64"), "{error}");
    let large = "    val string s = \"${mail.value}\";\n    val int n = f5(mail.value);\n";
    let error = refusal("tenant", &actor(&(quadrupling(6) + &many(60, large)), ""));
    assert!(error.contains("steps of all actors"), "{error}");
}
