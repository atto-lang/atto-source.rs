//! Actors written inside a spawn expression, and the supervisor a spawn names.
//! tests/fixtures/{pass,fail} run the programs; these compare the output.
use atto_compiler::compile;

const PLAIN: &str = "define actor W as
    receive(ActorMail<int> mail): void { stdio.println(mail.value); return; }
end
pub fnc main(): int { val a = spawn W(); a.send(1); return 0; }";

fn code(source: &str) -> &'static str {
    compile(source).expect_err(source).code
}

#[test]
fn naming_the_supervisor_changes_nothing_in_the_output() {
    let plain = compile(PLAIN).unwrap();
    for selection in ["under workers", "with { supervisor = workers; }", "with {}"] {
        let source = PLAIN.replace("spawn W()", &format!("spawn W() {selection}"));
        assert_eq!(compile(&source).unwrap(), plain, "{selection}");
    }
}

#[test]
fn one_supervisor_is_selected_once() {
    for (selection, expected) in [
        ("under root", "E_SUPERVISOR_SELECTION"),
        ("under", "E_SUPERVISOR_SELECTION"),
        ("under workers.pool", "E_SUPERVISOR_SELECTION"),
        ("under workers under workers", "E_SUPERVISOR_SELECTION"),
        ("under workers with { supervisor = workers; }", "E_SUPERVISOR_SELECTION"),
        ("under workers with {}", "E_SPAWN_OPTIONS_UNSUPPORTED"),
        ("with { supervisor = workers; } under workers", "E_SUPERVISOR_SELECTION"),
        ("with { supervisor = workers; supervisor = workers; }", "E_SUPERVISOR_SELECTION"),
        ("with { supervisor = root; }", "E_SUPERVISOR_SELECTION"),
        ("with { supervisor = workers; init {} }", "E_SPAWN_OPTIONS_UNSUPPORTED"),
    ] {
        let source = PLAIN.replace("spawn W()", &format!("spawn W() {selection}"));
        assert_eq!(code(&source), expected, "{selection}");
    }
}

#[test]
fn under_and_workers_stay_ordinary_names() {
    compile("pub fnc main(): int { val under = 40; val workers = 2; return under + workers; }").unwrap();
    // A plain spawn does not read the name, so nothing is hidden.
    compile(&PLAIN.replace("val a =", "val workers = 1; val a =")).unwrap();
}

#[test]
fn an_inline_actor_is_one_type_however_often_it_is_spawned() {
    let wasm = compile("pub fnc main(): int {
        for (let int i = 0; i < 3; set i <- i + 1) {
            val a = spawn actor receives int as
                receive(ActorMail<int> mail): void { return; }
            end;
            a.send(i);
        }
        return 0;
    }").unwrap();
    let count = |name: &[u8]| wasm.windows(name.len()).filter(|w| *w == name).count();
    assert_eq!((count(b"$inline_actor_0"), count(b"$inline_actor_1")), (1, 0));
}

#[test]
fn a_function_around_an_inline_actor_keeps_its_own_rules() {
    // A susp function stays susp after the actor, and the actor is not.
    compile("susp fnc one(): int { return 1; }
        pub susp fnc main(): int {
            val a = spawn actor receives int as
                receive(ActorMail<int> mail): void { stdio.println(mail.value); return; }
            end;
            val n = await one();
            a.send(n);
            return 0;
        }").unwrap();
    assert_ne!(code("susp fnc one(): int { return 1; }
        pub susp fnc main(): int {
            val a = spawn actor receives int as
                receive(ActorMail<int> mail): void { val n = await one(); stdio.println(n); return; }
            end;
            a.send(1);
            return await one();
        }"), "");
}

#[test]
fn other_kinds_and_actors_in_actors_are_refused() {
    for kind in ["isolated actor", "shared actor", "untrusted actor", "durable actor", "persistent actor"] {
        let source = format!("pub fnc main(): int {{ val a = spawn {kind} receives int as
            receive(ActorMail<int> mail): void {{ return; }} end; a.send(1); return 0; }}");
        assert_eq!(code(&source), "E_ANONYMOUS_ACTOR_UNSUPPORTED", "{kind}");
    }
    assert_eq!(code("pub fnc main(): int {
        val a = spawn actor receives int as
            receive(ActorMail<int> mail): void {
                val b = spawn actor receives int as
                    receive(ActorMail<int> mail): void { return; }
                end;
                b.send(1);
                return;
            }
        end;
        a.send(1);
        return 0;
    }"), "E_UNSUPPORTED");
}

#[test]
fn messages_do_not_show_the_internal_name() {
    for (body, expected) in [
        ("let int n = 0; receive(ActorMail<int> mail): void { self.n = mail.value; return; }",
            "state 'n' of this inline actor cannot be read or written directly"),
        ("receive(ActorMail<int> mail, int other): void { return; }",
            "actor mailbox handler 'receive' takes exactly one typed message parameter"),
        ("receive(int mail): void { return; }", "actor mailbox handler 'receive' parameter must be ActorMail<T>"),
    ] {
        let source = format!("pub fnc main(): int {{ val a = spawn actor receives int as {body} end; a.send(1); return 0; }}");
        let message = compile(&source).expect_err(body).message;
        assert!(message.contains(expected) && !message.contains('$'), "{message}");
    }
    let message = compile("pub fnc main(): int {
        val a = spawn actor receives int as receive(ActorMail<int> mail): void { return; } end;
        val int n = a;
        return n;
    }").unwrap_err().message;
    assert!(message.contains("ActorRef<inline actor>") && !message.contains('$'), "{message}");
}
