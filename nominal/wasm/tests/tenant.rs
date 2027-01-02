//! Compiles the actors in `tenant/` for a tenant VM and runs them in the small one of `tenant.mjs`.
use std::path::{Path, PathBuf};
use std::process::Command;

fn compile(source: &Path) -> Result<Vec<u8>, String> {
    atto_nominal_wasm::compile_tenant(&atto_nominal_source::parse_file(source)?, 16384)
}

fn folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).canonicalize().expect("folder").join(name);
    std::fs::create_dir_all(&folder).expect("folder");
    folder
}

#[test]
fn actors_answer_typed_messages() {
    let (sources, output) = (Path::new(env!("CARGO_MANIFEST_DIR")).join("tests"), folder("tenant"));
    for name in [
        "shop",
        "echo",
        "office",
        "careful",
        "store",
        "store_blocks",
        "waits",
        "late",
        "slots",
        "pages",
        "lists",
        "lists_blocks",
        "values",
        "owners",
    ] {
        let source = sources.join("tenant").join(name).with_extension("atto");
        let module = compile(&source).expect("compiles");
        assert_eq!(compile(&source).as_ref(), Ok(&module), "the same module every time");
        std::fs::write(output.join(name).with_extension("wasm"), module).expect("write");
    }
    // The cases of these actors are in `cases.tsv` of AttoAssembly too.
    let begins = sources.join("../../attoassembly/tests/actors/begins.atto");
    let module = compile(&begins.canonicalize().expect("a file")).expect("compiles");
    std::fs::write(output.join("begins.wasm"), module).expect("write");
    let next = changed(&shop(), "s.count + n", "s.count + n + 1000");
    std::fs::write(output.join("shop_next.wasm"), compile_text("shop_next", &next)).expect("write");
    // The same fields in another order, and new ones with a literal. No block is needed for that.
    let store = std::fs::read_to_string(sources.join("tenant/store.atto")).expect("read");
    let more = changed(
        &store,
        "  let int count = 0;\n",
        "  let String motto = \"hé\";\n  let int spare = -3;\n  let bool calm = true;\n",
    );
    let more = changed(
        &more,
        "  let bool open = true;\n",
        "  let bool open = true;\n  let int count = 0;\n",
    );
    let more = changed(&more, "\"1 \" + text", "(calm ? \"3 \" : \"? \") + motto + to_string(spare) + text");
    let read = "    val calm = self.handle_state(critical-read |s| -> s.calm);\n    val motto = self.handle_state(critical-read |s| -> s.motto);\n    val spare = self.handle_state(critical-read |s| -> s.spare);\n    log.send(";
    let more = changed(&more, "    log.send(", read);
    std::fs::write(output.join("store_more.wasm"), compile_text("store_more", &more)).expect("write");
    let slots = std::fs::read_to_string(sources.join("tenant/slots.atto")).expect("read");
    let more = changed(&slots, "    let Option<int> last = None;\n", "");
    let more = changed(
        &more,
        "    let Option<Mark> mark = None;\n",
        "    let Option<Mark> mark = None;\n    let Option<int> last = None;\n",
    );
    let more = changed(&more, "s.last.unwrap_or(-7)", "s.last.unwrap_or(-7) + 1000");
    std::fs::write(output.join("slots_more.wasm"), compile_text("slots_more", &more)).expect("write");
    let lists = std::fs::read_to_string(sources.join("tenant/lists.atto")).expect("read");
    let more = changed(
        &lists,
        "    let Array<int> counts = new Array<int>();\n",
        "    let Array<int> later = new Array<int>();\n",
    );
    let more = changed(
        &more,
        "    val ActorRef<Log> log;\n",
        "    let Array<int> counts = new Array<int>();\n    val ActorRef<Log> log;\n",
    );
    let more = changed(&more, "s.counts.add(n);", "s.counts.add(n); s.later.add(n);");
    let more = changed(&more, "to_string(s.sum))", "to_string(s.sum) + \" \" + numbers(s.later))");
    std::fs::write(output.join("lists_more.wasm"), compile_text("lists_more", &more)).expect("write");
    let done = Command::new("node")
        .arg(sources.join("tenant.mjs"))
        .arg(&output)
        .output()
        .expect("node");
    let printed = String::from_utf8_lossy(&done.stdout);
    assert!(done.status.success(), "{printed}{}", String::from_utf8_lossy(&done.stderr));
    assert!(printed.ends_with("43 of 43 passed\n"), "{printed}");
}

