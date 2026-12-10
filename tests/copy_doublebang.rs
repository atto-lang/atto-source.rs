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
    wasm("pub fnc main(): int { return copy!!(42); }");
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
    // Both witnesses must be independently derived for the closed flat layout.
    let prefix = "define class Parcel as pub let int value = 1; end pub fnc main(): int { val p = new Parcel(); ";
    let shallow = format!("{prefix}val q = copy! p; return 0; }}");
    wasm(&shallow);
    let deep = format!("{prefix}val q = copy!! p; return q.value; }}");
    wasm(&deep);
}

#[test]
fn deep_copy_after_inferred_mutable_loan_end_is_accepted() {
    wasm(include_str!("fixtures/pass/field-loan-nll-copy-after-unused-mut.atto"));
    wasm(include_str!("fixtures/pass/field-loan-nll-copy-after-last-mut-use.atto"));
}

#[test]
fn shallow_copy_flat_root_and_live_loan_gate() {
    wasm(include_str!("fixtures/pass/998-copy-shallow-flat-class.atto"));
    assert_eq!(compile(include_str!("fixtures/fail/998-copy-shallow-exclusive-loan.atto")).unwrap_err().code, "E_BORROW");
    assert_eq!(compile(include_str!("fixtures/fail/153-copy-noncopy-class.atto")).unwrap_err().code, "E_COPY_OVERRIDE");
}
#[test]
fn shallow_copy_after_last_mutable_loan_use() {
    let source = include_str!("fixtures/pass/field-loan-nll-copy-after-last-mut-use.atto").replace("copy!! original","copy! original");
    wasm(&source);
}

#[test]
fn nested_immutable_leaf_copy_and_projection_boundaries() {
    wasm(include_str!("fixtures/pass/999-copy-immutable-leaf.atto"));
    assert_eq!(compile(include_str!("fixtures/fail/999-copy-nested-handle-escape.atto")).unwrap_err().code, "E_BORROW");
    assert_eq!(compile(include_str!("fixtures/fail/1000-copy-nested-mutable-unproved.atto")).unwrap_err().code, "E_UNSUPPORTED_TYPE");
    assert_eq!(compile(include_str!("fixtures/fail/1001-copy-nested-write.atto")).unwrap_err().code, "E_OWNERSHIP");
}

#[test]
fn closed_mutable_leaf_sharing_and_detachment() {
    wasm(include_str!("fixtures/pass/1002-copy-mutable-detachment.atto"));
    wasm(include_str!("fixtures/pass/1003-copy-mutable-deep.atto"));
    wasm(include_str!("fixtures/pass/1004-copy-mutable-third.atto"));
    assert_eq!(compile(include_str!("fixtures/fail/1005-copy-shared-source-write.atto")).unwrap_err().code, "E_COPY_READONLY");
    assert_eq!(compile(include_str!("fixtures/fail/1006-copy-shared-copy-write.atto")).unwrap_err().code, "E_COPY_READONLY");
    assert_eq!(compile(include_str!("fixtures/fail/1007-copy-shared-third-write.atto")).unwrap_err().code, "E_COPY_READONLY");
    assert_eq!(compile(include_str!("fixtures/fail/1008-copy-mutable-control-flow.atto")).unwrap_err().code, "E_COPY_UNPROVEN");
    assert_eq!(compile(include_str!("fixtures/fail/1009-copy-mutable-handle-escape.atto")).unwrap_err().code, "E_BORROW");
}

