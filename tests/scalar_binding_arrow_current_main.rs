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
