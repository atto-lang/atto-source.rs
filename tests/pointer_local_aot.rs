//! Real native Rust compiler regressions for the bounded nonallocating local
//! Pointer<int> profile. Wasm32 compiler and guest execution are tested by
//! tests/conformance.mjs over the same pass fixture files.
const RT: &str = r#"
pub fnc main(): int {
  let value: int = 42;
  val Pointer<int> ptr = rt ref value;
  val answer = rt deref ptr;
  rt unref ptr;
  return answer;
}
"#;
const MIXED: &str = r#"
pub fnc main(): int {
  let value: int = 42;
  val Pointer<int> ptr = rt ref value;
  val answer = deref! ptr;
  unref! ptr;
  return answer;
}
"#;

fn compile_ok(src: &str) -> Vec<u8> {
    let bytes = atto_compiler::compile(src).unwrap_or_else(|e| panic!("{e}: {src}"));
    assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
    assert_eq!(bytes, atto_compiler::compile(src).unwrap());
    bytes
}
fn reject(src: &str) {
    let d = atto_compiler::compile(src).expect_err("unsafe Pointer<int> source emitted a guest");
    assert!(d.code.starts_with("E_POINTER_"), "{d}");
}
#[test]
fn both_exact_user_programs_compile_to_deterministic_equivalent_guest_wasm() {
    let a = compile_ok(RT);
    let b = compile_ok(MIXED);
    assert_eq!(a, b, "aliases must produce byte-identical compiled guest modules");
    let scalar = r#"pub fnc main(): int { let value: int = 42; val answer = value; return answer; }"#;
    assert_eq!(a, compile_ok(scalar), "proven local pointer must lower to normal checked scalar ABI");
}
#[test]
fn all_canonical_and_legacy_prefix_pairs_have_same_guest_effect() {
    for reference in ["rt ref value", "ref! value", "ref!value"] {
        for read in ["rt deref ptr", "deref! ptr", "deref!ptr"] {
            for release in ["rt unref ptr", "unref! ptr", "unref!ptr"] {
                let s = format!(r#"pub fnc main(): int {{
                    let value: int = 42;
                    val Pointer<int> ptr = {reference};
                    val answer = {read};
                    {release};
                    return answer;
                }}"#);
                assert_eq!(compile_ok(&s), compile_ok(RT), "{reference}/{read}/{release}");
            }
        }
    }
}
#[test]
fn canonical_prl_001_and_prl_002_unmodified_source_compile_as_real_guests() {
    // Source bytes are Git-blob-identical to atto-platform-conformance #30.
    // These files have NO compiler-side rewritten comments or ownership ops.
    const PRL_001: &str = include_str!("pointer_local_spec_exact/PRL-001.atto");
    const PRL_002: &str = include_str!("pointer_local_spec_exact/PRL-002.atto");
    let guest_a = compile_ok(PRL_001);
    let guest_b = compile_ok(PRL_002);
    assert_eq!(guest_a, guest_b, "rt and bang spellings have equivalent guest code");
    assert_eq!(guest_a, compile_ok(RT));
    assert_eq!(guest_b, compile_ok(MIXED));
}