#[test]
fn lexical_copy_groups_restore_only_last_alias_authority() {
    wasm(include_str!("fixtures/pass/1010-copy-lexical-release.atto"));
    wasm(include_str!("fixtures/pass/1011-copy-lexical-third-release.atto"));
    wasm(include_str!("fixtures/pass/1012-copy-source-recovery-on-detach.atto"));
    assert_eq!(compile(include_str!("fixtures/fail/1013-copy-live-sibling-after-block.atto")).unwrap_err().code, "E_COPY_READONLY");
    assert_eq!(compile(include_str!("fixtures/fail/1014-copy-root-transfer.atto")).unwrap_err().code, "E_COPY_UNPROVEN");
    assert_eq!(compile(include_str!("fixtures/fail/1015-copy-root-take.atto")).unwrap_err().code, "E_COPY_UNPROVEN");
    assert_eq!(compile(include_str!("fixtures/fail/1016-copy-root-borrow.atto")).unwrap_err().code, "E_COPY_UNPROVEN");
    assert_eq!(compile(include_str!("fixtures/fail/1017-copy-root-rebind.atto")).unwrap_err().code, "E_COPY_UNPROVEN");
    assert_eq!(compile(include_str!("fixtures/fail/1018-copy-untracked-temp.atto")).unwrap_err().code, "E_COPY_UNPROVEN");
    assert_eq!(compile(include_str!("fixtures/fail/1019-copy-root-call-boundary.atto")).unwrap_err().code, "E_COPY_UNPROVEN");
}

#[test]
fn fixed_nested_slot_remains_fixed_on_shallow_and_deep_copy() {
    wasm(include_str!("fixtures/pass/1020-copy-fixed-slot.atto"));
    assert_eq!(compile(include_str!("fixtures/fail/1021-copy-fixed-slot-replace.atto")).unwrap_err().code, "E_COPY_READONLY_SLOT");
}

#[test]
fn bounded_fresh_tree_copy_and_transitive_authority() {
    wasm(include_str!("fixtures/pass/1022-copy-tree-detach.atto"));
    wasm(include_str!("fixtures/pass/1023-copy-tree-deep.atto"));
    wasm(include_str!("fixtures/pass/1024-copy-tree-release.atto"));
    assert_eq!(compile(include_str!("fixtures/fail/1025-copy-tree-source-write.atto")).unwrap_err().code, "E_COPY_READONLY");
    assert_eq!(compile(include_str!("fixtures/fail/1026-copy-tree-inner-replace.atto")).unwrap_err().code, "E_COPY_UNPROVEN");
    assert_eq!(compile(include_str!("fixtures/fail/1027-copy-tree-shared-inner-replace.atto")).unwrap_err().code, "E_COPY_READONLY");
    assert_eq!(compile(include_str!("fixtures/fail/1028-copy-tree-cycle.atto")).unwrap_err().code, "E_UNSUPPORTED_TYPE");
    assert_eq!(compile(include_str!("fixtures/fail/1029-copy-tree-depth.atto")).unwrap_err().code, "E_COPY_UNPROVEN");
}

#[test]
fn projected_exclusive_call_requires_unique_subtree_and_closed_effects() {
    wasm(include_str!("fixtures/pass/1030-copy-exclusive-call-detach.atto"));
    wasm(include_str!("fixtures/pass/1031-copy-exclusive-call-release.atto"));
    assert_eq!(compile(include_str!("fixtures/fail/1032-copy-exclusive-shared-source.atto")).unwrap_err().code, "E_COPY_READONLY");
    assert_eq!(compile(include_str!("fixtures/fail/1033-copy-exclusive-shared-copy.atto")).unwrap_err().code, "E_COPY_READONLY");
    assert_eq!(compile(include_str!("fixtures/fail/1034-copy-exclusive-missing-mut.atto")).unwrap_err().code, "E_BORROW");
    assert_eq!(compile(include_str!("fixtures/fail/1035-copy-exclusive-return-escape.atto")).unwrap_err().code, "E_COPY_UNPROVEN");
    assert_eq!(compile(include_str!("fixtures/fail/1036-copy-exclusive-nested-effect.atto")).unwrap_err().code, "E_COPY_UNPROVEN");
    assert_eq!(compile(include_str!("fixtures/fail/1037-copy-exclusive-unproved-callee.atto")).unwrap_err().code, "E_BORROW");
}

