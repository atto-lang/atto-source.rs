//! Restricted source-compiled List<int> match tests.
//! A real guest run additionally requires the Node Wasm execution harness.
use atto_compiler::{compile,lexer,list_pattern_guest};
use atto_compiler::check::{TExpr, TStmt};
const BASE: &str=include_str!("fixtures/pass/list-pattern-rest-60.atto");
fn rejection(source:&str,expected:&str){
    let err=compile(source).expect_err("unsupported source MUST NOT emit wasm");
    assert_eq!(err.code,expected,"{source}: {err:?}");
}
#[test]
fn checked_heap_ir_is_produced_by_actual_compiler(){
    let tokens=lexer::lex(BASE).unwrap();
    let program=list_pattern_guest::try_lower(&tokens).unwrap().unwrap();
    assert!(program.heap);
    assert_eq!(program.funcs.len(),1);
    assert_eq!(program.funcs[0].locals.len(),1);
    let bytecode=compile(BASE).expect("a checked narrow List source compiles to actual Wasm");
    assert!(bytecode.len()>40);
    assert!(bytecode.starts_with(b"\0asm"));
}
#[test]
fn other_compiled_guests_still_emit_wasm(){
    for src in [
        include_str!("fixtures/pass/list-pattern-guard-once-0.atto"),
        include_str!("fixtures/pass/list-pattern-infix-30.atto"),
        include_str!("fixtures/pass/list-pattern-anchored-no-match-7.atto"),
        include_str!("fixtures/pass/list-pattern-full-width-1.atto"),
        include_str!("fixtures/pass/list-pattern-leftmost-3.atto"),
        include_str!("fixtures/pass/list-pattern-max-length-32.atto"),
        include_str!("fixtures/pass/list-pattern-standalone-rest-11.atto"),
        include_str!("fixtures/pass/list-pattern-empty-list-9.atto"),
        include_str!("fixtures/pass/list-pattern-empty-rest-13.atto"),
    ] {
        let result=compile(src).expect("bounded guest match source");
        assert!(result.starts_with(b"\0asm"));
    }
}
#[test]
fn rejects_other_types_and_nonexistent_bindings(){
    rejection(&BASE.replace("is int as val b","is bool as val b"),"E_UNSUPPORTED");
    rejection(&BASE.replace("is int as val b","is int as val a"),"E_PATTERN_BINDING");
    rejection(&BASE.replace("a + b + c","a + missing + c"),"E_PATTERN_BINDING");
    // Captures are arm-local; the independent wildcard fallback cannot use a.
    rejection(&BASE.replace("on _ -> 0", "on _ -> a"),"E_PATTERN_BINDING");
    let guarded=include_str!("fixtures/pass/list-pattern-guard-once-0.atto");
    rejection(&guarded.replace("when a > 0","when missing > 0"),"E_PATTERN_BINDING");
    rejection(&BASE.replace("on List.of(...,","on List.of(..., ...,"),
        "E_PATTERN_SOURCE");
}
#[test]
fn rejects_bad_constructor_and_unverified_patterns(){
    rejection(&BASE.replace("List.of(10, 20, 30, 40, 50)",
        "List.of(10, 20,)"),"E_PATTERN_SOURCE");
    rejection(&BASE.replace("..., is int as val a",
        "...(2 of bool), is int as val a"),"E_UNSUPPORTED");
    rejection(&BASE.replace("on List.of(..., is int as val a",
        "on List.of(..., pattern.of<int>(\"...\"), is int as val a"),"E_UNSUPPORTED");
    rejection(&BASE.replace("val items: List<int>","let items: List<int>"),
        "E_UNSUPPORTED");
}
#[test]
fn oversize_sequences_are_rejected_before_artifact(){
    let source=BASE.replace("10, 20, 30, 40, 50",
        &(0..33).map(|v|v.to_string()).collect::<Vec<_>>().join(", "));
    rejection(&source,"E_PATTERN_BUDGET");
}
#[test]
fn scalar_match_compiler_does_not_acquire_list_privileges(){
    let program="pub fnc main(): int { return match 1 over on 1 -> 42, default -> 0, end }";
    let out=compile(program).expect("existing scalar match must remain valid");
    assert!(out.starts_with(b"\0asm"));
}