#[test]
fn malformed_spellings_and_pointer_lifecycle_fail_before_guest_generation() {
    for body in [
        "val Pointer<int> ptr = rt ref value; val answer = deref! ptr; return answer;",
        "val Pointer<int> ptr = rt ref value; val answer = deref! ptr; rt unref ptr; rt unref ptr; return answer;",
        "val Pointer<int> ptr = rt ref value; val answer = rt deref ptr; rt unref ptr; return ptr;",
        "val Pointer<int> ptr = rt ref value; val answer = deref !ptr; rt unref ptr; return answer;",
        "val Pointer<int> ptr = rt ref value; val answer = deref! ptr; unref !ptr; return answer;",
        "val Pointer<int> ptr = rt ref (40 + 2); val answer = deref! ptr; rt unref ptr; return answer;",
        "val Pointer<int> ptr = rt ref value; val Pointer<int> duplicate = ptr; val answer = deref! ptr; rt unref ptr; return answer;",
        "val Pointer<int> ptr = rt ref value; val answer = deref! ptr; ptr.close(); rt unref ptr; return answer;",
        "val Pointer<int> ptr = rt ref value; val answer = deref! ptr; ptr.write_at(0, 99); rt unref ptr; return answer;",
        "val Pointer<int> ptr = rt ref value; val answer = deref! ptr; value = 43; rt unref ptr; return answer;",
        "val Pointer<int> ptr = rt ref value; val answer = deref! ptr; rt unref ptr; value = 43; return answer;",
        "val Pointer<bool> ptr = rt ref value; val answer = deref! ptr; rt unref ptr; return answer;",
    ] {
        let src = format!("pub fnc main(): int {{ let value: int = 42; {body} }}");
        reject(&src);
    }
}
#[test]
fn uninitialized_locals_cross_domain_and_early_exits_fail_closed() {
    for src in [
        "pub fnc main(): int { let value: int; val Pointer<int> ptr = rt ref value; val answer = deref! ptr; rt unref ptr; return answer; }",
        "pub fnc main(): int { let value: int = 42; val Pointer<int> ptr = rt ref value; val answer = deref! ptr; return answer; rt unref ptr; }",
        "pub fnc main(): int { let value: int = 42; val Pointer<int> ptr = rt ref value; val answer = deref! ptr; do if true then rt unref ptr; fi return answer; }",
        "pub fnc main(): int { let value: int = 42; val Pointer<int> ptr = rt ref value; val answer = deref! ptr; stdio.println(answer); rt unref ptr; return answer; }",
        "pub fnc main(): int { let value: int = 42; val Pointer<int> ptr = rt ref value; val answer = deref! ptr; rt unref ptr; return answer; } pub fnc other(): int { return 7; }",
    ] { reject(src); }
}

#[test]
fn after_release_scalar_print_uses_identical_normal_scalar_guest() {
    let scalar = "pub fnc main(): int { let value: int = 42; val answer = value; stdio.println(answer); return answer; }";
    let expected = compile_ok(scalar);
    for reference in ["rt ref value", "ref! value", "ref!value"] {
        for read in ["rt deref ptr", "deref! ptr", "deref!ptr"] {
            for release in ["rt unref ptr", "unref! ptr", "unref!ptr"] {
                let source = format!("pub fnc main(): int {{ let value: int = 42; val Pointer<int> ptr = {reference}; val answer = {read}; {release}; stdio.println(answer); return answer; }}");
                assert_eq!(compile_ok(&source), expected, "{reference}/{read}/{release}");
            }
        }
    }
}

#[test]
fn scalar_print_does_not_expand_handle_authority_or_effect_profile() {
    let prefix = "pub fnc main(): int { let value: int = 42; val Pointer<int> ptr = ref! value;";
    for tail in [
        "stdio.println(ptr); val answer = deref! ptr; unref! ptr; return answer;",
        "val answer = deref! ptr; stdio.println(answer); unref! ptr; return answer;",
        "val answer = deref! ptr; stdio.println(answer); return answer;",
        "val answer = deref! ptr; unref! ptr; stdio.println(ptr); return answer;",
        "val answer = deref! ptr; unref! ptr; stdio.println(value); return answer;",
        "val answer = deref! ptr; unref! ptr; stdio.println(unknown); return answer;",
        "val answer = deref! ptr; unref! ptr; stdio.println(answer + ptr); return answer;",
        "val answer = deref! ptr; unref! ptr; stdio.println(answer, ptr); return answer;",
        "val answer = deref! ptr; unref! ptr; stdio.print(answer); return answer;",
        "val answer = deref! ptr; unref! ptr; stdio.println(answer(1)); return answer;",
        "val answer = deref! ptr; unref! ptr; stdio.println(answer); unref! ptr; return answer;",
        "val answer = deref! ptr; unref! ptr; stdio.println(answer); return ptr;",
        "val answer = deref! ptr; unref! ptr; stdio.println(answer); val stale = deref! ptr; return answer;",
    ] {
        reject(&format!("{prefix} {tail} }}"));
    }
    assert_eq!(compile_ok(RT), compile_ok(MIXED), "failed source must not affect subsequent compilation");
}

