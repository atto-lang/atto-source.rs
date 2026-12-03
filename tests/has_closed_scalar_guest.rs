//! Narrow real compiler/guest qualification of contextual has fields.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};
const ROOT: &str = "define class Parcel as pub val int x = 42; pub val bool ready = true; end ";
fn source(arms: &str) -> String {
    format!("{ROOT}pub fnc main(): int {{ val p = new Parcel(); return match p over {arms} end; }}")
}
fn execute(src: &str, expected: i64) {
    let wasm = compile(src).unwrap_or_else(|e| panic!("{src}: {e}"));
    assert_eq!(wasm, compile(src).unwrap(), "deterministic compiler output");
    let js = format!(r#"
import assert from 'node:assert/strict';
import {{ readFileSync }} from 'node:fs';
const m = new WebAssembly.Module(readFileSync(0));
assert.deepEqual(WebAssembly.Module.imports(m), []);
const guest = new WebAssembly.Instance(m, {{}});
assert.equal(guest.exports.main(), {expected}n);
assert.equal(guest.exports.panic_code.value, 0);
console.log('HAS_COMPILED_WASM_GUEST_PASS');
"#);
    let mut child=Command::new("node").args(["--input-type=module","-e",&js])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let out=child.wait_with_output().unwrap();
    assert!(out.status.success(), "{src}: {}", String::from_utf8_lossy(&out.stderr));
    println!("{}",String::from_utf8_lossy(&out.stdout));
}
#[test]
fn actual_guests() {
    for (arms,want) in [
        ("has x -> 42",42),
        ("has (x: _, ready: is bool) -> 42",42),
        ("has (x: on 42, ready: on true) -> 42, on _ -> 0",42),
        ("has (x: on 41, ready: on true) -> 0, on _ -> 42",42),
        ("has (x: on 42, ready: on false) -> 0, on _ -> 42",42),
    ] { execute(&source(arms),want); }
    execute("pub fnc main(): int { return match 42 over on has -> has end; }",42);
}
#[test]
fn rejects_before_wasm() {
    for (arms,code) in [
        ("has (x: on 42, x: _) -> 42, on _ -> 0","E_DUPLICATE"),
        ("has missing -> 42","E_UNBOUND"),
        ("has (x: is bool) -> 42","E_TYPE"),
        ("has (x: on true) -> 42, on _ -> 0","E_TYPE"),
        ("has x -> 42, on _ -> 0","E_MATCH"),
        ("has (x: on 42) -> 42","E_MATCH"),
        ("has (x: on 42) when true -> 42, on _ -> 0","E_UNSUPPORTED"),
        ("has (x: has y) -> 42, on _ -> 0","E_UNSUPPORTED"),
    ] {
        let src=source(arms);
        assert_eq!(compile(&src).unwrap_err().code,code,"{src}");
    }
    let private=source("has x -> 42").replace("pub val int x","val int x");
    assert_eq!(compile(&private).unwrap_err().code,"E_PRIVATE");
    let mutable=source("has x -> 42").replace("val p =","let p =");
    assert_eq!(compile(&mutable).unwrap_err().code,"E_UNSUPPORTED");
}

#[test]
fn static_presence_has_no_additional_checked_allocation_sites() {
    use atto_compiler::compile_with_allocation_census;
    let has=source("has (x: _, ready: is bool) -> 42");
    let plain=format!("{ROOT}pub fnc main(): int {{ val p = new Parcel(); return 42; }}");
    let (_,a)=compile_with_allocation_census(&has).expect("checked straight-line has census");
    let (_,b)=compile_with_allocation_census(&plain).expect("checked baseline census");
    assert_eq!(a.allocations.len(),1);
    assert_eq!(a.allocations,b.allocations);
    assert_eq!(a.bytes,b.bytes);
    assert!(a.heap_enabled);
    println!("HAS_STATIC_CHECKED_ALLOCATION_CENSUS sites={} bytes={}",a.allocations.len(),a.bytes);
}
#[test]
fn legacy_switch_diagnostic_is_not_a_grammar_waiver() {
    let legacy=include_str!("fixtures/fail/34-match.atto");
    assert_eq!(compile(legacy).unwrap_err().code,"E_UNSUPPORTED");
    let malformed="pub fnc main(): int { switch 1 nonsense }";
    assert_eq!(compile(malformed).unwrap_err().code,"E_SYNTAX");
    execute("pub fnc main(): int { do switch 1 over case 1: return 42; default: return 0; end; }",42);
}

#[test]
fn stored_has_direct_arms_erase_to_the_same_compiled_guest() {
    for (descriptor, arms) in [
        ("has x", "selected -> 42"),
        ("has (x: _, ready: is bool)", "selected -> 42"),
        ("has (x: on 42, ready: on true)", "selected -> 42, on _ -> 0"),
        ("has (x: on 41, ready: on true)", "selected -> 0, on _ -> 42"),
    ] {
        let direct = source(&arms.replace("selected",descriptor));
        let stored = format!("const Pattern selected = {descriptor}; {}",source(arms));
        assert_eq!(compile(&stored).unwrap(),compile(&direct).unwrap());
        execute(&stored,42);
    }
    let alias = format!("const Pattern original = has x; const Pattern selected = original; {}",source("selected -> 42"));
    execute(&alias,42);
    let contextual = format!("const Pattern has = has x; {}",source("has -> 42"));
    execute(&contextual,42);
    let statement = format!("const Pattern selected = has x; {ROOT}pub fnc main(): int {{ val p = new Parcel(); match p over selected -> {{ return 42; }} end }}");
    execute(&statement,42);
}

#[test]
fn stored_has_rejects_wrapping_escape_shadowing_and_unimplemented_arrays() {
    for (src, code) in [
        (format!("const Pattern selected = has x; {}",source("on selected -> 42")),"E_PATTERN_TYPE"),
        (format!("const Pattern original = has x; const Pattern selected = on original; {}",source("selected -> 42")),"E_PATTERN_TYPE"),
        (format!("const Pattern selected = has x; {ROOT}pub fnc main(): int {{ val q = selected; return 42; }}"),"E_PATTERN_ESCAPE"),
        (format!("const Pattern selected = has x; {ROOT}pub fnc main(): int {{ val selected = 42; return 42; }}"),"E_PATTERN_ESCAPE"),
        (format!("const Pattern[] selected = [has x]; {}",source("selected -> 42")),"E_UNSUPPORTED"),
        (format!("const Pattern selected = has missing; {}",source("selected -> 42")),"E_UNBOUND"),
        (format!("const Pattern selected = has x; {}",source("selected when true -> 42, on _ -> 0")),"E_UNSUPPORTED"),
    ] {
        assert_eq!(compile(&src).unwrap_err().code,code,"{src}");
    }
}
