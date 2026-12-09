use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

fn execute(source: &str, oracle: &str) {
    execute_profile(source, oracle, compile);
}

fn execute_profile(source: &str, oracle: &str,
                   compiler: fn(&str) -> Result<Vec<u8>, atto_compiler::Diagnostic>) {
    let guest = compiler(source).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(guest, compiler(source).expect("deterministic artifact"));
    let harness = format!(r#"
import assert from 'node:assert/strict';
import {{ readFileSync }} from 'node:fs';
import {{ createScopedTelemetry }} from './runtime/scoped-telemetry.mjs';

const telemetry = createScopedTelemetry();
let beginCalls = 0;
let endCalls = 0;
let rejectNext = false;
const endedTokens = [];
const module = new WebAssembly.Module(readFileSync(0));
const instance = new WebAssembly.Instance(module, {{ atto: {{
  ...telemetry.imports,
  trace_span_begin: (offset, length) => {{
    beginCalls++;
    if (rejectNext) {{ rejectNext = false; return 0n; }}
    return telemetry.imports.trace_span_begin(offset, length);
  }},
  trace_span_end: (token) => {{
    endCalls++;
    endedTokens.push(token);
    telemetry.imports.trace_span_end(token);
  }},
  print_i64: () => {{}},
  print_newline: () => {{
    telemetry.setEnabled(false);
    const gate = instance.exports.__atto_telemetry_enabled_v1;
    if (gate) gate.value = 0;
  }},
}} }});
if (instance.exports.memory) telemetry.bindMemory(instance.exports.memory);
const run = () => telemetry.invoke(instance.exports.main);
{oracle}
"#);
    let mut child = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["--input-type=module", "-e", &harness])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Node executes the compiler-emitted Wasm");
    child.stdin.take().unwrap().write_all(&guest).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}