#[test]
fn signed_minimum_and_empty_list_shape_are_exact() {
    let minimum=BASE.replace("10, 20, 30, 40, 50",
        "-9223372036854775808, 20, 30, 40, 50");
    assert!(compile(&minimum).unwrap().starts_with(b"\0asm"));
    rejection(&BASE.replace("10, 20, 30, 40, 50",
        "9223372036854775808, 20, 30, 40, 50"),"E_INTEGER_RANGE");
    let empty=BASE.replace("10, 20, 30, 40, 50","")
        .replace("..., is int as val a, is int as val b, is int as val c, ...",
            "...");
    rejection(&empty,"E_PATTERN_BINDING");
}

#[test]
fn fixed_atom_budget_applies_after_removing_rest_wildcards() {
    const OLD: &str =
        "on List.of(..., is int as val a, is int as val b, is int as val c, ...) -> a + b + c,";
    assert!(BASE.contains(OLD), "budget test must rewrite the actual fixture");

    // Exactly 16 fixed atoms are legal even when the shorter subject
    // makes the first arm impossible; falling to default remains safe.
    let max_valid = (0..16).map(|_| "is int").collect::<Vec<_>>().join(", ");
    let valid = BASE.replace(OLD, &format!("on List.of({max_valid}) -> 1,"));
    assert!(compile(&valid).is_ok(), "boundary at fixed atom budget");

    // There are no rests here, so a token limit of MAX_FIXED + 2 would
    // accidentally admit 17/18 fixed atoms. The typed IR limit is 16.
    for count in [17, 18, 19] {
        let parts = (0..count).map(|_| "is int").collect::<Vec<_>>().join(", ");
        let invalid = BASE.replace(OLD, &format!("on List.of({parts}) -> 1,"));
        rejection(&invalid, "E_PATTERN_BUDGET");
    }
}

#[test]
fn reserved_names_and_adjacent_rests_fail_before_guest_artifact() {
    let bad_subject = BASE.replace("val items: List<int>", "val match: List<int>")
        .replace("match<int> items over", "match<int> match over");
    rejection(&bad_subject, "E_RESERVED");

    let bad_binder = BASE.replace("is int as val a", "is int as val return")
        .replace("a + b + c", "return + b + c");
    rejection(&bad_binder, "E_RESERVED");

    // Adjacent rests are malformed even if they occur after a fixed atom.
    for pat in ["..., ..., is int as val a",
                "is int as val a, ..., ..."] {
        let source = BASE.replace("..., is int as val a", pat);
        rejection(&source, "E_PATTERN_SOURCE");
    }

    let interior = BASE.replace("is int as val b, is int as val c",
        "is int as val b, ..., is int as val c");
    assert!(compile(&interior).unwrap().starts_with(b"\0asm"));
}

#[test]
fn empty_list_and_standalone_rest_use_checked_guest_representation() {
    let empty = r#"
        pub fnc main(): int {
          val items: List<int> = List.of();
          return match<int> items over
            on List.of() -> 9,
            on _ -> 0
          end;
        }
    "#;
    let empty_program = list_pattern_guest::try_lower(
        &lexer::lex(empty).expect("valid tokens")).unwrap().unwrap();
    assert!(empty_program.heap);
    assert!(compile(empty).unwrap().starts_with(b"\0asm"));

    let any_length = BASE.replace(
        "on List.of(..., is int as val a, is int as val b, is int as val c, ...) -> a + b + c,",
        "on List.of(...) -> 1,",
    );
    assert_ne!(any_length, BASE, "test must replace actual pattern");
    assert!(compile(&any_length).unwrap().starts_with(b"\0asm"));
}

