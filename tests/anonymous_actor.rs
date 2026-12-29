use atto_compiler::{compile, lexer, parser::Parser};
use std::{
    io::Write,
    process::{Command, Stdio},
};

const PROGRAM: &str = r#"
fnc run(int n): void {
    val a = spawn Actor.create({
        susp receive(ActorMail<int> mail) -> void { stdio.println(mail.value + 1); }
    });
    a.send(n);
}
pub fnc main(): int {
    run(41);
    run(99);
    val b = spawn serial actor receives bool as
        susp receive(ActorMail<bool> mail): void { stdio.println(mail.value); }
    end;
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
    let wasm = compile(PROGRAM).unwrap();
    assert_eq!(wasm, compile(PROGRAM).unwrap());
    let mut child = Command::new("node")
        .args([
            "-e",
            r#"
        const assert = require('node:assert/strict');
        const mod = new WebAssembly.Module(require('node:fs').readFileSync(0));
        const actors = new Map(), queue = [], output = [];
        const imports = {atto: {
            print_i64: n => output.push(Number(n)),
            print_bool: b => output.push(Boolean(b)),
            print_newline() {},
            actor_spawn(type) {
                const guest = new WebAssembly.Instance(mod, imports).exports;
                guest.actor_init(type);
                const id = actors.size + 1;
                actors.set(id, {type, guest});
                return id;
            },
            actor_send: (id, value) => queue.push([id, value])
        }};
        assert.equal(new WebAssembly.Instance(mod, imports).exports.main(), 0n);
        assert.equal(actors.size, 3);
        assert.equal(queue.length, 3);
        assert.equal(actors.get(1).type, actors.get(2).type);
        assert.notEqual(actors.get(1).guest.memory, actors.get(2).guest.memory);
        for (const [id, value] of queue) {
            const {type, guest} = actors.get(id);
            guest.actor_receive(type, value, 1n);
        }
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
    for bad in [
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
    compile("define actor Worker as receive(ActorMail<int> m): void {} end pub fnc main(): int { val w = spawn Worker(); w.send(1); return 0; }").unwrap();
}
