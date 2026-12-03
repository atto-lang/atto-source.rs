//! Compiler-level test: real guest Wasm output, not a preview parser acceptance.
//! Execution/lifecycle remain unproven until Chromium runs at this exact SHA.

const EXACT: &str = include_str!("fixtures/pass/205-play-scoped-span.atto");

#[test]
fn exact_source_emits_webassembly() {
    let bytes = atto_compiler::compile(EXACT).expect("exact scoped span demo must compile");
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"), "must emit WebAssembly binary");
}

#[test]
fn aliased_imports_link_to_the_same_runtime_exports() {
    let source = r#"
import span as start_span from pkg "core.telemetry";
import sleep as delay from pkg "std.time";
pub suspends fnc main(): int {
  using start_span("alias") as s {
    with timeout(2000) {
      await delay(1);
      s.set_attribute("after", "resume");
    }
  }
  return 0;
}"#;
    assert!(atto_compiler::compile(source).is_ok());
}

#[test]
fn invalid_named_imports_rejected_inside_the_actual_scoped_profile() {
    for (source, expected) in [
        (EXACT.replace("pkg \"core.telemetry\"", "pkg \"other.module\""), "E_MODULE"),
        (EXACT.replace("import span from", "import bogus from"), "E_MODULE"),
        (EXACT.replace("import span from", "import span, span from"), "E_DUPLICATE"),
        (EXACT.replace("import span from", "import span as stdio from"), "E_DUPLICATE"),
    ] {
        let error = atto_compiler::compile(&source)
            .expect_err("bad import must not emit guest Wasm");
        assert_eq!(error.code, expected, "unexpected diagnostic for {source}");
    }
}

#[test]
fn scoped_profile_does_not_bypass_legacy_guards_or_effect_checks() {
    for source in [
        EXACT.replace("await sleep(1);", "sleep(1); await sleep(1);"),
        EXACT.replace("pub suspends fnc main", "pub fnc main"),
        EXACT.replace("await sleep(1);", "task { return 42; }; await sleep(1);"),
        EXACT.replace("await sleep(1);", "spawn Worker(); await sleep(1);"),
    ] {
        assert!(atto_compiler::compile(&source).is_err(),
            "unsafe or missing-effect syntax must never emit guest Wasm: {source}");
    }
    let normal = "pub fnc main(): int { return 6 * 7; }";
    assert!(atto_compiler::compile(normal).is_ok(),
        "legacy scalar compilation must be preserved");
}

#[test]
fn closed_profile_never_enables_other_package_imports_or_emission_modes() {
    assert_eq!(atto_compiler::library::expand(EXACT).unwrap(), EXACT);
    assert!(atto_compiler::compile_js(EXACT).is_err());
    assert!(atto_compiler::compile_function_coverage(EXACT).is_err());
    for source in [
        EXACT.replace("pub suspends", "pub"),
        EXACT.replace("with timeout(2000)", "with another(2000)"),
        EXACT.replace("pub suspends", "import bogus from pkg \"other.pkg\"; pub suspends"),
        EXACT.replace("return 0;", "import bogus from pkg \"other.pkg\"; return 0;"),
        EXACT.replace("import span from", "import span as main from"),
        EXACT.replace("import span from", "import span as __span_new from"),
        EXACT.replace("import sleep from pkg \"std.time\"", "import span as spare from pkg \"core.telemetry\""),
    ] {
        assert!(atto_compiler::compile(&source).is_err(), "{source}");
    }
    let ordinary = "import span from pkg \"core.telemetry\"; pub fnc main(): int { return 42; }";
    assert!(atto_compiler::library::expand(ordinary).is_err());
}

fn execute_scoped(source: &str, count: u32, output: &str, timeout: bool) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let bytes = atto_compiler::compile(source).unwrap_or_else(|e| panic!("{source}: {e}"));
    assert_eq!(bytes, atto_compiler::compile(source).unwrap());
    let js = format!(r#"
import assert from 'node:assert/strict';
import {{ readFileSync }} from 'node:fs';
const module = new WebAssembly.Module(readFileSync(0));
let guest;
let out = '';
const counts = () => {{
  const view = new DataView(guest.exports.memory.buffer);
  return [view.getBigInt64(56,true),view.getBigInt64(64,true)];
}};
const imports = {{
  print_i64: n => out += String(n),
  print_bool: b => out += String(Boolean(b)),
  print_str: (p,n) => {{
    assert.deepEqual(counts(), [{count}n,0n], 'spans still live at guest output');
    out += new TextDecoder().decode(new Uint8Array(guest.exports.memory.buffer,p,n));
  }},
  print_newline: () => out += '\n'
}};
for (const item of WebAssembly.Module.imports(module)) {{
  assert.equal(item.module,'atto'); assert.equal(item.kind,'function');
  assert.ok(Object.hasOwn(imports,item.name));
}}
guest = new WebAssembly.Instance(module,{{atto:imports}});
if ({timeout}) {{
  assert.throws(() => guest.exports.main(), WebAssembly.RuntimeError);
  assert.equal(guest.exports.panic_code.value,7);
}} else {{
  assert.equal(guest.exports.main(),0n);
  assert.equal(guest.exports.panic_code.value,0);
}}
assert.equal(out,{output:?});
assert.deepEqual(counts(),[{count}n,{count}n], 'all acquired spans closed');
console.log('SCOPED_GUEST_EXECUTED opens={count} closes={count} timeout={timeout}');
"#);
    let mut child=Command::new("node").args(["--input-type=module","-e",&js])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    let out=child.wait_with_output().unwrap();
    assert!(out.status.success(), "{source}: {}", String::from_utf8_lossy(&out.stderr));
    print!("{}",String::from_utf8_lossy(&out.stdout));
}

#[test]
fn compiled_guest_spans_survive_resume_and_close_on_timeout() {
    let nested = include_str!("fixtures/pass/206-play-nested-scoped-spans.atto");
    execute_scoped(EXACT,1,"span retained over suspension\n",false);
    execute_scoped(nested,2,"both spans alive\n",false);
    let aliases=EXACT.replace("import span from","import span as start_span from")
        .replace("import sleep from","import sleep as delay from")
        .replace("using span(","using start_span(").replace("await sleep(","await delay(");
    execute_scoped(&aliases,1,"span retained over suspension\n",false);
    execute_scoped(&EXACT.replace("sleep(1)","sleep(1999)"),1,"span retained over suspension\n",false);
    execute_scoped(&EXACT.replace("sleep(1)","sleep(2000)"),1,"",true);
    execute_scoped(&EXACT.replace("sleep(1)","sleep(2001)"),1,"",true);
    execute_scoped(&nested.replace("sleep(1)","sleep(1999)"),2,"both spans alive\n",false);
    execute_scoped(&nested.replace("sleep(1)","sleep(2000)"),2,"",true);
    execute_scoped(&nested.replace("with timeout(3000)","with timeout(1000)").replace("sleep(1)","sleep(1000)"),2,"",true);
    execute_scoped(&nested.replace("sleep(1)","sleep(-1)"),2,"",true);
}