#[test]
fn lone_rest_matches_nonempty_and_empty_without_branch_budget_exhaustion() {
    for (source, expected) in [
        (include_str!("fixtures/pass/list-pattern-standalone-rest-11.atto"), 11),
        (include_str!("fixtures/pass/list-pattern-empty-rest-13.atto"), 13),
    ] {
        let checked = list_pattern_guest::try_lower(&lexer::lex(source).unwrap())
            .unwrap().expect("single rest should be accepted in checked IR");
        assert!(checked.heap);
        assert_eq!(checked.funcs.len(), 1);
        // These are IR shape assertions, not guest execution evidence:
        // a lone rest must compile to one unconditional witness, not n+1
        // candidate positions or a fallback-only result.
        let Some(TStmt::If(arms, Some(_fallback))) = checked.funcs[0].body.last()
            else { panic!("single rest must emit a checked conditional"); };
        assert_eq!(arms.len(), 1, "standalone rest has one witness");
        assert!(matches!(&arms[0].0.e, TExpr::Bool(true)));
        let TStmt::Return(Some(value)) = &arms[0].1[0]
            else { panic!("successful witness must return its arm value"); };
        assert!(matches!(&value.e, TExpr::I64(n) if *n == expected));
        assert!(compile(source).unwrap().starts_with(b"\0asm"));
    }
}

#[test]
fn all_bounded_anchor_layouts_have_ordered_in_bounds_witnesses() {
    let mut cases = 0;
    let mut loads = 0;
    for n in 0usize..=32 {
        let values = vec!["1"; n].join(", ");
        for m in 0usize..=16 {
            for leading in [false, true] {
                for trailing in [false, true] {
                    if m == 0 && leading != trailing { continue; }
                    let mut parts = Vec::new();
                    if leading { parts.push("..."); }
                    if m != 0 {
                        parts.resize(parts.len() + m - 1, "is int");
                        parts.push("is int as val selected");
                    }
                    if trailing && m != 0 { parts.push("..."); }
                    let pattern = parts.join(", ");
                    let result = if m == 0 { "1" } else { "selected" };
                    let source = format!(
                        "pub fnc main(): int {{ val items: List<int> = List.of({values}); return match<int> items over on List.of({pattern}) -> {result}, on _ -> 0 end; }}"
                    );
                    let expected: Vec<usize> = if m > n {
                        vec![]
                    } else if m == 0 && leading && trailing {
                        vec![0]
                    } else {
                        match (leading, trailing) {
                            (true, true) => (0..=n-m).collect(),
                            (true, false) => vec![n-m],
                            (false, true) => vec![0],
                            (false, false) if n == m => vec![0],
                            (false, false) => vec![],
                        }
                    };
                    let checked = list_pattern_guest::try_lower(
                        &lexer::lex(&source).unwrap()).unwrap().unwrap();
                    let body = &checked.funcs[0].body;
                    assert!(checked.heap);
                    let TStmt::Set(0, allocation) = &body[0] else {
                        panic!("missing allocation: {source}");
                    };
                    assert!(matches!(&allocation.e, TExpr::CollectionAlloc(size)
                        if *size == ((n + 1) * 8) as u32));
                    let mut tail = body.last().unwrap();
                    for start in expected {
                        let TStmt::If(arms, Some(otherwise)) = tail else {
                            panic!("missing witness: {source}");
                        };
                        assert_eq!(arms.len(), 1);
                        let TStmt::Return(Some(value)) = &arms[0].1[0] else {
                            panic!("missing witness return: {source}");
                        };
                        if m == 0 {
                            assert!(matches!(&value.e, TExpr::I64(1)));
                        } else {
                            let TExpr::CollectionLoad { offset, .. } = &value.e else {
                                panic!("missing selected cell: {source}");
                            };
                            assert_eq!(*offset, ((start + m) * 8) as u32);
                            assert!(*offset >= 8 && *offset + 8 <= ((n + 1) * 8) as u32);
                            loads += 1;
                        }
                        assert_eq!(otherwise.len(), 1);
                        tail = &otherwise[0];
                    }
                    assert!(matches!(tail, TStmt::Return(Some(value))
                        if matches!(&value.e, TExpr::I64(0))), "extra witness: {source}");
                    cases += 1;
                }
            }
        }
    }
    assert_eq!((cases, loads), (2178, 5968));
}

