//! Real Rust/Wasm frontend compilation gates for canonical copy!! syntax.
//! Identity-free scalars and verified FLAT class copies compile to Wasm.
//! Nested mutable graph, Sendable, inheritance and actor-heap copies remain
//! fail closed until distinct proof and code-generation machinery exists.
use atto_compiler::compile;

fn wasm(source: &str) -> Vec<u8> {
    let bytes = compile(source).unwrap_or_else(|d| panic!("{source}: {d}"));
    assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
    assert_eq!(compile(source).unwrap(), bytes, "deterministic source lowering");
    bytes
}

#[test]
fn scalar_deep_copy_produces_real_wasm_bytes() {
    wasm("pub fnc main(): int { val x = 41; val y = copy!! x; return y + 1; }");
    wasm("pub fnc main(): int { return copy!! (42); }");
    assert_eq!(compile("pub fnc main(): int { return copy!!(42); }").unwrap_err().code,
        "E_BANG_KEYWORD_WHITESPACE");
}

#[test]
fn copy_bang_then_space_bang_is_not_the_deep_operator() {
    // The contiguous double-bang spelling is the deep operation; this
    // spaced spelling must remain shallow-copy of a logical negation.
    wasm("pub fnc main(): int { val flag = copy! !false; return flag ? 42 : 0; }");
}

#[test]
fn generated_flat_class_copier_emits_real_wasm_bytes() {
    wasm(include_str!("fixtures/pass/993-copy-doublebang-flat-class.atto"));
    wasm(include_str!("fixtures/pass/994-copy-doublebang-two-independent-class-copies.atto"));
    wasm(include_str!("fixtures/pass/995-copy-doublebang-flat-class-mixed-fields.atto"));
    wasm(include_str!("fixtures/pass/996-copy-doublebang-constructor-state.atto"));
    wasm(include_str!("fixtures/pass/997-copy-doublebang-private-state.atto"));
    wasm("define class Parcel as pub let int value = 1; end pub fnc main(): int { val q = copy!! (new Parcel()); return q.value; }");
}

#[test]
fn an_unverified_custom_copy_deep_method_fails_closed() {
    let src = include_str!("fixtures/fail/991-copy-doublebang-class-unproved.atto");
    let diagnostic = compile(src).expect_err("user copy_deep override is not yet verified");
    assert_eq!(diagnostic.code, "E_COPY_OVERRIDE", "{diagnostic}");
}

#[test]
fn copied_class_cannot_be_read_during_exclusive_mutable_loan() {
    let src = include_str!("fixtures/fail/996-copy-doublebang-exclusive-loan.atto");
    let diagnostic = compile(src).expect_err("cannot read an exclusive borrowed owner");
    assert_eq!(diagnostic.code, "E_BORROW", "{diagnostic}");
}

#[test]
fn nested_array_copy_fails_closed_before_codegen() {
    let source = include_str!("fixtures/fail/997-copy-doublebang-nested-array-no-runtime.atto");
    let diagnostic = compile(source).expect_err("Array<Array<int>> requires a checked allocation/index ABI");
    assert_eq!(diagnostic.code, "E_UNSUPPORTED_TYPE", "{diagnostic}");
}

#[test]
fn copy_deep_disallows_mut_qualifier_and_missing_operand() {
    let diagnostic = compile("pub fnc main(): int { val x = 1; return copy!! mut x; }").expect_err("mut qualifier is reserved for borrow!");
    assert_eq!(diagnostic.code, "E_SYNTAX");
    assert!(compile("pub fnc main(): int { return copy!!; }").is_err());
}

#[test]
fn separate_bangs_and_spelling_have_distinct_parsed_behavior() {
    // Flat class layouts have separate generated shallow/deep witnesses.
    let prefix = "define class Parcel as pub let int value = 1; end pub fnc main(): int { val p = new Parcel(); ";
    let shallow = format!("{prefix}val q = copy! p; return 0; }}");
    wasm(&shallow);
    let deep = format!("{prefix}val q = copy!! p; return q.value; }}");
    wasm(&deep);
}

