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
    let bytes=atto_compiler::compile(source).expect("closed named aliases must compile");
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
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
fn aliases_cannot_expand_closed_profile_or_grant_extra_exports() {
    let aliased=EXACT.replace("import span from","import span as start_span from").replace("using span(","using start_span(");
    for source in [
        aliased.replace("pkg \"core.telemetry\"","pkg \"other.module\""),
        aliased.replace("import span as","import bogus as"),
        aliased.replace("import span as start_span","import span as stdio"),
        aliased.replace("import sleep from","import sleep as start_span from"),
        aliased.replace("import span as start_span","import span as __span_new"),
        aliased.replace("pub suspends fnc main","pub fnc main"),
        aliased.replace("await sleep(1);","sleep(1); await sleep(1);"),
        aliased.replace("await sleep(1);","task { return 42; }; await sleep(1);"),
        format!("import extra from pkg \"other.module\";\n{aliased}"),
    ] { assert!(atto_compiler::compile(&source).is_err(),"{source}"); }
    let bytes=atto_compiler::compile(&aliased).unwrap();
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
}

#[test]
fn scoped_coroutine_guest_observes_release_before_next_instruction_and_timeout() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let headers = "import span from pkg \"core.telemetry\"; import sleep from pkg \"std.time\";";
    let source = format!(r#"{headers}
pub suspends fnc main(): int {{
  using span("outer") as outer {{
    using span("inner") as inner {{
      with timeout(2000) {{
        await sleep(1);
        inner.set_attribute("stage", "resumed");
        stdio.println("inside");
      }}
    }}
    stdio.println("inner_closed");
  }}
  stdio.println("outer_closed");
  using span("again") as again {{
    with timeout(2000) {{ await sleep(1); stdio.println("reacquired"); }}
  }}
  stdio.println("closed_again");
  return 0;
}}"#);
    let timed_out = format!(r#"{headers}
pub suspends fnc main(): int {{
  using span("timeout") as scope {{
    with timeout(1) {{ await sleep(2); stdio.println("unreachable"); }}
  }}
  return 0;
}}"#);
    let selected = source.replace("using span(\"outer\") as outer {", "do select fair over default: -> { using span(\"outer\") as outer {")
        .replace("stdio.println(\"outer_closed\");", "stdio.println(\"outer_closed\"); } end;");
    let selected_timeout = timed_out.replace("using span(\"timeout\") as scope {", "do select { default: -> { using span(\"timeout\") as scope {")
        .replace("return 0;", "} }; return 0;");
    // These two historical select forms were synchronous lexical blocks.
    // They must not emit guest code under the supervised detached contract.
    for text in [&selected, &selected_timeout] {
        let error=atto_compiler::compile(text).expect_err("legacy select must not emit Wasm");
        assert!(error.to_string().contains("supervised detached"), "{error}");
    }
    for (text, mode) in [(&source, "normal"), (&timed_out, "timeout")] {
        let bytes = atto_compiler::compile(text).expect("actual coroutine guest");
        let script = r#"
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const mode = process.argv[1];
const module = new WebAssembly.Module(readFileSync(0));
let instance, output = '', seen = 0;
const counts = () => {
  const view = new DataView(instance.exports.memory.buffer);
  return [Number(view.getBigInt64(56,true)), Number(view.getBigInt64(64,true))];
};
const expected = [
  ['inside',2,0], ['inner_closed',2,1], ['outer_closed',2,2],
  ['reacquired',3,2], ['closed_again',3,3],
];
instance = new WebAssembly.Instance(module, {atto: {
  print_str(p,n) { output += new TextDecoder('utf-8',{fatal:true}).decode(new Uint8Array(instance.exports.memory.buffer,p,n)); },
  print_i64(v) { output += String(v); },
  print_bool(v) { output += v ? 'true' : 'false'; },
  print_f64(v) { output += String(v); },
  print_newline() {
    assert.equal(mode,'normal','timeout must not reach its body continuation');
    assert.ok(seen < expected.length);
    const [marker,opens,closes] = expected[seen++];
    assert.equal(output,marker);
    assert.deepEqual(counts(),[opens,closes],'in-execution lifecycle observation');
    output = '';
  },
}});
if(mode === 'normal') {
  assert.equal(instance.exports.main(),0n);
  assert.equal(seen,expected.length);
  assert.deepEqual(counts(),[3,3]);
} else {
  assert.throws(() => instance.exports.main(),WebAssembly.RuntimeError);
  assert.equal(instance.exports.panic_code.value,7);
  assert.deepEqual(counts(),[1,1]);
  assert.equal(seen,0);
}
"#;
        let mut child = Command::new("node")
            .args(["--input-type=module","-e",script,mode])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("Node required for real guest execution");
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "{mode}: {}", String::from_utf8_lossy(&result.stderr));
    }
}


// This checks Duration typing/lowering only. The scoped v2 guest still has
// a virtual clock; successful compilation is not evidence of wall-clock sleep.
#[test]
fn scoped_timers_accept_duration_literals_and_typed_local_values() {
    let literal = EXACT.replace("timeout(2000)", "timeout(2s)")
        .replace("sleep(1)", "sleep(1000ms)");
    let typed = literal.replace("with timeout(2s)", "val budget: Duration = 2s; val delay: Duration = 1000ms; with timeout(budget)")
        .replace("sleep(1000ms)", "sleep(delay)");
    for source in [&literal, &typed] {
        let bytes = atto_compiler::compile(source).expect("Duration timer operand");
        assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
    }
    for source in [
        literal.replace("timeout(2s)", "timeout(true)"),
        literal.replace("sleep(1000ms)", "sleep(false)"),
        literal.replace("sleep(1000ms)", "sleep(9223372036854775807s)"),
        typed.replace("val delay: Duration = 1000ms", "val delay: Duration = 1000"),
        typed.replace("val delay: Duration = 1000ms", "val delay: int = 1000ms"),
    ] {
        assert!(atto_compiler::compile(&source).is_err(), "invalid timer or unit erasure emitted Wasm: {source}");
    }
}

#[test]
fn scoped_select_does_not_inline_detached_or_unlowered_arms() {
    assert!(atto_compiler::compile(EXACT).is_ok(), "ordinary scoped profile remains executable");
    let valid = EXACT.replace("await sleep(1);", "do select first { default: -> { await sleep(1); } };");
    let error=atto_compiler::compile(&valid).expect_err("obsolete inline select");
    assert!(error.to_string().contains("supervised detached"), "{error}");
    for body in ["return 7;", "return;", "break;", "continue;"] {
        let source=EXACT.replace("await sleep(1);", &format!("do select {{ default: -> {{ {body} }} }}; await sleep(1);"));
        assert!(atto_compiler::compile(&source).is_err(), "cross-boundary control: {source}");
    }
    for (from, to) in [
        ("do select first", "select first"),
        ("do select first", "do nb select first"),
        ("do select first", "do select<int> first"),
        ("default: -> { await sleep(1); }", "default: -> { await sleep(1); } default: -> { }"),
        ("default: -> { await sleep(1); }", "when await sleep(1): int v -> { } default: -> { await sleep(1); }"),
        ("default: -> { await sleep(1); }", "default: -> { await sleep(1); } when await sleep(1): int v -> { }"),
    ] {
        let bad = valid.replace(from, to);
        assert!(atto_compiler::compile(&bad).is_err(), "unexpected select admission: {bad}");
    }
}
