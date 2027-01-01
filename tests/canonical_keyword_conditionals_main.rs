use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn keyword_conditionals_and_existing_ternaries_execute() {
    for source in [
        "pub fnc main(): int { return if true then 42 else 7 fi; }",
        "pub fnc main(): int { return if false then 7 else 42 fi; }",
        "pub fnc main(): int { return if false then 7 elif true then 42 else 0 fi; }",
        "pub fnc main(): int { return if true then if false then 7 else 42 fi else 0 fi; }",
        "pub fnc main(): int { return true ? if false then 7 else 42 fi : 0; }",
        "pub fnc main(): int { return true ? 42 : 7; }",
        "pub fnc main(): int { if false do return 0; else\n if true do return 42; else return 1; fi\n fi }",
        "pub fnc main(): int { if false then return 0; else\n if true then return 42; else return 1; fi\n fi }",
        "pub fnc main(): int { if false do return 0; else if true do return 42; else return 1; fi }",
        "pub fnc main(): int { do if false then return 0; else\n if false do return 1; else return 42; fi\n fi }",
        "pub fnc main(): int { return false ? { return 7; } : { return 42; }; }",
        "pub fnc main(): int { val int x = true ? { return 40; } : { return 7; }; return x + 2; }",
        "pub fnc main(): int { do if true then return 42; else return 7; fi }",
        "pub fnc main(): int { do if false then return 7; elif true then return 42; else return 0; fi }",
        "pub fnc main(): int { do if false then return 7; fi return 42; }",
        "pub fnc main(): int { if false do return 7; else return 42; fi }",
        "pub fnc main(): int { if true { return 42; } else { return 7; } }",
        "pub fnc main(): int { if false { return 7; } else { return 42; } }",
        "pub fnc main(): int { if false { return 7; } return 42; }",
        "pub fnc main(): int { if false { return 7; } fi return 42; }",
        "pub fnc main(): int { do if true then if false { return 7; } fi return 42; }",
        "pub fnc main(): int { do if false then if true { return 7; } else return 42; fi return 0; }",
        "pub fnc main(): int { if false do if true { return 7; } elif true do return 42; else return 0; fi return 0; }",
        "pub fnc main(): int { do if true then if false { return 7; } elif true { return 42; } fi return 0; }",
        "pub fnc main(): int { val int x = 9223372036854775807; return if false then x + 1 else 42 fi; }",
    ] {
        let wasm = compile(source).unwrap_or_else(|err| panic!("{source}: {err:?}"));
        let mut child = Command::new("node")
            .args(["-e", "const fs=require('node:fs');const assert=require('node:assert/strict');(async()=>{const bytes=fs.readFileSync(0);assert.ok(WebAssembly.validate(bytes));const {instance}=await WebAssembly.instantiate(bytes,{atto:{}});assert.equal(instance.exports.main(),42n);if(instance.exports.panic_code)assert.equal(instance.exports.panic_code.value,0);})().catch(e=>{console.error(e);process.exitCode=1;});"])
            .stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("Node required");
        child.stdin.take().unwrap().write_all(&wasm).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{source}: {}", String::from_utf8_lossy(&output.stderr));
    }
}

#[test]
fn keyword_conditionals_reject_invalid_inputs() {
    for source in [
        "pub fnc main(): int { return if true then 42 fi; }",
        "pub fnc main(): int { if false do return 0; else\n if true do return 42; else return 1; fi }",
        "pub fnc main(): int { return if 1 then 42 else 7 fi; }",
        "pub fnc main(): int { return if true then 42 else false fi; }",
        "pub fnc main(): int { return if true then 42 else unknown_name fi; }",
        "pub fnc main(): int { do if 1 then return 42; else return 7; fi }",
        "pub fnc main(): int { do if true do return 42; fi }",
        "pub fnc main(): int { do if true then return 42; elif false do return 7; fi }",
        "pub fnc main(): int { if true do return 42; elif false then return 7; fi }",
        "pub fnc main(): int { return if true then 42 else 7; }",
    ] {
        assert!(compile(source).is_err(), "must reject: {source}");
    }
}

#[test]
fn value_arms_bind_names_on_wasm_and_javascript() {
    let dir = std::env::temp_dir().join(format!("atto-value-arms-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (at, source) in [
        "pub fnc main(): int { const int y = if true then const int a = 21; a * 2; else 0 fi; return y; }",
        "pub fnc main(): int { val int n = 2; return if n > 1 then val int m = n + 20; m * 2 - 2; else val int m = n; m fi; }",
        "pub fnc main(): int { return if false then 1 elif true then val b = 40; const c = b + 2; c else 0 fi; }",
        "pub fnc main(): int { return if false then 1 else val int a = if true then const int b = 6; b * 6 else 0 fi; a + 6; fi; }",
        "pub fnc main(): int { val string s = if true then val string t = \"two\"; t else \"one\" fi; return s eq \"two\" ? 42 : 1; }",
        "pure fnc pick(bool first): int { return if first then val int m = 41; m + 1; else 7 fi; } pub fnc main(): int { return pick(true); }",
    ].into_iter().enumerate() {
        let input = dir.join(format!("{at}.atto"));
        std::fs::write(&input, source).unwrap();
        for (flag, output) in [(None, format!("{at}.wasm")), (Some("--emit=js"), format!("{at}.mjs"))] {
            let output = dir.join(output);
            let built = Command::new(env!("CARGO_BIN_EXE_attoc")).args(flag).arg(&input).arg("-o").arg(&output).output().unwrap();
            assert!(built.status.success(), "{source} {flag:?}: {}", String::from_utf8_lossy(&built.stderr));
            let run = if flag.is_some() {
                "import(process.argv[1]).then(m=>process.exit(m.instantiate({}).exports.main()===42n?0:1))"
            } else {
                "WebAssembly.instantiate(require('node:fs').readFileSync(process.argv[1]),{atto:{}}).then(m=>process.exit(m.instance.exports.main()===42n?0:1))"
            };
            let ran = Command::new("node").args(["-e", run]).arg(&output).output().expect("Node required");
            assert!(ran.status.success(), "{source} {flag:?}: {}", String::from_utf8_lossy(&ran.stderr));
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn value_arms_refuse_mutable_bindings() {
    for source in [
        "pub fnc main(): int { return if true then let int a = 42; a else 0 fi; }",
        "pub fnc main(): int { return if true then val int a = 42; else 0 fi; }",
        "pub fnc main(): int { return if true then val int a = 42; a else a fi; }",
    ] {
        assert!(compile(source).is_err(), "{source}");
    }
}
