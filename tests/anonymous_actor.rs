use atto_compiler::{compile, lexer, parser::Parser};
use std::{
    io::Write,
    process::{Command, Stdio},
};

const PROGRAM: &str = r#"
fnc run(int n): void {
    val a = spawn Actor.create({
        susp receive(ActorMail<int> mail) -> void { stdio.println(mail.value + 1); }
    }) under supervisor.workers;
    a.send(n);
}
pub fnc main(): int {
    run(41);
    run(99);
    val b = spawn serial actor receives bool as
        susp receive(ActorMail<bool> mail): void { stdio.println(mail.value); }
    end under supervisor.audit;
    b.send(true);
    return 0;
}
"#;

#[test]
fn anonymous_dispatch_executes_in_separate_guest_instances() {
    let p = Parser::new(lexer::lex(PROGRAM).unwrap())
        .parse_program()
        .unwrap();
    assert_eq!(p.actors.len(), 2);
    assert_ne!(p.actors[0].name, p.actors[1].name);
    assert_eq!(p.actors[1].kind, atto_compiler::ast::ActorKind::Serial);
    let grouped = PROGRAM
        .replace("under supervisor.workers", "with { supervisor = workers; }")
        .replace("under supervisor.audit", "with { supervisor = audit; }");
    let wasm = compile(&grouped).unwrap();
    assert_eq!(
        wasm,
        compile(&PROGRAM.replace("under supervisor.", "under ")).unwrap()
    );
    assert_eq!(wasm, compile(PROGRAM).unwrap());
    let mut child = Command::new("node")
        .args([
            "--input-type=module",
            "-e",
            r#"
        import assert from 'node:assert/strict';
        import {readFileSync} from 'node:fs';
        const mod = new WebAssembly.Module(readFileSync(0));
        const {supervisedHost} = await import('./runtime/supervised-spawn.mjs');
        const queue = [], output = [];
        const workers = {capacity: 2, active: true, generation: 1, authorize: t => t === 0};
        const audit = {capacity: 1, active: true, generation: 2, authorize: t => t === 1};
        const atto = {
            print_i64: n => output.push(Number(n)),
            print_bool: b => output.push(Boolean(b)),
            print_newline() {},
            actor_send: (id, value) => queue.push([id, value])
        };
        assert.throws(() => supervisedHost(mod, atto, [['workers', workers], ['audit', workers]]));
        const revoked = {...workers, authorize() {
            if (++checks === 2) this.generation++;
            return true;
        }};
        let checks = 0;
        const race = supervisedHost(mod, atto, [['workers', revoked], ['audit', audit]]);
        assert.throws(() => new WebAssembly.Instance(mod, race.imports).exports.main(), WebAssembly.RuntimeError);
        assert.equal(checks, 2);
        assert.equal(race.size, 0);
        assert.equal(queue.length, 0);
        const host = supervisedHost(mod, atto, [['workers', workers], ['audit', audit]]);
        const {imports} = host;
        assert.throws(() => new WebAssembly.Instance(mod, {atto}));
        const main = new WebAssembly.Instance(mod, imports).exports;
        assert.equal(imports['atto.supervisor.audit'].spawn_actor(0), 0);
        assert.equal(host.size, 0);
        workers.active = false;
        assert.throws(() => main.main(), WebAssembly.RuntimeError);
        assert.equal(main.panic_code.value, 10);
        assert.equal(host.size, 0);
        assert.equal(queue.length, 0);
        workers.active = true;
        assert.equal(new WebAssembly.Instance(mod, imports).exports.main(), 0n);
        assert.equal(host.size, 3);
        assert.equal(queue.length, 3);
        assert.equal(host.lookup(1).owner, workers);
        assert.equal(host.lookup(2).owner, workers);
        assert.equal(host.lookup(3).owner, audit);
        assert.equal(host.lookup(1).type, host.lookup(2).type);
        assert.notEqual(host.lookup(1).guest.memory, host.lookup(2).guest.memory);
        assert.throws(() => new WebAssembly.Instance(mod, imports).exports.main(), WebAssembly.RuntimeError);
        assert.equal(queue.length, 3);
        for (const [id, value] of queue) {
            const {type, guest} = host.lookup(id);
            guest.actor_receive(type, value, 1n);
        }
        assert.equal(host.retire(1), true);
        assert.equal(host.retire(1), false);
        workers.generation++;
        assert.equal(host.lookup(2), undefined);
        assert.equal(imports['atto.supervisor.workers'].spawn_actor(0), 0);
        assert.equal(host.lookup(3).owner, audit);
        assert.deepEqual(output, [42, 100, true]);
    "#,
        ])
        .stdin(Stdio::piped())
        .spawn()
        .expect("Node required for Wasm guest test");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn anonymous_rejections_and_named_regression() {
    for operand in [
        "actor",
        "serial actor",
        "isolated durable actor",
        "untrusted actor",
    ] {
        let src = format!("pub fnc main(): int {{ let a = spawn {operand} as end; return 0; }}");
        assert_eq!(
            compile(&src).unwrap_err().code,
            "E_ANONYMOUS_ACTOR_UNSUPPORTED"
        );
    }
    for (selection, code) in [
        ("", "E_SUPERVISOR_REQUIRED"),
        (" under n", "E_SUPERVISOR_BINDING"),
        (
            " under supervisor.workers under supervisor.audit",
            "E_SUPERVISOR_DUPLICATE",
        ),
    ] {
        let src = PROGRAM.replace(" under supervisor.workers", selection);
        assert_eq!(compile(&src).unwrap_err().code, code);
    }
    for bad in [
        PROGRAM.replace(" under supervisor.audit", ""),
        PROGRAM.replace("ActorMail<int>", "ActorMail<string>"),
        PROGRAM.replace("ActorMail<bool>", "ActorMail<int>"),
        PROGRAM.replace("spawn Actor.create", "Actor.create"),
        PROGRAM.replace("serial actor", "serial serial actor"),
        PROGRAM.replace("mail.value + 1", "n"),
        PROGRAM.replace("a.send(n)", "a.send(true)"),
        PROGRAM
            .replace("mail.value + 1", "outer")
            .replace("val a", "val outer = 42; val a"),
        PROGRAM.replace("ActorMail<int>", "ActorMail<bool>"),
        PROGRAM.replace("susp receive", "receive"),
        PROGRAM.replace("bool as", "bool capture(take! x) as"),
        PROGRAM.replace("mail.value + 1", "await mail.value"),
        PROGRAM.replace("a.send(n)", "a.receive(41)"),
    ] {
        assert!(compile(&bad).is_err(), "{bad}");
    }
    let bare = "define actor Worker as receive(ActorMail<int> m): void {} end pub fnc main(): int { val w = spawn Worker(); return 0; }";
    assert_eq!(compile(bare).unwrap_err().code, "E_SUPERVISOR_REQUIRED");
    compile("define actor Worker as receive(ActorMail<int> m): void {} end pub fnc main(): int { val w = spawn Worker() under supervisor.workers; w.send(1); return 0; }").unwrap();
}

#[test]
fn named_spawn_options_are_static_and_unambiguous() {
    let source = |suffix: &str| {
        format!(
            "define actor Worker as receive(ActorMail<int> m): void {{}} end
         pub fnc main(): int {{ val w = spawn Worker() {suffix}; w.send(1); return 0; }}"
        )
    };
    let wasm = compile(&source("under workers")).unwrap();
    for suffix in [
        "under supervisor.workers",
        "with { supervisor = workers; }",
        "with { supervisor = supervisor.workers; }",
    ] {
        assert_eq!(wasm, compile(&source(suffix)).unwrap(), "{suffix}");
    }
    assert_ne!(wasm, compile(&source("under audit")).unwrap());
    for (suffix, code) in [
        ("with {}", "E_SUPERVISOR_REQUIRED"),
        (
            "with { supervisor = workers; supervisor = audit; }",
            "E_SUPERVISOR_DUPLICATE",
        ),
        (
            "under workers with { supervisor = audit; }",
            "E_SUPERVISOR_DUPLICATE",
        ),
        (
            "with { supervisor = workers; } under audit",
            "E_SUPERVISOR_DUPLICATE",
        ),
        (
            "with { supervisor = workers; } with { supervisor = workers; }",
            "E_SUPERVISOR_DUPLICATE",
        ),
        (
            "with { supervisor = workers; schedule {} }",
            "E_SPAWN_OPTIONS_UNSUPPORTED",
        ),
        ("with { owner = workers; }", "E_SPAWN_OPTIONS_UNSUPPORTED"),
    ] {
        assert_eq!(compile(&source(suffix)).unwrap_err().code, code, "{suffix}");
    }
    for suffix in [
        "with { supervisor = workers }",
        "with { supervisor = workers(); }",
        "with { supervisor = 1; }",
        "with { supervisor = ref.owner; }",
        "with { supervisor = workers; ",
    ] {
        assert!(compile(&source(suffix)).is_err(), "{suffix}");
    }
    let shadowed =
        source("with { supervisor = workers; }").replace("val w =", "val workers = 7; val w =");
    assert_eq!(compile(&shadowed).unwrap_err().code, "E_SUPERVISOR_BINDING");
    compile(&shadowed.replace("= workers;", "= supervisor.workers;")).unwrap();
}