#[test]
fn after_release_arithmetic_uses_the_real_scalar_parser_and_emitter() {
    let tail = "stdio.println(answer + 1); stdio.println((answer - 2) * 2); return answer * 2 - 42;";
    let pointer = format!("pub fnc main(): int {{ let value: int = 42; val Pointer<int> ptr = ref! value; val answer = deref! ptr; unref! ptr; {tail} }}");
    let scalar = format!("pub fnc main(): int {{ let value: int = 42; val answer = value; {tail} }}");
    assert_eq!(compile_ok(&pointer), compile_ok(&scalar));
}

#[test]
fn copied_scalar_tail_rejects_non_arithmetic_and_excessive_complexity() {
    let prefix = "pub fnc main(): int { let value: int = 42; val Pointer<int> ptr = ref! value; val answer = deref! ptr; unref! ptr;";
    for tail in [
        "return answer + ptr;",
        "return answer + value;",
        "return answer +;",
        "return *answer;",
        "return answer(1);",
        "return answer + (2;",
        "return 42;",
        "return answer + 2);",
        "stdio.println(answer = 2); return answer;",
    ] {
        reject(&format!("{prefix} {tail} }}"));
    }
    let nine_prints = "stdio.println(answer); ".repeat(9);
    reject(&format!("{prefix} {nine_prints} return answer; }}"));
    let deep = format!("{}answer{}", "(".repeat(17), ")".repeat(17));
    reject(&format!("{prefix} return {deep}; }}"));
    let long = format!("answer{}", " + 1".repeat(70));
    reject(&format!("{prefix} return {long}; }}"));
}

#[test]
fn erased_handle_identifier_obeys_the_canonical_reserved_name_gate() {
    // Exercise the local lowering directly so an earlier frontend gate cannot
    // hide a missing name check in the pass that erases the handle.
    for name in ["if", "while", "self", "true", "null", "to", "empty"] {
        let source = format!("pub fnc main(): int {{ let value: int = 42; val Pointer<int> {name} = rt ref value; val answer = rt deref {name}; rt unref {name}; return answer; }}");
        let tokens = atto_compiler::lexer::lex(&source).unwrap();
        let diagnostic = atto_compiler::pointer_local::lower(tokens).expect_err("reserved handle name passed lowering");
        assert_eq!(diagnostic.code, "E_POINTER_PROFILE", "{name}: {diagnostic}");
    }
}

#[test]
fn conditional_release_matches_real_scalar_projection() {
    for op in ["<", "<=", ">", ">="] {
        for limit in [0,42,43] {
            for release in ["rt unref ptr", "unref! ptr", "unref!ptr"] {
                let source = format!("pub fnc main(): int {{ let value: int = 42; val Pointer<int> ptr = ref! value; val answer = deref! ptr; if answer {op} {limit} {{ {release}; }} else {{ unref! ptr; }} stdio.println(answer); return answer; }}");
                let scalar = format!("pub fnc main(): int {{ let value: int = 42; val answer = value; if answer {op} {limit} {{ }} else {{ }} stdio.println(answer); return answer; }}");
                assert_eq!(compile_ok(&source), compile_ok(&scalar), "{op}/{limit}/{release}");
            }
        }
    }
}

#[test]
fn conditional_release_rejects_incomplete_or_effectful_paths() {
    let prefix = "pub fnc main(): int { let value: int = 42; val Pointer<int> ptr = ref! value; val answer = deref! ptr;";
    for branch in [
        "if answer > 0 { unref! ptr; }",
        "if answer > 0 { unref! ptr; } else { }",
        "if answer > 0 { } else { unref! ptr; }",
        "if answer > 0 { unref! ptr; unref! ptr; } else { unref! ptr; }",
        "if answer > 0 { unref! ptr; } else { unref! value; }",
        "if ptr > 0 { unref! ptr; } else { unref! ptr; }",
        "if value > 0 { unref! ptr; } else { unref! ptr; }",
        "if answer / 0 > 0 { unref! ptr; } else { unref! ptr; }",
        "if answer > 0 { stdio.println(answer); unref! ptr; } else { unref! ptr; }",
        "if answer > 0 { return answer; } else { unref! ptr; }",
        "if answer > 0 { unref! ptr; } else { unref! ptr; } unref! ptr;",
        "if answer > 0 { unref! ptr; } else { unref! ptr; } val stale = deref! ptr;",
    ] {
        reject(&format!("{prefix} {branch} return answer; }}"));
    }
}

