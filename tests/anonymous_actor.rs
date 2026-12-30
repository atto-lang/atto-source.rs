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
        PROGRAM.replace("ActorMail<int>", "ActorMail<float>"),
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

const FACTORY: &str = r#"
pub fnc make_worker(SupervisorRef owner): ActorRef<int> {
    return spawn Actor.create({
        susp receive(ActorMail<int> mail) -> void { stdio.println(mail.value); }
    }) with { supervisor = owner; };
}
fnc forward_owner(SupervisorRef s): ActorRef<int> {
    return make_worker(s);
}
pub fnc main(): int {
    val a = make_worker(supervisor.workers);
    val b = forward_owner(supervisor.audit);
    a.send(41);
    b.send(99);
    return 0;
}
"#;

#[test]
fn factory_keeps_supervisor_and_mailbox_authority_separate() {
    let wasm = compile(FACTORY).unwrap();
    assert_eq!(
        wasm,
        compile(&FACTORY.replace("with { supervisor = owner; }", "under owner")).unwrap()
    );
    for bad in [
        FACTORY.replace("supervisor.workers", "42"),
        FACTORY.replace("supervisor.audit", "a"),
        FACTORY.replace("a.send(41)", "a.send(false)"),
        FACTORY.replace("ActorRef<int>", "ActorRef<bool>"),
        FACTORY.replace("return spawn", "val leaked = owner; return spawn"),
        FACTORY.replace("return spawn", "stdio.println(owner); return spawn"),
        FACTORY.replace("SupervisorRef owner", "int owner"),
        FACTORY.replace("SupervisorRef owner", "SupervisorRef mut owner"),
    ] {
        assert!(compile(&bad).is_err(), "{bad}");
    }
    let mut child = Command::new("node").args(["--input-type=module","-e",r#"
        import assert from 'node:assert/strict';
        import {readFileSync} from 'node:fs';
        import {supervisedHost} from './runtime/supervised-spawn.mjs';
        const mod = new WebAssembly.Module(readFileSync(0));
        const owner = () => ({capacity: 1, generation: 1, active: true, authorize: t => t === 0});
        const workers = owner(), audit = owner(), output = [], queue = [];
        const atto = {
            actor_send(id, value) { queue.push([id, value]); },
            print_i64(n) { output.push(Number(n)); }, print_newline() {}
        };
        const host = supervisedHost(mod, atto, [['workers', workers], ['audit', audit]]);
        const other = supervisedHost(mod, atto, [['workers', owner()], ['audit', owner()]]);
        const spawn = host.imports.atto.spawn_under;
        for (const fake of [null, 1, {}, workers, other.imports['atto.supervisor.workers'].reference()])
            assert.equal(spawn(fake, 0), 0);
        assert.equal(host.size, 0);
        assert.equal(new WebAssembly.Instance(mod, host.imports).exports.main(), 0n);
        assert.equal(host.lookup(1).owner, workers);
        assert.equal(host.lookup(2).owner, audit);
        for (const [id, value] of queue) {
            const {guest, type} = host.lookup(id);
            guest.actor_receive(type, value, 1n);
        }
        assert.deepEqual(output, [41, 99]);
        const ref = host.imports['atto.supervisor.workers'].reference();
        host.retire(1);
        workers.generation++;
        assert.equal(spawn(ref, 0), 0);
        assert.equal(host.size, 1);
    "#]).stdin(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn bool_protocol_factory_preserves_the_send_type() {
    let source = r#"
        define actor Flag as
            receive(ActorMail<bool> mail): void { stdio.println(mail.value); }
        end
        pub fnc make(SupervisorRef supervisor): ActorRef<bool> {
            return spawn Flag() under supervisor;
        }
        fnc post(ActorRef<bool> flag): void { flag.send(true); }
        pub fnc main(): int {
            val flag = make(supervisor.workers);
            post(flag);
            return 0;
        }
    "#;
    let wasm = compile(source).unwrap();
    assert_eq!(
        wasm,
        compile(&source.replace("under supervisor", "with { supervisor = supervisor; }")).unwrap()
    );
    for bad in [
        source.replace("flag.send(true)", "flag.send(1)"),
        source.replace("flag.send(true)", "flag.receive(true)"),
        source.replace("post(flag)", "post(1)"),
        source.replace("post(flag)", "make(flag)"),
    ] {
        assert!(compile(&bad).is_err(), "{bad}");
    }
}

const STRING_FACTORY: &str = r#"
pub fnc run_custom_actor(SupervisorRef owner): ActorRef<string> {
    return spawn Actor.create({
        susp receive(ActorMail<string> mail) -> void {
            stdio.println(mail.value);
        }
    }) with { supervisor = owner; };
}
pub fnc main(): int {
    val a = run_custom_actor(supervisor.workers);
    a.send("café 🦀");
    a.send("");
    a.send("last");
    return 0;
}
"#;

#[test]
fn string_mail_snapshots_utf8_and_fences_delivery() {
    let wasm = compile(STRING_FACTORY).unwrap();
    let native = STRING_FACTORY
        .replace("Actor.create({", "actor receives string as")
        .replace("}) with { supervisor = owner; }", "end under owner");
    compile(&native).unwrap();
    for bad in [
        STRING_FACTORY.replace("ActorRef<string>", "ActorRef<int>"),
        STRING_FACTORY.replace("ActorMail<string>", "ActorMail<bool>"),
        STRING_FACTORY.replace("a.send(\"last\")", "a.send(42)"),
        native.replace("receives string", "receives int"),
    ] {
        assert!(compile(&bad).is_err(), "{bad}");
    }
    let mut child = Command::new("node")
        .args([
            "--input-type=module",
            "-e",
            r#"
        import assert from 'node:assert/strict';
        import {readFileSync} from 'node:fs';
        import {supervisedHost} from './runtime/supervised-spawn.mjs';
        const mod = new WebAssembly.Module(readFileSync(0));
        const owner = {capacity: 2, active: true, generation: 1, authorize: t => t === 0};
        const output = [];
        let fail = false;
        const host = supervisedHost(mod, {
            print_utf8(s) {
                if (fail) throw new Error('handler failed');
                output.push(s);
                assert.equal(host.deliverNextString(1), false);
            },
            print_newline() {}
        }, [['workers', owner]]);
        const sender = host.instantiate();
        assert.equal(sender.main(), 0n);
        const {guest, type} = host.lookup(1);
        assert.notEqual(sender.memory, guest.memory);
        new Uint8Array(sender.memory.buffer).fill(0xff);
        const base = guest.memory.buffer.byteLength - 65536;
        const packed = BigInt(base) << 32n;
        for (const invalid of [1n, packed | 65537n, packed + (1n << 32n)]) {
            assert.throws(() => guest.actor_receive(type, invalid, 1n), WebAssembly.RuntimeError);
        }
        for (let n = 0; n < 3; n++) {
            assert.equal(host.deliverNextString(1), true);
            assert.equal(new Uint8Array(guest.memory.buffer, base).some(Boolean), false);
        }
        assert.equal(host.deliverNextString(1), false);
        assert.deepEqual(output, ['café 🦀', '', 'last']);
        assert.equal(host.instantiate().main(), 0n);
        fail = true;
        assert.throws(() => host.deliverNextString(2), /handler failed/);
        const second = host.lookup(2).guest;
        assert.equal(new Uint8Array(second.memory.buffer, base).some(Boolean), false);
        fail = false;
        assert.equal(host.deliverNextString(2), true);
        assert.equal(output.at(-1), '');
        owner.generation++;
        assert.equal(host.deliverNextString(2), false);
        assert.equal(host.retire(2), true);

        const delivered = [], failures = [];
        const auto = supervisedHost(mod, {
            print_utf8(s) { delivered.push(s); },
            print_newline() {}
        }, [['workers', owner]], {onFailure: event => failures.push(event)});
        assert.equal(auto.instantiate().main(), 0n);
        assert.equal(auto.instantiate().main(), 0n);
        assert.deepEqual(delivered, []);
        await auto.whenIdle();
        assert.deepEqual(failures, []);
        assert.deepEqual(delivered, ['café 🦀', 'café 🦀', '', '', 'last', 'last']);
    "#,
        ])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn bounded_string_inbox_preserves_accepted_messages() {
    for (msg, expected) in [(String::new(), 64), ("x".repeat(2048), 32)] {
        let src = STRING_FACTORY
            .replace("a.send(\"café 🦀\");", &format!("val v = \"{msg}\";"))
            .replace("a.send(\"\");", &"a.send(v);".repeat(65))
            .replace("a.send(\"last\");", "");
        let bytes = compile(&src).unwrap();
        let mut child = Command::new("node").args(["--input-type=module", "-e", r#"
            import assert from 'node:assert/strict';
            import {readFileSync} from 'node:fs';
            import {supervisedHost} from './runtime/supervised-spawn.mjs';
            const mod = new WebAssembly.Module(readFileSync(0));
            const owner = {capacity:1, generation:1, active:true, authorize:()=>true};
            let count = 0;
            const host = supervisedHost(mod, {print_utf8(){count++},print_newline(){}}, [['workers',owner]]);
            assert.throws(() => host.instantiate().main(), /mailbox full/);
            while (host.deliverNextString(1)) {}
            assert.equal(count, Number(process.argv[1]));
        "#, &expected.to_string()]).stdin(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        assert!(child.wait().unwrap().success());
    }
}

#[test]
fn inline_state_is_private_and_initialized_once_per_child() {
    let source = STRING_FACTORY
        .replace("susp receive", "state count: int = -1; state active: bool = true; susp receive")
        .replace("stdio.println(mail.value);", "self.count = self.count + 1; stdio.println(self.count); stdio.println(self.active);");
    for bad in [
        source.replace("-1;", "owner;"),
        source.replace("-1;", "false;"),
        source.replace("-1;", "0; state count: int = 1;"),
        source.replace("-1;", "0; state bad: string = \"x\";"),
        source.replace("true;", "true; state"),
        source.replace("return 0;", "return a.count;"),
    ] {
        assert!(compile(&bad).is_err(), "{bad}");
    }
    let native = source
        .replace("Actor.create({", "serial actor receives string as")
        .replace("}) with { supervisor = owner; }", "end under owner");
    for program in [source, native] {
        let bytes = compile(&program).unwrap();
        let mut child = Command::new("node")
            .args(["--input-type=module", "-e", r#"
                import assert from 'node:assert/strict';
                import {readFileSync} from 'node:fs';
                import {supervisedHost} from './runtime/supervised-spawn.mjs';
                const mod = new WebAssembly.Module(readFileSync(0));
                const owner = {capacity:2, generation:1, active:true, authorize:()=>true};
                const counts = [], flags = [], failures = [];
                const host = supervisedHost(mod, {
                    print_i64(n) { counts.push(Number(n)); },
                    print_bool(b) { flags.push(Boolean(b)); },
                    print_newline() {}
                }, [['workers', owner]], {onFailure: e => failures.push(e)});
                host.instantiate().main();
                host.instantiate().main();
                await host.whenIdle();
                assert.deepEqual(failures, []);
                assert.deepEqual(counts, [0, 0, 1, 1, 2, 2]);
                assert.deepEqual(flags, Array(6).fill(true));
                assert.ok(host.retire(1));
                host.instantiate().main();
                await host.whenIdle();
                assert.deepEqual(counts.slice(6), [0, 1, 2]);
            "#])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        assert!(child.wait().unwrap().success());
    }
}

#[test]
fn automatic_scalar_and_string_turns_share_one_scheduler() {
    let source = PROGRAM.replace("b.send(true);", r#"
        b.send(true);
        b.send(false);
        val c = spawn Actor.create({
            susp receive(ActorMail<string> mail) -> void { stdio.println(mail.value); }
        }) under supervisor.text;
        c.send("one");
        c.send("two");
    "#);
    let wasm = compile(&source).unwrap();
    let mut child = Command::new("node")
        .args(["--input-type=module", "-e", r#"
            import assert from 'node:assert/strict';
            import {readFileSync} from 'node:fs';
            import {supervisedHost} from './runtime/supervised-spawn.mjs';
            const mod = new WebAssembly.Module(readFileSync(0));
            const [protocols] = WebAssembly.Module.customSections(mod, 'atto.mail_protocols.v1');
            assert.deepEqual([...new Uint8Array(protocols)], [1, 2, 3]);
            const owners = ['workers', 'audit', 'text'].map((name, i) => [name, {
                capacity: 2, generation: 1, active: true, authorize: t => t === i
            }]);
            const seen = [], failures = [];
            const host = supervisedHost(mod, {
                print_i64(n) { seen.push(n); },
                print_bool(b) { seen.push(Boolean(b)); },
                print_utf8(s) { seen.push(s); },
                print_newline() {}
            }, owners, {onFailure: f => failures.push(f)});
            assert.equal(host.instantiate().main(), 0n);
            const send = host.imports.atto.actor_send;
            assert.throws(() => send(3, 2n), /invalid scalar value/);
            assert.throws(() => send(1, 1n << 63n), /invalid scalar value/);
            assert.throws(() => send(4, 0n), /invalid scalar mailbox/);
            send(1, -3n);
            assert.deepEqual(seen, []);
            await host.whenIdle();
            assert.deepEqual(seen, [42n, 100n, true, 'one', -2n, false, 'two']);
            seen.length = 0;
            for (let n = 0n; n < 64n; n++) send(1, n);
            assert.throws(() => send(1, 64n), /full/);
            send(3, 1n);
            owners[1][1].generation++;
            await host.whenIdle();
            assert.deepEqual(seen, Array.from({length:64}, (_, i) => BigInt(i+1)));
            assert.equal(host.size, 3);
            assert.throws(() => send(3, 0n), /invalid scalar mailbox/);
            assert.deepEqual(failures, []);
            send(1, (1n << 63n) - 1n);
            send(1, 0n);
            send(2, 41n);
            await host.whenIdle();
            assert.equal(failures.length, 1);
            assert.equal(failures[0].id, 1);
            assert.equal(host.lookup(1), undefined);
            assert.equal(seen.at(-1), 42n);
        "#])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn required_supervisor_survives_formal_default_parsing() {
    let named = FACTORY.replace("SupervisorRef owner", "owner: SupervisorRef");
    assert_eq!(compile(FACTORY).unwrap(), compile(&named).unwrap());
    for formal in [
        "owner?: SupervisorRef", "owner: SupervisorRef?", "SupervisorRef owner?",
        "owner: SupervisorRef ?= 0", "SupervisorRef owner ??= 0",
        "owner: SupervisorRef mut",
    ] {
        assert!(compile(&FACTORY.replace("SupervisorRef owner", formal)).is_err(), "{formal}");
    }
    // The ordinary formal following a supervisor keeps its own None fallback.
    let mixed = named.replace("owner: SupervisorRef", "owner: SupervisorRef, n: Option<int> ?= 3");
    Parser::new(lexer::lex(&mixed).unwrap()).parse_program().unwrap();
}