#[test]
fn nested_scope_closes_lifo_on_return_even_if_the_host_disables_recording() {
    execute(r#"
pub fnc main(): int {
  using telemetry.span("checkout") as outer {
    using telemetry.span("payment") as inner {
      stdio.println(0);
      return 42;
    }
  }
  return 1;
}
"#,
    r#"
assert.equal(run(), 42n);
assert.deepEqual(telemetry.drain(), {completed: [], active: 0, dropped: 0});
telemetry.setEnabled(true);
assert.equal(run(), 42n);
const receipt = telemetry.drain();
assert.deepEqual(receipt.completed.map(s => s.operation), ['payment', 'checkout']);
const [child, parent] = receipt.completed;
assert.equal(child.parentId, parent.id);
assert.equal(parent.parentId, 0n);
assert.notEqual(child.site, parent.site);
assert.equal(child.disposition, 'closed');
assert.equal(parent.disposition, 'closed');
assert.equal(receipt.active, 0);
assert.equal(receipt.dropped, 0);
assert.equal(run(), 42n);
assert.deepEqual(telemetry.drain(), {completed: [], active: 0, dropped: 0});
"#);
}

#[test]
fn fallthrough_and_guest_exception_use_the_same_scope_cleanup() {
    execute(r#"
fnc fail(): int {
  using telemetry.span("failure") as failed {
    throw Error("ordinary");
  }
  return 1;
}
pub fnc main(): int {
  using telemetry.span("fallthrough") as finished {}
  try { return fail(); }
  catch (Error e) { return 42; }
}
"#,
    r#"
telemetry.setEnabled(true);
assert.equal(run(), 42n);
const { completed, active, dropped } = telemetry.drain();
assert.deepEqual(completed.map(s => [s.operation, s.parentId, s.disposition]), [
  ['fallthrough', 0n, 'closed'], ['failure', 0n, 'closed'],
]);
assert.equal(active, 0);
assert.equal(dropped, 0);
"#);
}

#[test]
fn option_propagation_closes_the_scope_before_returning_none() {
    execute(r#"
fnc read(): Option<int> { return None; }
fnc compute(): Option<int> {
  using telemetry.span("propagation") as scope {
    val value: int = read()?;
    return Some(value + 1);
  }
  return Some(1);
}
pub fnc main(): int {
  match compute() over
    on Some(value) -> { return value; }
    on None -> { return 42; }
  end
}
"#,
    r#"
telemetry.setEnabled(true);
assert.equal(run(), 42n);
const { completed, active, dropped } = telemetry.drain();
assert.deepEqual(completed.map(s => [s.operation, s.disposition]), [['propagation', 'closed']]);
assert.equal(active, 0);
assert.equal(dropped, 0);
"#);
}

#[test]
fn fatal_wasm_trap_retires_host_scope_and_preserves_panic() {
    execute(r#"
fnc overflow(int input): int {
  using telemetry.span("overflow") as failed {
    return input + 1;
  }
  return 0;
}
pub fnc main(): int { return overflow(9223372036854775807); }
"#,
    r#"
telemetry.setEnabled(true);
assert.throws(run, WebAssembly.RuntimeError);
assert.equal(instance.exports.panic_code.value, 1);
const { completed, active, dropped } = telemetry.drain();
assert.deepEqual(completed.map(s => [s.operation, s.disposition]), [['overflow', 'abandoned']]);
assert.equal(active, 0);
assert.equal(dropped, 0);
"#);
}

#[test]
fn span_alias_cannot_escape_or_shadow_an_existing_binding() {
    for body in [
        r#"using telemetry.span("test") as scope { return scope; } return 0;"#,
        r#"using telemetry.span("test") as scope { val scope = 1; } return 0;"#,
        r#"val scope = 1; using telemetry.span("test") as scope {} return 0;"#,
        r#"using telemetry.span("test") as scope { scope.close_scope(); } return 0;"#,
    ] {
        let source = format!("pub fnc main(): int {{ {body} }}");
        let denied = compile(&source).expect_err("opaque scope handle");
        assert_eq!(denied.code, "E_TELEMETRY_ALIAS", "{denied}");
    }
}

#[test]
fn zero_token_skips_host_end_but_admitted_tokens_close_on_mask_change() {
    execute(r#"
pub fnc main(): int {
  using telemetry.span("outer") as parent {
    using telemetry.span("inner") as child {
      stdio.println(0);
      return 42;
    }
  }
  return 0;
}
"#,
    r#"
assert.equal(run(), 42n);
assert.equal(beginCalls, 2);
assert.equal(endCalls, 0);
assert.deepEqual(telemetry.drain(), {completed: [], active: 0, dropped: 0});

telemetry.setEnabled(true);
rejectNext = true;
assert.equal(run(), 42n);
assert.equal(beginCalls, 4);
assert.equal(endCalls, 1);
let receipt = telemetry.drain();
assert.deepEqual(receipt.completed.map(s => [s.operation, s.parentId]), [['inner', 0n]]);
assert.equal(receipt.active, 0);
assert.equal(receipt.dropped, 0);
assert.ok(endedTokens.every(token => token !== 0n));

telemetry.setEnabled(true);
assert.equal(run(), 42n);
assert.equal(beginCalls, 6);
assert.equal(endCalls, 3);
receipt = telemetry.drain();
assert.deepEqual(receipt.completed.map(s => s.operation), ['inner', 'outer']);
assert.deepEqual(endedTokens.slice(-2), receipt.completed.map(s => s.id));
assert.equal(receipt.active, 0);
assert.equal(receipt.dropped, 0);
assert.ok(endedTokens.every(token => token !== 0n));
"#);
}

#[test]
fn opt_in_guest_gate_skips_both_imports_and_latches_admitted_cleanup() {
    execute_profile(r#"
pub fnc main(): int {
  using telemetry.span("outer") as parent {
    stdio.println(0);
    using telemetry.span("inner") as child { return 42; }
  }
  return 0;
}
"#, r#"
const gate = instance.exports.__atto_telemetry_enabled_v1;
assert.ok(gate instanceof WebAssembly.Global);
assert.equal(gate.value, 0);
telemetry.setEnabled(true);
assert.equal(run(), 42n);
assert.equal(beginCalls, 0);
assert.equal(endCalls, 0);
assert.deepEqual(telemetry.drain(), {completed: [], active: 0, dropped: 0});
gate.value = 1;
telemetry.setEnabled(true);
assert.equal(run(), 42n);
assert.equal(gate.value, 0);
assert.equal(beginCalls, 1);
assert.equal(endCalls, 1);
const receipt = telemetry.drain();
assert.deepEqual(receipt.completed.map(s => s.operation), ['outer']);
assert.equal(receipt.active, 0);
assert.equal(receipt.dropped, 0);
assert.equal(run(), 42n);
assert.equal(beginCalls, 1);
assert.equal(endCalls, 1);
"#, atto_compiler::compile_scoped_telemetry_gated);
}

#[test]
fn opt_in_gate_rejects_uninstrumented_program_and_preserves_legacy_profile() {
    assert!(atto_compiler::compile_scoped_telemetry_gated(
        "pub fnc main(): int { return 42; }").is_err());
    execute("pub fnc main(): int { using telemetry.span(\"x\") as s { return 42; } return 0; }",
        r#"assert.equal(instance.exports.__atto_telemetry_enabled_v1, undefined);
assert.equal(run(), 42n);"#);
}

#[test]
fn stripped_profile_removes_trace_imports_and_preserves_return_and_stdio() {
    execute_profile(r#"
fnc inner(int input): int {
  using telemetry.span("inner") as scope {
    stdio.println(input);
    return input + 1;
  }
  return 0;
}
pub fnc main(): int {
  using telemetry.span("outer") as scope { return inner(41); }
  return 0;
}
"#, r#"
const imports = WebAssembly.Module.imports(module);
assert.ok(imports.some(i => i.name === 'print_i64'));
assert.ok(imports.some(i => i.name === 'print_newline'));
assert.ok(imports.every(i => !i.name.startsWith('trace_span_')));
assert.equal(instance.exports.__atto_telemetry_enabled_v1, undefined);
telemetry.setEnabled(true);
assert.equal(run(), 42n);
assert.equal(beginCalls, 0);
assert.equal(endCalls, 0);
assert.deepEqual(telemetry.drain(), {completed: [], active: 0, dropped: 0});
let printed = [];
const plain = new WebAssembly.Instance(module, {atto: {
  print_i64: value => printed.push(value), print_newline: () => {},
}});
assert.equal(plain.exports.main(), 42n);
assert.deepEqual(printed, [41n]);
"#, atto_compiler::compile_scoped_telemetry_stripped);
}

#[test]
fn stripped_profile_keeps_exception_and_trap_semantics() {
    execute_profile(r#"
fnc fail(): int {
  using telemetry.span("failure") as scope { throw Error("ordinary"); }
  return 1;
}
pub fnc main(): int {
  try { return fail(); } catch (Error e) { return 42; }
}
"#, r#"
assert.ok(WebAssembly.Module.imports(module).every(i => !i.name.startsWith('trace_span_')));
const plain = new WebAssembly.Instance(module, {});
assert.equal(plain.exports.main(), 42n);
assert.equal(plain.exports.panic_code.value, 0);
"#, atto_compiler::compile_scoped_telemetry_stripped);
    execute_profile(r#"
fnc overflow(int input): int {
  using telemetry.span("overflow") as scope { return input + 1; }
  return 0;
}
pub fnc main(): int { return overflow(9223372036854775807); }
"#, r#"
const plain = new WebAssembly.Instance(module, {});
assert.throws(() => plain.exports.main(), WebAssembly.RuntimeError);
assert.equal(plain.exports.panic_code.value, 1);
"#, atto_compiler::compile_scoped_telemetry_stripped);
}

#[test]
fn stripped_profile_does_not_bypass_scope_checks() {
    for body in [
        r#"using telemetry.span("x") as scope { return scope; } return 0;"#,
        r#"using telemetry.span("x") as scope { val scope = 1; } return 0;"#,
    ] {
        let source = format!("pub fnc main(): int {{ {body} }}");
        let error = atto_compiler::compile_scoped_telemetry_stripped(&source).unwrap_err();
        assert_eq!(error.code, "E_TELEMETRY_ALIAS");
    }
    assert!(atto_compiler::compile_scoped_telemetry_stripped(
        "pub fnc main(): int { return 42; }").is_err());
}


// Test-only parser for the emitted code section, not an opcode byte scan.
// Single-source-function fixtures have their main body after helper bodies.
fn last_body_instructions(bytes: &[u8]) -> &[u8] {
    fn read_leb(bytes: &[u8], cursor: &mut usize) -> usize {
        let mut value = 0usize;
        for shift in (0..35).step_by(7) {
            let b = bytes[*cursor];
            *cursor += 1;
            value |= usize::from(b & 127) << shift;
            if b & 128 == 0 { return value; }
        }
        panic!("oversized section length")
    }
    let mut cursor = 8;
    while cursor < bytes.len() {
        let id = bytes[cursor];
        cursor += 1;
        let len = read_leb(bytes, &mut cursor);
        let end = cursor + len;
        if id != 10 { cursor = end; continue; }
        let count = read_leb(bytes, &mut cursor);
        assert!(count > 0);
        let mut last = &bytes[0..0];
        for _ in 0..count {
            let size = read_leb(bytes, &mut cursor);
            last = &bytes[cursor..cursor + size];
            cursor += size;
        }
        assert_eq!(cursor, end);
        let mut first = 0;
        let groups = read_leb(last, &mut first);
        for _ in 0..groups {
            read_leb(last, &mut first);
            first += 1; // scalar valtype
        }
        return &last[first..];
    }
    panic!("missing code section")
}

#[test]
fn scalar_leaf_stripping_removes_scope_and_function_unwind_instructions() {
    let wrapped = r#"
pub fnc main(): int {
  using telemetry.span("outer") as parent {
    using telemetry.span("inner") as child { return 42; }
  }
  return 0;
}
"#;
    let plain = "pub fnc main(): int { { { return 42; } } return 0; }";
    let stripped = atto_compiler::compile_scoped_telemetry_stripped(wrapped).unwrap();
    let ordinary = compile(plain).unwrap();
    assert_eq!(last_body_instructions(&stripped), last_body_instructions(&ordinary),
        "main instructions must match source without scopes; locals/data are excluded");
    execute_profile(wrapped, r#"
assert.equal(WebAssembly.Module.imports(module).length, 0);
assert.equal(new WebAssembly.Instance(module, {}).exports.main(), 42n);
"#, atto_compiler::compile_scoped_telemetry_stripped);
}

#[test]
fn scalar_leaf_stripping_preserves_ordinary_cleanup() {
    let source = r#"
pub fnc main(): int {
  using telemetry.span("outer") as scope {
    try { return 42; } finally { stdio.println(7); }
  }
  return 0;
}
"#;
    execute_profile(source, r#"
let printed = [];
const plain = new WebAssembly.Instance(module, {atto: {
  print_i64: n => printed.push(n), print_newline: () => {},
}});
assert.equal(plain.exports.main(), 42n);
assert.deepEqual(printed, [7n]);
assert.ok(WebAssembly.Module.imports(module).every(i => !i.name.startsWith('trace_span_')));
"#, atto_compiler::compile_scoped_telemetry_stripped);
}


#[test]
fn scalar_only_stripping_removes_locals_data_eh_and_stale_import_names() {
    let wrapped = r#"pub fnc main(): int {
      using telemetry.span("unused diagnostic literal") as outer {
        using telemetry.span("another diagnostic literal") as inner { return 42; }
      }
      return 0;
    }"#;
    let plain = "pub fnc main(): int { { { return 42; } } return 0; }";
    let stripped = atto_compiler::compile_scoped_telemetry_stripped(wrapped).unwrap();
    let ordinary = compile(plain).unwrap();
    assert_eq!(stripped, ordinary, "whole artifact equality in closed scalar fixture");
    execute_profile(wrapped, r#"
assert.equal(WebAssembly.Module.imports(module).length, 0);
assert.equal(instance.exports.memory, undefined);
assert.equal(new WebAssembly.Instance(module, {}).exports.main(), 42n);
"#, atto_compiler::compile_scoped_telemetry_stripped);
}

#[test]
fn scalar_local_compaction_preserves_interleaved_application_bindings() {
    let wrapped = r#"pub fnc main(): int {
      val int x = 40;
      using telemetry.span("unused") as scope {
        val int y = x + 2;
        return y;
      }
      return 0;
    }"#;
    let plain = r#"pub fnc main(): int {
      val int x = 40;
      { val int y = x + 2; return y; }
      return 0;
    }"#;
    assert_eq!(atto_compiler::compile_scoped_telemetry_stripped(wrapped).unwrap(),
               compile(plain).unwrap());
    execute_profile(wrapped, r#"
assert.equal(new WebAssembly.Instance(module, {}).exports.main(), 42n);
"#, atto_compiler::compile_scoped_telemetry_stripped);
}


#[test]
fn checked_trace_inventory_is_deterministic_and_keeps_same_name_sites_distinct() {
    use atto_compiler::{compile_scoped_telemetry_inventory, scoped_trace_inventory::ScopedTraceSite};
    let source = r#"
pub fnc main(): int {
  using telemetry.span("same") as outer {
    using telemetry.span("same") as inner { }
    using telemetry.span("same") as sibling { return 42; }
  }
  return 0;
}
"#;
    let result = compile_scoped_telemetry_inventory(source).unwrap();
    assert_eq!(result, compile_scoped_telemetry_inventory(source).unwrap());
    assert_eq!(result.artifact, atto_compiler::compile_scoped_telemetry_gated(source).unwrap());
    assert_eq!(result.sites, vec![
        ScopedTraceSite { function_index: 0, site_ordinal: 0, parent_ordinal: None },
        ScopedTraceSite { function_index: 0, site_ordinal: 1, parent_ordinal: Some(0) },
        ScopedTraceSite { function_index: 0, site_ordinal: 2, parent_ordinal: Some(0) },
    ]);
    let invalid = r#"pub fnc main(): int {
      using telemetry.span("same") as scope { return scope; } return 0;
    }"#;
    assert!(compile_scoped_telemetry_inventory(invalid).is_err());
}


#[test]
fn inventory_records_actual_scalar_specialization_lineage() {
    use atto_compiler::compile_scoped_telemetry_inventory;
    let source = r#"
fnc identity<T>(T input): T {
  using telemetry.span("same") as scope { return input; }
  return input;
}
pub fnc main(): int {
  val x = identity<int>(42);
  val y = identity<bool>(true);
  if y { return x; }
  return 0;
}
"#;
    let result = compile_scoped_telemetry_inventory(source).unwrap();
    assert_eq!(result, compile_scoped_telemetry_inventory(source).unwrap());
    assert_eq!(result.artifact, atto_compiler::compile_scoped_telemetry_gated(source).unwrap());
    assert_eq!(result.generic_instances.len(), 2);
    let mut types = Vec::new();
    for entry in &result.generic_instances {
        assert_eq!(entry.origin.template_name, "identity");
        assert_eq!(entry.origin.template_ordinal, 0);
        assert_eq!(entry.origin.type_arguments.len(), 1);
        types.push(entry.origin.type_arguments[0].as_str());
        let sites: Vec<_> = result.sites.iter()
            .filter(|s| s.function_index == entry.function_index).collect();
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].site_ordinal, 0);
        assert_eq!(sites[0].parent_ordinal, None);
    }
    types.sort_unstable();
    assert_eq!(types, vec!["bool", "int"]);
}