#[test]
fn explicit_mutable_method_receiver_requires_unique_subtree() {
    let defs = "define class Scores as pub let int n = 20; pub mut mtd adjust(int value): void { self.n = value; } end define class Person as pub let mut Scores scores = new Scores(); end";
    let setup = "let mut Person a = new Person(); let mut Person b = copy! a; let mut Person c = copy! b; b.scores = new Scores();";
    wasm(&format!("{defs} pub fnc main(): int {{ {setup} b.scores.adjust(22); return a.scores.n + b.scores.n + c.scores.n; }}"));
    for root in ["a", "c"] {
        let source = format!("{defs} pub fnc main(): int {{ {setup} {root}.scores.adjust(22); return b.scores.n; }}");
        assert_eq!(compile(&source).unwrap_err().code, "E_COPY_READONLY");
    }
}
#[test]
fn mutable_method_rejects_unproved_effects_and_argument_evaluation() {
    let bad = "define class Scores as pub let int n = 20; pub mut mtd adjust(int value): void { self.n = value; stdio.println(value); } end pub fnc main(): int { return 42; }";
    assert_eq!(compile(bad).unwrap_err().code, "E_COPY_UNPROVEN");
    let bad = "define class Scores as pub let int n = 20; pub mut mtd adjust(int value): void { self.n = value; } end fnc effect(): int { return 22; } pub fnc main(): int { let mut Scores a = new Scores(); a.adjust(effect()); return a.n; }";
    assert_eq!(compile(bad).unwrap_err().code, "E_COPY_UNPROVEN");
}

#[test]
fn fixed_array_field_candidate_requires_unique_indexed_receiver() {
    let defs = "define class Person as pub let mut Array<int> scores = Array.of(20, 3, 4); end";
    let setup = "let mut Person a = new Person(); let mut Person b = copy! a; let mut Person c = copy! b; b.scores = Array.of(10, 8, 9);";
    wasm(&format!("{defs} pub fnc main(): int {{ {setup} b.scores[0] = 22; return a.scores[0] + b.scores[0] + c.scores[0]; }}"));
    wasm(&format!("{defs} pub fnc main(): int {{ {setup} b.scores[-1] = 22; return b.scores[2]; }}"));
    for root in ["a", "c"] {
        let source = format!("{defs} pub fnc main(): int {{ {setup} {root}.scores[0] = 22; return b.scores[0]; }}");
        assert_eq!(compile(&source).unwrap_err().code, "E_COPY_READONLY");
    }
    let source = format!("{defs} pub fnc main(): int {{ {setup} return b.scores[3]; }}");
    assert_eq!(compile(&source).unwrap_err().code, "E_ARRAY_BOUNDS");
    let source = format!("{defs} pub fnc main(): int {{ {setup} b.scores = Array.of(1); return 0; }}");
    assert_eq!(compile(&source).unwrap_err().code, "E_COPY_UNPROVEN");
}

#[test]
fn fixed_scalar_map_candidate_independent_entries_and_shared_denial() {
    let direct = "pub fnc main(): int { let mut Map<string,int> a = {\"old\" => 1}; let mut Map<string,int> b = copy! a; a[\"left\"] = 20; b[\"right\"] = 22; if a.get(\"right\").is_some() then return 1; fi if b.get(\"left\").is_some() then return 2; fi return a.get(\"left\").unwrap()+b.get(\"right\").unwrap(); }";
    wasm(direct);
    let defs = "define class Person as pub let mut Map<string,int> scores = {\"old\" => 20}; pub let int age = 1; end";
    let setup = "let mut Person a = new Person(); let mut Person b = copy! a; a.age = 2;";
    wasm(&format!("{defs} pub fnc main(): int {{ {setup} return a.scores.get(\"old\").unwrap()+b.scores.get(\"old\").unwrap()+a.age; }}"));
    for root in ["a","b"] {
        let source = format!("{defs} pub fnc main(): int {{ {setup} {root}.scores[\"new\"] = 99; return 42; }}");
        assert_eq!(compile(&source).unwrap_err().code,"E_COPY_READONLY");
    }
    assert_eq!(compile("pub fnc main(): int { let mut Map<string,int> a = {\"x\" => 1}; return a.get(\"y\").unwrap(); }").unwrap_err().code,"E_COPY_UNPROVEN");
    assert_eq!(compile("pub fnc main(): int { let mut Map<string,int> a = {\"x\" => 1,\"x\" => 2}; return 42; }").unwrap_err().code,"E_DUPLICATE");
}