fn shop() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tenant/shop.atto");
    std::fs::read_to_string(path).expect("read")
}

fn changed(source: &str, from: &str, to: &str) -> String {
    assert!(source.contains(from), "{from}");
    source.replace(from, to)
}

fn compile_text(name: &str, source: &str) -> Vec<u8> {
    let path = folder("versions").join(name).with_extension("atto");
    std::fs::write(&path, source).expect("write");
    compile(&path).unwrap_or_else(|error| panic!("{name}: {error}"))
}

/// The name that a module gives the state of its first actor.
fn state_name(name: &str, source: &str) -> String {
    let module = compile_text(name, source);
    let text = String::from_utf8_lossy(&module);
    let line = text.lines().find_map(|line| line.strip_prefix("state\t"));
    line.unwrap_or_else(|| panic!("{name} has no state line")).into()
}

#[test]
fn the_name_of_the_state_says_what_it_is_made_of() {
    let program = |types: &str, state: &str, code: &str| {
        format!(
            "{types}define actor Keeper as\n  state {{ {state} }}\n  susp receive(ActorMail<int> mail): void {{ {code} }}\nend\n\
             pub fnc main(): int {{ return 0; }}\n"
        )
    };
    let colour = "define enum Colour { Red, Green }\n";
    let fields = "let int a = 0; let int b = 0; let Colour c = Colour.Red;";
    let base = state_name("base", &program(colour, fields, ""));
    assert!(base.starts_with("atto.state.v1.") && base.len() == 14 + 64, "{base}");
    for (name, source) in [
        ("code", program(colour, fields, "val int n = mail.value + 1;")),
        ("first_value", program(colour, &changed(fields, "a = 0", "a = 9"), "")),
        (
            "other_types",
            program(&format!("define enum Unused {{ One }}\n{colour}"), fields, ""),
        ),
    ] {
        assert_eq!(state_name(name, &source), base, "{name}");
    }
    let mut seen = vec![base];
    for (name, source) in [
        ("renamed", program(colour, &changed(fields, "int a", "int z"), "")),
        (
            "order",
            program(colour, "let int b = 0; let int a = 0; let Colour c = Colour.Red;", ""),
        ),
        ("type", program(colour, &changed(fields, "int a = 0", "bool a = false"), "")),
        ("one_more", program(colour, &format!("{fields} let int d = 0;"), "")),
        ("inside", program("define enum Colour { Red, Green, Blue }\n", fields, "")),
        ("none", program("", "", "")),
    ] {
        let state = state_name(name, &source);
        assert!(!seen.contains(&state), "{name}");
        seen.push(state);
    }
}

fn refusal(name: &str, source: &str) -> String {
    let path = folder("refused").join(name);
    std::fs::write(&path, source).expect("write");
    compile(&path).expect_err("must be refused")
}