#[test]
fn flat_shallow_copy_has_independent_root_and_distinct_witness() {
    wasm(include_str!("fixtures/pass/998-copy-shallow-flat-class.atto"));
    let rejected = include_str!("fixtures/fail/153-copy-noncopy-class.atto");
    assert_eq!(compile(rejected).unwrap_err().code, "E_COPY_OVERRIDE");
    let deep = rejected.replace("copy! parcel", "copy!! parcel");
    wasm(&deep);
}

#[test]
fn shallow_copy_cannot_read_exclusively_borrowed_owner() {
    let source = include_str!("fixtures/fail/996-copy-doublebang-exclusive-loan.atto")
        .replace("copy!! original", "copy! original");
    assert_eq!(compile(&source).unwrap_err().code, "E_BORROW");
}

#[test]
fn deep_copy_after_inferred_mutable_loan_end_is_accepted() {
    wasm(include_str!("fixtures/pass/field-loan-nll-copy-after-unused-mut.atto"));
    wasm(include_str!("fixtures/pass/field-loan-nll-copy-after-last-mut-use.atto"));
}

#[test]
fn verified_flat_copies_get_independent_direct_field_authority() {
    let prefix = "define class Boxed as pub let int n = 20; pub let int other = 0; end ";
    for op in ["copy!", "copy!!"] {
        let source = format!("{prefix}pub fnc main(): int {{ let mut a = new Boxed(); let mut b = {op} a; a.n = 21; b.n = 21; return a.n + b.n; }}");
        wasm(&source);
        let borrowed = format!("{prefix}pub fnc main(): int {{ let a = new Boxed(); let mut b = {op} a; val n = borrow! b.n; b.other = 22; return n + b.other; }}");
        wasm(&borrowed);
        let conflict = format!("{prefix}pub fnc main(): int {{ let a = new Boxed(); let mut b = {op} a; val n = borrow! b.n; b.n = 22; return n + b.n; }}");
        assert_eq!(compile(&conflict).unwrap_err().code, "E_BORROW");
        let fixed = format!("{prefix}pub fnc main(): int {{ let a = new Boxed(); const b = {op} a; b.n = 22; return a.n + b.n; }}");
        let readonly_error = if cfg!(feature = "local-owner-permissions") {
            "E_IMMUTABLE"
        } else {
            "E_OWNERSHIP"
        };
        assert_eq!(compile(&fixed).unwrap_err().code, readonly_error);
        wasm(&fixed.replace("const b", "val b"));
        let moved = format!("{prefix}pub fnc main(): int {{ let a = new Boxed(); let mut b = {op} a; let c = b; b.n = 22; return c.n; }}");
        assert_eq!(compile(&moved).unwrap_err().code, "E_MOVED");
    }
}

// Compile and execute distinguishable writes: a compile-only check with
// identical writes on both roots cannot detect an accidentally shared root.
#[test]
fn flat_copy_distinct_writes_execute_in_real_wasm() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let prefix = "define class Boxed as pub let int n = 20; pub let int other = 0; end ";
    for op in ["copy!", "copy!!"] {
        for body in [
            format!("let mut a = new Boxed(); let mut b = {op} a; a.n = 2; b.n = 40; return a.n + b.n;"),
            format!("let mut a = new Boxed(); let mut b = {op} a; let mut c = {op} b; a.n = 2; b.n = 10; c.n = 30; return a.n + b.n + c.n;"),
        ] {
            let source = format!("{prefix}pub fnc main(): int {{ {body} }}");
            let bytes = wasm(&source);
            let mut child = Command::new("node")
                .args(["-e", "const fs=require('node:fs');const assert=require('node:assert/strict');(async()=>{const bytes=fs.readFileSync(0);assert.ok(WebAssembly.validate(bytes));const {instance}=await WebAssembly.instantiate(bytes,{atto:{}});assert.equal(instance.exports.main(),42n);if(instance.exports.panic_code)assert.equal(instance.exports.panic_code.value,0);})().catch(e=>{console.error(e);process.exitCode=1;});"])
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
                .spawn().expect("Node required for real guest execution");
            child.stdin.take().unwrap().write_all(&bytes).unwrap();
            let result = child.wait_with_output().unwrap();
            assert!(result.status.success(), "{source}: {}", String::from_utf8_lossy(&result.stderr));
            assert!(result.stdout.is_empty() && result.stderr.is_empty());
        }
    }
}