#[test]
fn exclusive_authority_cannot_be_shared_by_overloads() {
    let decl = "define class Scores as pub let int n = 20; end\n";
    let mutator = "fnc adjust(mut Scores s): void { s.n = 22; }\n";
    let same_arity = "fnc adjust(int x): int { return x; }\n";
    let main = "pub fnc main(): int { return 42; }";
    for pair in [
        format!("{mutator}{same_arity}"),
        format!("{same_arity}{mutator}"),
    ] {
        let diagnostic = compile(&format!("{decl}{pair}{main}")).unwrap_err();
        assert_eq!(diagnostic.code, "E_COPY_UNPROVEN");
        assert!(diagnostic.message.contains("unambiguous declaration"));
    }
    let different_arity = "fnc adjust(int x, int y): int { return x+y; }\n";
    wasm(&format!("{decl}{mutator}{different_arity}{main}"));
    let separate = "fnc other(int x): int { return x; }\n";
    wasm(&format!("{decl}{mutator}{separate}{main}"));
}

#[test]
fn selected_callable_identity_preserves_authority_under_reordering() {
    let defs = "define class Scores as pub let int n = 20; end\ndefine class Person as pub let mut Scores scores = new Scores(); end\n";
    let exclusive = "fnc adjust(mut Scores s): void { s.n = 22; }\n";
    let ordinary = "fnc adjust(int x, int y): int { return x+y; }\n";
    let body = "pub fnc main(): int { let mut Person a = new Person(); let mut Person b = copy! a; b.scores = new Scores(); adjust(mut b.scores); return adjust(a.scores.n,b.scores.n); }";
    for pair in [format!("{exclusive}{ordinary}"), format!("{ordinary}{exclusive}")] {
        let source = format!("{defs}{pair}{body}");
        let bytes = atto_compiler::compile(&source).expect("resolved exclusive and ordinary calls");
        assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
        assert_eq!(atto_compiler::compile(&source).unwrap(), bytes);
        let shared = source.replace("b.scores = new Scores(); ", "");
        assert_eq!(atto_compiler::compile(&shared).unwrap_err().code, "E_COPY_READONLY");
        let missing = source.replace("adjust(mut b.scores)", "adjust(b.scores)");
        assert_eq!(atto_compiler::compile(&missing).unwrap_err().code, "E_BORROW");
        let wrong = source.replace("adjust(a.scores.n,b.scores.n)", "adjust(mut a.scores.n,b.scores.n)");
        assert!(atto_compiler::compile(&wrong).is_err());
    }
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
fn verified_flat_copies_get_independent_direct_field_authority() {
    let prefix = "define class Boxed as pub let int n = 20; pub let int other = 0; end ";
    for op in ["copy!", "copy!!"] {
        let source = format!("{prefix}pub fnc main(): int {{ let a = new Boxed(); let b = {op} a; a.n = 21; b.n = 21; return a.n + b.n; }}");
        wasm(&source);
        let borrowed = format!("{prefix}pub fnc main(): int {{ let a = new Boxed(); let b = {op} a; val n = borrow! b.n; b.other = 22; return n + b.other; }}");
        wasm(&borrowed);
        let conflict = format!("{prefix}pub fnc main(): int {{ let a = new Boxed(); let b = {op} a; val n = borrow! b.n; b.n = 22; return n + b.n; }}");
        assert_eq!(compile(&conflict).unwrap_err().code, "E_BORROW");
        let fixed = format!("{prefix}pub fnc main(): int {{ let a = new Boxed(); val b = {op} a; b.n = 22; return a.n + b.n; }}");
        assert_eq!(compile(&fixed).unwrap_err().code, "E_OWNERSHIP");
        let moved = format!("{prefix}pub fnc main(): int {{ let a = new Boxed(); let b = {op} a; let c = b; b.n = 22; return c.n; }}");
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
            format!("let a = new Boxed(); let b = {op} a; a.n = 2; b.n = 40; return a.n + b.n;"),
            format!("let a = new Boxed(); let b = {op} a; let c = {op} b; a.n = 2; b.n = 10; c.n = 30; return a.n + b.n + c.n;"),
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