const MANY: &str = "pub fnc main(): int { let x: int = 20; let y: int = 22; val Pointer<int> px = ref! x; val Pointer<int> py = rt ref y; val a = deref! px; val b = rt deref py; unref! py; rt unref px; return a + b; }";

#[test]
fn multiple_independent_pointers_project_to_actual_scalar_code() {
    let scalar = "pub fnc main(): int { let x: int = 20; let y: int = 22; val a = x; val b = y; return a + b; }";
    assert_eq!(compile_ok(MANY), compile_ok(scalar));
    for handles in [
        "val Pointer<int> px = ref! x; val Pointer<int> py = rt ref y;",
        "val Pointer<int> py = ref! y; val Pointer<int> px = rt ref x;",
    ] {
        for (reads, projected) in [
            ("val a = deref! px; val b = rt deref py;", "val a = x; val b = y;"),
            ("val b = deref! py; val a = rt deref px;", "val b = y; val a = x;"),
        ] {
            for releases in ["unref! py; rt unref px;", "rt unref px; unref! py;"] {
                let src = format!("pub fnc main(): int {{ let x: int = 20; let y: int = 22; {handles} {reads} {releases} stdio.println(a + b); return a + b; }}");
                let scalar = format!("pub fnc main(): int {{ let x: int = 20; let y: int = 22; {projected} stdio.println(a + b); return a + b; }}");
                assert_eq!(compile_ok(&src), compile_ok(&scalar));
            }
        }
    }
}

#[test]
fn multiple_independent_pointers_reject_aliases_and_incomplete_lifetimes() {
    for (old,new) in [
        ("rt ref y", "rt ref x"),
        ("rt ref y", "rt ref unknown"),
        ("let y: int", "let x: int"),
        ("Pointer<int> py", "Pointer<int> px"),
        ("val b =", "val a ="),
        ("val b =", "val x ="),
        ("rt deref py", "rt deref px"),
        ("rt deref py", "rt deref y"),
        ("unref! py; rt unref px;", "unref! py; unref! py;"),
        ("unref! py; rt unref px;", "unref! py;"),
        ("unref! py; rt unref px;", "unref! py; stdio.println(b); rt unref px;"),
        ("return a + b;", "return a + y;"),
        ("return a + b;", "return a + px;"),
        ("return a + b;", "val stale = deref! px; return a + b;"),
        ("return a + b;", "return 42;"),
    ] {
        let source = MANY.replace(old,new);
        assert_ne!(source,MANY);
        reject(&source);
    }
}

#[test]
fn multiple_pointer_source_limit_is_eight() {
    fn source(count: usize) -> String {
        let mut src = String::from("pub fnc main(): int { ");
        for i in 0..count { src.push_str(&format!("let v{i}: int = 1; ")); }
        for i in 0..count { src.push_str(&format!("val Pointer<int> p{i} = ref! v{i}; ")); }
        for i in 0..count { src.push_str(&format!("val a{i} = deref! p{i}; ")); }
        for i in (0..count).rev() { src.push_str(&format!("unref! p{i}; ")); }
        src.push_str("return a0; }");
        src
    }
    compile_ok(&source(8));
    reject(&source(9));
}