#[test]
fn bounded_counted_groups_expand_without_binders_or_implicit_search() {
    let source = |pattern: &str| format!(
        "pub fnc main(): int {{ val items: List<int> = List.of(7, 7, 8); return match<int> items over on List.of({pattern}) -> 42, on _ -> 9 end; }}"
    );
    for p in ["...(2 of 7, 1 of int)", "...(0 of int), ...(3 of _)",
              "..., ...(2 of 7), ...", "...(3 of is int)", "...(16 of int)"] {
        assert!(compile(&source(p)).unwrap().starts_with(b"\0asm"), "{p}");
    }
    for (p,code) in [
        ("...(17 of int)", "E_PATTERN_BUDGET"),
        ("...(8 of int, 9 of int)", "E_PATTERN_BUDGET"),
        ("...(0 of is bool)", "E_UNSUPPORTED"),
        ("...(0 of int as val x)", "E_PATTERN_BINDING"),
        ("...(1 of ...)", "E_UNSUPPORTED"),
        ("...(-1 of int)", "E_PATTERN_SOURCE"),
        ("..., ...(0 of int), ...", "E_PATTERN_SOURCE"),
    ] {
        rejection(&source(p),code);
    }
}

#[test]
fn interior_rest_dp_has_bounded_guest_locals_and_never_expands_decompositions() {
    let items=(0..32).map(|i|i.to_string()).collect::<Vec<_>>().join(",");
    let pattern="..., is int as val a, ..., 7, ..., is int as val b, ..., 23, ..., is int as val c, ...";
    let source=format!("pub fnc main(): int {{ val items: List<int> = List.of({items}); return match<int> items over on List.of({pattern}) when b > 0 -> a + b + c, on _ -> 999 end; }}");
    let checked=list_pattern_guest::try_lower(&lexer::lex(&source).unwrap()).unwrap().unwrap();
    assert!(checked.funcs[0].locals.len() <= 1+19*33+2+16);
    assert!(checked.funcs[0].locals.len() > 1);
    assert!(compile(&source).unwrap().starts_with(b"\0asm"));
}

#[test]
fn restricted_fixed_int_tuple_match_admission() {
    let source=|ty:&str,values:&str,pat:&str| format!("pub fnc main(): int {{ val items: Tuple<{ty}> = ({values}); return match<int> items over on Tuple.of({pat}) -> 42, on _ -> 9 end; }}");
    for (ty,values,pat) in [
        ("int,int,int","7,7,8","...(2 of 7), is int"),
        ("int","42,","is int"),
        ("int,int","1,2","is int"),
        ("","","...(0 of int)")
    ] {
        assert!(compile(&source(ty,values,pat)).unwrap().starts_with(b"\0asm"));
    }
    for (ty,values,pat) in [
        ("int,int","1,2","..."),
        ("int,int","1,2","is int, ..."),
        ("int","42","is int"),
        ("int,int","1","is int"),
        ("int","1,","...(0 of int as val x)")
    ] {
        assert!(compile(&source(ty,values,pat)).is_err());
    }
}

#[test]
fn typed_tuple_has_exact_scalar_locals_and_no_collection_heap() {
    let source="pub fnc main(): int { val items: Tuple<int,bool> = (42,true); return match<int> items over on Tuple.of(is int as val x, is bool as val flag) when flag eq true -> x, on _ -> 9 end; }";
    let p=list_pattern_guest::try_lower(&lexer::lex(source).unwrap()).unwrap().unwrap();
    assert!(!p.heap);
    assert_eq!(p.funcs[0].locals,vec![atto_compiler::ast::Type::Int,atto_compiler::ast::Type::Bool]);
    assert!(compile(source).unwrap().starts_with(b"\0asm"));
    for (bad,code) in [
        (source.replace("(42,true)","(42,1)"),"E_TYPE"),
        (source.replace("flag eq true","flag > true"),"E_TYPE"),
        (source.replace("flag eq true","flag eq 1"),"E_TYPE"),
        (source.replace("-> x,","-> flag,"),"E_TYPE"),
        (source.replace("is bool as val flag","is bool as val x"),"E_PATTERN_BINDING"),
    ] { rejection(&bad,code); }
}
