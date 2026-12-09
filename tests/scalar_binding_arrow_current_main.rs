//! Current-main intrinsic int/bool arrow pilot. No aggregate ownership claim.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

fn program(body: &str) -> String {
    format!("pub fnc main(): int {{ {body} }}")
}
#[test]
fn scalar_transfer_guest() {
    for body in [
        "let b = 21; let a <- b; return a+b;",
        "let b = 21; let int a <- b; return a+b;",
        "let a = 0; let b = 21; set a <- b; return a+b;",
        "let a = 0; set a <- 42; return a;",
        "let a = 0; set a <- a+42; return a;",
        "let a = 21; let a <- a; return a+a;",
        "let a = 0; let b = 21; set a = b; return a+b;",
        "let b = true; let bool a <- b; if a && b { return 42; } else { return 0; }",
    ] {
        let bytes = compile(&program(body)).expect(body);
        let script = r#"
            const b=require('node:fs').readFileSync(0);
            const m=new WebAssembly.Module(b);
            const deny=()=>{throw Error('unexpected host effect')};
            const imports={};
            for(const {module,name,kind} of WebAssembly.Module.imports(m)){
              if(kind!=='function')throw Error('unexpected imported resource');
              (imports[module]??=Object.create(null))[name]=deny;
            }
            const i=new WebAssembly.Instance(m,imports);
            if(i.exports.main()!==42n)throw Error('incorrect guest result');
            if(i.exports.panic_code && i.exports.panic_code.value!==0)throw Error('guest panic');
        "#;
        let mut child=Command::new("node").args(["-e",script])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("Node required for real Wasm guest tests");
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let result=child.wait_with_output().unwrap();
        assert!(result.status.success(), "{body}: {}", String::from_utf8_lossy(&result.stderr));
    }
}

#[test]
fn scalar_arrow_rejects_invalid_authority() {
    for (body, code) in [
        ("let b = 42; set a <- b; return 0;", "E_UNBOUND"),
        ("const a = 0; let b = 42; set a <- b; return a;", "E_IMMUTABLE"),
        ("let a = 0; let b = true; set a <- b; return a;", "E_TYPE"),
        ("let a = 42; set a <- a; return a;", "E_OWNERSHIP"),
        ("let a <- 1.0; return 42;", "E_OWNERSHIP"),
    ] {
        assert_eq!(compile(&program(body)).expect_err(body).code, code, "{body}");
    }
    for body in [
        "let b = 42; const a <- b; return a;",
        "let b = 42; int a <- b; return a;",
        "let b = 42; val a <- b; return a;",
        "let b = 42; let a • b; return a;",
        "let b = 42; let a < - b; return a;",
        "let a = 0; let b = 42; set! a <- b; return a;",
        "let a = 0; let b = 42; a <- b; return a;",
    ] { assert!(compile(&program(body)).is_err(), "{body}"); }
    let source="define class Parcel as pub let int value = 42; end pub fnc main(): int { let b = new Parcel(); let a <- b; return a.value; }";
    assert_eq!(compile(source).expect_err("non-Copy transfer is not qualified").code, "E_OWNERSHIP");
}

#[test]
fn intrinsic_scalar_arrow_is_byte_identical_to_ordinary_binding() {
    // This is a deliberately narrow allocation-free profile: identical
    // typed scalar values, no source ownership roots, calls or host effects.
    for (arrow, ordinary) in [
        ("let b = 21; let a <- b; return a+b;",
         "let b = 21; let a = b; return a+b;"),
        ("let a = 0; let b = 21; set a <- b; return a+b;",
         "let a = 0; let b = 21; a = b; return a+b;"),
        ("let a = 21; let a <- a; return a+a;",
         "let a = 21; let a = a; return a+a;"),
        ("let b = true; let bool a <- b; if a && b { return 42; } else { return 0; }",
         "let b = true; let bool a = b; if a && b { return 42; } else { return 0; }"),
        ("let a=1; let b=42; let i=0; while i<3 { let t <- a; set a <- b; set b <- t; set i=i+1; } return a;",
         "let a=1; let b=42; let i=0; while i<3 { let t = a; a = b; b = t; i=i+1; } return a;"),
        ("let a=42; let b=1; let i=0; while i<2 { let t <- a; set a <- b; set b <- t; set i=i+1; } return a;",
         "let a=42; let b=1; let i=0; while i<2 { let t = a; a = b; b = t; i=i+1; } return a;"),
        ("let a=1; let b=42; let i=0; while i<3 { let t <- a; set a <- b; set b <- t; set i=i+1; } return a+b-1;",
         "let a=1; let b=42; let i=0; while i<3 { let t = a; a = b; b = t; i=i+1; } return a+b-1;"),
        ("let a=42; let b=1; let i=0; while i<0 { let t <- a; set a <- b; set b <- t; set i=i+1; } return a;",
         "let a=42; let b=1; let i=0; while i<0 { let t = a; a = b; b = t; i=i+1; } return a;"),
    ] {
        let bytes = compile(&program(arrow)).expect(arrow);
        let expected = compile(&program(ordinary)).expect(ordinary);
        assert_eq!(bytes, expected, "{arrow}");
        let script = r#"
            const m = new WebAssembly.Module(require('node:fs').readFileSync(0));
            if (WebAssembly.Module.imports(m).length !== 0) throw Error('unexpected host import');
            if (WebAssembly.Module.exports(m).some(x => x.kind === 'memory'))
                throw Error('unexpected guest memory export');
            const i = new WebAssembly.Instance(m, {});
            if (i.exports.main() !== 42n || i.exports.panic_code.value !== 0)
                throw Error('wrong scalar result');
        "#;
        let mut child = Command::new("node").args(["-e", script])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("Node required");
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "{arrow}: {}", String::from_utf8_lossy(&result.stderr));
    }
}

#[test]
fn scalar_arrow_rhs_evaluated_once_and_failure_preserves_destination() {
    for (source, expected_trace) in [
        ("fnc rhs(): int { stdio.println(7); return 42; } pub fnc main(): int { let a = 0; set a <- rhs(); return a; }", "7\n"),
        ("fnc rhs(): int throws(Error) { stdio.println(7); throw Error(\"rhs\"); } pub fnc main(): int { let a = 42; try { set a <- rhs(); } catch (Error e) { return a; } return 0; }", "7\n"),
    ] {
        let bytes = compile(source).expect(source);
        let script = r#"
            const m = new WebAssembly.Module(require('node:fs').readFileSync(0));
            let trace = '';
            const allowed = {
                print_i64: v => { trace += String(v); },
                print_newline: () => { trace += '\n'; },
            };
            for (const {module,name,kind} of WebAssembly.Module.imports(m)) {
                if (module !== 'atto' || kind !== 'function' || !Object.hasOwn(allowed,name))
                    throw Error('unexpected host import: '+module+'.'+name);
            }
            const i = new WebAssembly.Instance(m, {atto: allowed});
            if (i.exports.main() !== 42n || i.exports.panic_code.value !== 0)
                throw Error('wrong scalar result after RHS evaluation');
            if (trace !== process.argv[1]) throw Error('wrong RHS trace: '+JSON.stringify(trace));
        "#;
        let mut child = Command::new("node").args(["-e", script, expected_trace])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("Node required");
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "{source}: {}", String::from_utf8_lossy(&result.stderr));
    }
}