#[test]
fn multiple_pointer_release_diamonds_preserve_scalar_projection() {
    let prefix = "pub fnc main(): int { let x: int = 20; let y: int = 22; val Pointer<int> px = ref! x; val Pointer<int> py = rt ref y; val b = deref! py; val a = rt deref px;";
    let scalar = "pub fnc main(): int { let x: int = 20; let y: int = 22; val b = y; val a = x;";
    let orders = ["unref! px; rt unref py;", "unref! py; rt unref px;"];
    for name in ["a", "b"] {
        for op in ["<", "<=", ">", ">="] {
            for limit in [0, 20, 21, 22, 23] {
                for left in orders {
                    for right in orders {
                        let source = format!("{prefix} if {name} {op} {limit} {{ {left} }} else {{ {right} }} stdio.println(a + b); return a + b; }}");
                        let projected = format!("{scalar} if {name} {op} {limit} {{ }} else {{ }} stdio.println(a + b); return a + b; }}");
                        assert_eq!(compile_ok(&source), compile_ok(&projected), "{name}/{op}/{limit}/{left}/{right}");
                    }
                }
            }
        }
    }
}

#[test]
fn multiple_pointer_release_diamonds_require_complete_disjoint_arms() {
    let prefix = "pub fnc main(): int { let x: int = 20; let y: int = 22; val Pointer<int> px = ref! x; val Pointer<int> py = rt ref y; val a = deref! px; val b = deref! py;";
    for branch in [
        "if a > 0 { unref! px; unref! py; }",
        "if a > 0 { unref! px; } else { unref! px; unref! py; }",
        "if a > 0 { unref! px; unref! py; } else { unref! px; }",
        "if a > 0 { unref! px; unref! px; } else { unref! px; unref! py; }",
        "if a > 0 { unref! px; unref! py; } else { unref! py; unref! py; }",
        "if x > 0 { unref! px; unref! py; } else { unref! px; unref! py; }",
        "if px > 0 { unref! px; unref! py; } else { unref! px; unref! py; }",
        "if a / 0 > 0 { unref! px; unref! py; } else { unref! px; unref! py; }",
        "if a > 0 { unref! px; stdio.println(a); unref! py; } else { unref! px; unref! py; }",
        "if a > 0 { unref! px; return a; } else { unref! px; unref! py; }",
        "if a > 0 { unref! px; unref! py; } else { unref! px; unref! py; } unref! px;",
        "if a > 0 { unref! px; unref! py; } else { unref! px; unref! py; } val stale = deref! py;",
    ] { reject(&format!("{prefix} {branch} return a + b; }}")); }
}

#[test]
fn all_seventy_two_lane_interleavings_match_scalar_projection() {
    let statements = [
        ("let x: int = 20;", "let x: int = 20;"),
        ("val Pointer<int> px = ref! x;", ""),
        ("val a = deref! px;", "val a = x;"),
        ("unref! px;", ""),
        ("let y: int = 22;", "let y: int = 22;"),
        ("val Pointer<int> py = rt ref y;", ""),
        ("val b = rt deref py;", "val b = y;"),
        ("rt unref py;", ""),
    ];
    let mut tested=0;
    for mask in 0u16..256 {
        if mask.count_ones()!=4 {continue;}
        let(mut a,mut b)=(0,4);
        let mut source=String::from("pub fnc main(): int { ");
        let mut scalar=source.clone();
        for i in 0..8 {
            let n=if mask & (1<<i)!=0 {let n=a;a+=1;n} else {let n=b;b+=1;n};
            source.push_str(statements[n].0);source.push(' ');
            scalar.push_str(statements[n].1);scalar.push(' ');
        }
        source.push_str("return a + b; }");
        scalar.push_str("return a + b; }");
        assert_eq!(compile_ok(&source),compile_ok(&scalar),"{source}");
        tested+=1;
    }
    assert_eq!(tested,70);
}

#[test]
fn interleaving_requires_prior_declarations_and_complete_release() {
    let x = "let x: int = 20;";
    let px = "val Pointer<int> px = ref! x;";
    let a = "val a = deref! px;";
    let rx = "unref! px;";
    let y = "let y: int = 22;";
    let py = "val Pointer<int> py = ref! y;";
    let b = "val b = deref! py;";
    let ry = "unref! py;";
    for statements in [
        [px,x,a,rx,y,py,b,ry],
        [x,a,px,rx,y,py,b,ry],
        [x,px,rx,a,y,py,b,ry],
        [x,px,a,rx,y,b,py,ry],
        [x,px,a,rx,py,y,b,ry],
        [x,px,a,rx,y,py,ry,b],
        [x,px,a,"stdio.println(a);",y,py,b,ry],
        [x,px,a,rx,y,py,b,rx],
    ] {
        reject(&format!("pub fnc main(): int {{ {} return a + b; }}",statements.join(" ")));
    }
}