/// An actor may use an enum of plain data from its own file as state, mail and an argument of `init`. Such an
/// enum is a value: a copy stays usable, `take!` ends a name, and a state guard gives out copies only.
#[test]
fn an_enum_of_the_file_is_a_value_that_one_name_can_give_away() {
    let program = |body: &str| {
        format!(
            "define enum Level {{ Low, High {{ by: int, note: String, to: ActorRef<Meter> }} }}\n\
             define enum Held {{ Empty, Full {{ it: Array<int> }} }}\n\
             fnc look(Level l): int {{ return match l over on Level.Low -> 0, on Level.High {{ by }} -> by end; }}\n\
             define actor Meter as\n  state {{ let Level level = Level.Low;\n  let int n = 0; }}\n\
             \x20 init(Level first): void using state.write {{ self.handle_state(critical-write |s| -> {{ s.level = first; }}); }}\n\
             \x20 receive(ActorMail<Level> mail): void using state.read, state.write {{\n    val now = mail.value;\n    {body}\n  }}\nend\n\
             pub fnc main(): int {{ return 0; }}\n"
        )
    };
    let accepted = [
        (
            "keep",
            "self.handle_state(critical-write |s| -> { s.level = now; s.n = look(now); });",
        ),
        (
            "read",
            "val kept = self.handle_state(critical-read |s| -> s.level); val n = look(kept) + look(kept);",
        ),
        (
            "send",
            "do match now over on Level.High { to } -> { to.send(now); to.send(take! now); } on _ -> { } end",
        ),
        ("take", "val mine = take! now; val n = look(mine) + look(mine);"),
    ];
    for (name, body) in accepted {
        compile_text(name, &program(body));
    }
    let refused = [
        ("used", "val mine = take! now; val n = look(now);", "E_MOVED"),
        (
            "sent",
            "do match now over on Level.High { to } -> { to.send(take! now); to.send(now); } on _ -> { } end",
            "E_MOVED",
        ),
        (
            "lent",
            "val kept = self.handle_state(critical-read |s| -> borrow! s.level);",
            "critical state arm cannot leak borrowed state",
        ),
        (
            "lent_in_an_arm",
            "val kept = self.handle_state(critical-read |s| -> s.n > 1 ? s.level : borrow! s.level);",
            "critical state arm cannot leak borrowed state",
        ),
        (
            "taken",
            "val kept = self.handle_state(critical-write |s| -> take! s.level);",
            "state take requires exclusive owned field",
        ),
    ];
    for (name, body, expected) in refused {
        let error = refusal(&format!("{name}.atto"), &program(body));
        assert!(error.contains(expected), "{name}: {error}");
    }
    let owning = program("val n = 1;");
    for (name, from, to) in [
        ("state", "let int n = 0;", "let Held n = Held.Empty;"),
        ("mail", "ActorMail<Level>", "ActorMail<Held>"),
        (
            "init",
            "init(Level first): void using state.write { self.handle_state(critical-write |s| -> { s.level = first; }); }",
            "init(Held first): void { }",
        ),
    ] {
        refusal(&format!("owning_{name}.atto"), &changed(&owning, from, to));
    }
}
#[test]
fn what_a_tenant_vm_cannot_do_is_refused_by_name() {
    let actor = |body: &str, more: &str| {
        format!(
            "define actor A as\n  susp receive(ActorMail<int> mail): void {{ {body} }}\n{more}end\npub fnc main(): int {{ return 0; }}\n"
        )
    };
    let cases = [
        ("print", actor("stdio.println(1);", ""), "printing or a clock in a tenant VM"),
        (
            "clock",
            actor("val int now = process.monotonic_ns(); if now < 0 do return; fi", ""),
            "printing or a clock",
        ),
        (
            "environment",
            actor("val text = os.read_env(\"HOME\"); if text == \"\" do return; fi", ""),
            "the environment in a tenant VM",
        ),
        ("wait", actor("await sleep(1ms);", ""), "await"),
        ("end", actor("", "  tear_down(): void { }\n"), "tear_down of actor A"),
        (
            "thread",
            actor("val int n = await thread.create(work, 1).run().join();", "") + "fnc work(int n): int { return n; }\n",
            "E_THREAD: a tenant VM cannot start threads",
        ),
        (
            "thread_result",
            actor(
                "match trap! thread.create(work, 1).run() over on Ok(h) -> { val int n = await h.join(); } on Err(e) -> { return; } end",
                "",
            ) + "fnc work(int n): int { return n; }\n",
            "E_THREAD: a tenant VM cannot start threads",
        ),
        (
            "durable",
            "define durable actor A as\n  state { let int n = 0; }\n  receive(ActorMail<int> mail): void { }\nend\npub fnc main(): int { return 0; }\n".into(),
            "the durable actor A",
        ),
        ("output", actor("self.send(mail.value);", ""), "self.send of actor A"),
        ("none", "pub fnc main(): int { return 0; }\n".into(), "declares no actor"),
    ];
    let waits = "define class Add implements UnaryRequest<int> as pub val int n; end
define serial actor Slow receives Add sends int as
  susp receive(ActorMail<Add> mail): void { mail.respond_with(mail.value.n).unwrap(); }
end
pub fnc main(): int { return 0; }\n";
    let protocol = "define protocol Counting as
  initial Idle
  state Idle as on Start -> Done replies bool end
  terminal state Done
end
define class Start implements UnaryRequest<bool> as pub val int base; end
define actor Counter implements Counting as
  state { let int sum = 0; }
  receive(ActorMail<Start> mail): void { mail.respond_with(true).unwrap(); }
end
pub fnc main(): int { return 0; }\n";
    let cases = cases.into_iter().chain([
        ("waiting_request", waits.into(), "requests to the general actor Slow"),
        ("protocol", protocol.into(), "the protocol actor Counter"),
    ]);
    for (name, source, expected) in cases {
        let error = refusal(&format!("{name}.atto"), &source);
        assert!(error.contains(expected), "{name}: {error}");
    }
}