#[test]
fn interleaving_and_terminal_release_diamond_compose() {
    let source="pub fnc main(): int { let x: int = 20; val Pointer<int> px = ref! x; val a = deref! px; unref! px; let y: int = 22; val Pointer<int> py = ref! y; val b = deref! py; if b > 0 { unref! py; } else { rt unref py; } return a + b; }";
    let scalar="pub fnc main(): int { let x: int = 20; val a = x; let y: int = 22; val b = y; if b > 0 { } else { } return a + b; }";
    assert_eq!(compile_ok(source),compile_ok(scalar));
    reject(&source.replace("if b > 0","if a > 0"));
    reject(&source.replace("else { rt unref py; }","else { rt unref px; }"));
}

#[test]
fn nested_release_tree_compiles_to_exact_scalar_projection() {
    let prefix="pub fnc main(): int { let x: int = 20; let y: int = 22; val Pointer<int> px = ref! x; val Pointer<int> py = rt ref y; val a = deref! px; val b = deref! py;";
    let scalar="pub fnc main(): int { let x: int = 20; let y: int = 22; val a = x; val b = y;";
    let left="unref! px; rt unref py;";
    let right="unref! py; rt unref px;";
    for a in [19,21] {
        for b in [21,23] {
            let source=format!("{prefix} if a < {a} {{ if b < {b} {{ {left} }} else {{ {right} }} }} else {{ {left} }} stdio.println(a+b); return a+b; }}");
            let expected=format!("{scalar} if a < {a} {{ if b < {b} {{ }} else {{ }} }} else {{ }} stdio.println(a+b); return a+b; }}");
            assert_eq!(compile_ok(&source),compile_ok(&expected));
            reject(&source.replace(right,"unref! py;"));
            reject(&source.replace("if b <","if py <"));
            // Partial release is now supported; these original leaves still release px again.
            reject(&source.replace("if b <","unref! px; if b <"));
        }
    }
}

#[test]
fn partial_release_and_intermediate_joins_match_scalar_projection(){
    let prefix="pub fnc main(): int { let x: int = 20; let y: int = 22; val Pointer<int> px = ref! x; val Pointer<int> py = ref! y; val a = deref! px; val b = deref! py;";
    let scalar="pub fnc main(): int { let x: int = 20; let y: int = 22; val a = x; val b = y;";
    let source=format!("{prefix} if a < 21 {{ unref! px; }} else {{ rt unref px; }} if b > 21 {{ unref! py; }} else {{ rt unref py; }} return a+b; }}");
    let expected=format!("{scalar} if a < 21 {{ }} else {{ }} if b > 21 {{ }} else {{ }} return a+b; }}");
    assert_eq!(compile_ok(&source),compile_ok(&expected));
    reject(&source.replace("else { rt unref px; }","else { rt unref py; }"));
    reject(&source.replace("if b > 21","if a > 21"));
    reject(&source.replace("else { rt unref py; }","else { }"));
    let nested=format!("{prefix} if a < 21 {{ unref! px; if b > 21 {{ unref! py; }} else {{ rt unref py; }} }} else {{ unref! py; unref! px; }} return a+b; }}");
    let expected=format!("{scalar} if a < 21 {{ if b > 21 {{ }} else {{ }} }} else {{ }} return a+b; }}");
    assert_eq!(compile_ok(&nested),compile_ok(&expected));
    reject(&nested.replace("if b > 21","if a > 21"));
    reject(&nested.replace("else { rt unref py; }","else { rt unref px; }"));
    let after=format!("{prefix} if a < 21 {{ unref! px; }} else {{ rt unref px; }} unref! py; return a+b; }}");
    let expected=format!("{scalar} if a < 21 {{ }} else {{ }} return a+b; }}");
    assert_eq!(compile_ok(&after),compile_ok(&expected));
}
