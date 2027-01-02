//! Executable Rust/Wasm frontend admission for the narrow typed-return-arm
//! subset. Task/await and expression-position match require separate runtime
//! integration; passing these tests MUST NOT be reported as backend parity.
use atto_compiler::compile;

fn accepted(source: &str) {
    let wasm = compile(source).unwrap_or_else(|e| panic!(
        "unexpected {}: {} at {:?}", e.code, e.message, e.pos));
    assert!(wasm.starts_with(b"\0asm\x01\0\0\0"), "expected genuine Wasm emission");
}

fn rejected(source: &str, code: &str) {
    match compile(source) {
        Ok(_) => panic!("unexpected guest Wasm for a rejected program"),
        Err(e) => assert_eq!(e.code, code, "unexpected diagnostic: {e:?}"),
    }
}

#[test]
fn typed_return_match_and_adt_payloads() {
    accepted(r#"
        fnc result(): Result<int,string> { return Ok(41); }
        pub fnc main(): int {
            return match<int> result() over
                on Err(message) : int -> -3,
                on Ok(n) : int -> n + 1,
            end;
        }
    "#);
    accepted(r#"
        pub fnc main(): int {
            return match<int> 7 over
                on 0 -> 0,
                on n when n > 0 : int -> n + 35,
                on _ -> -3,
            end;
        }
    "#);
}

#[test]
fn nested_typed_return_match_and_definite_exit_blocks() {
    accepted(r#"
        fnc nested(): Option<Result<int,string>> { return Some(Ok(41)); }
        pub fnc main(): int {
            return match<int> nested() over
                on Some(value) : int -> {
                    return match<int> value over
                        on Err(message) : int -> -3,
                        on Ok(n) : int -> n + 1,
                    end;
                }
                on None : int -> 0,
            end;
        }
    "#);
    accepted(r#"
        pub fnc main(): int {
            return switch<int> 7 over
                case 7 : int -> { return 42; }
                default (: int) -> 0,
            end;
        }
    "#);
}

#[test]
fn type_conflicts_are_not_ignored() {
    rejected(r#"
        pub fnc main(): int {
            return match<int> 1 over on 1 : bool -> true, on _ : int -> 0, end;
        }
    "#, "E_TYPE");
    rejected(r#"
        pub fnc main(): int {
            return match<bool> true over
                on true : bool -> true,
                on false : bool -> false,
            end;
        }
    "#, "E_TYPE");
    rejected(r#"
        pub fnc main(): int {
            return switch<int> true over
                case true : bool -> { return true; }
                default -> 0,
            end;
        }
    "#, "E_TYPE");
}

#[test]
fn typed_arm_must_exit_and_bad_annotation_fails_closed() {
    rejected(r#"
        pub fnc main(): int {
            return match true over
                on true : int -> { val x = 42; }
                on false -> { return 0; }
            end;
        }
    "#, "E_RETURN");
    // A procedural match has no value, so its arms take no result clause.
    rejected(r#"
        pub fnc main(): int {
            match true over
                on true : int -> { return 42; }
                on false -> { return 0; }
            end
        }
    "#, "E_SYNTAX");
    rejected(r#"
        pub fnc main(): int {
            return match<int> 1 over on 1 : -> 42, on _ -> 0, end;
        }
    "#, "E_SYNTAX");
    rejected(r#"
        pub fnc main(): int {
            return match<int> 1 over on 1 : int => 42, on _ -> 0, end;
        }
    "#, "E_SYNTAX");
}

#[test]
fn grouped_and_trailing_result_clauses_share_checked_dispatch() {
    let baseline = r#"pub fnc main(): int {
        return match 7 over
            on 0 -> 0,
            on n when n > 0 -> n + 35,
            on _ -> -3,
        end;
    }"#;
    let mixed = r#"pub fnc main(): int {
        return match 7 over
            on 0 (=> int) -> 0,
            on n when n > 0 (: int) -> n + 35,
            on _ -> -3 as <int>,
        end;
    }"#;
    assert_eq!(compile(baseline).unwrap(), compile(mixed).unwrap());
    accepted(r#"pub fnc main(): int {
        return match 7 over
            on 7 -> <int> { return 42; },
            on _ -> { return 0; } as <int>,
        end;
    }"#);
    accepted(r#"fnc absent(): Option<int> { return None; }
        pub fnc main(): int {
            return match absent() over
                on None (: int) -> 42,
                on Some(n) (=> int) -> n,
            end;
        }"#);
}

#[test]
fn result_clauses_do_not_cast_or_override_a_previous_annotation() {
    for arm in [
        "on _ (: int) -> true",
        "on _ (=> bool) -> true",
        "on _ -> true as <int>",
        "on _ -> <bool> true",
    ] {
        rejected(&format!("pub fnc main(): int {{ return match 7 over {arm}, end; }}"), "E_TYPE");
    }
    for arm in [
        "on _ (: int) -> <int> 42",
        "on _ (=> int) -> 42 as <int>",
        "on _ -> 42 as <int> as <int>",
        "on _ (: ) -> 42",
        "on _ (=> int -> 42",
    ] {
        rejected(&format!("pub fnc main(): int {{ return match 7 over {arm}, end; }}"), "E_SYNTAX");
    }
    rejected("pub fnc main(): int { return match 7 over on _ -> {} as <int>, end; }", "E_RETURN");
}


#[test]
fn grouped_clause_after_guard_call_is_not_an_argument_or_pattern() {
    for (subject, positive, fallback) in [(7, 17, 29), (-3, 65, 11), (0, 42, 8)] {
        let plain = format!(r#"fnc positive(int n): bool {{ return n > 0; }}
            pub fnc main(): int {{
                return match {subject} over
                    on n when positive((n)) -> {positive},
                    on _ -> {fallback},
                end;
            }}"#);
        let grouped = format!(r#"fnc positive(int n): bool {{ return n > 0; }}
            pub fnc main(): int {{
                return match {subject} over
                    on n when positive((n)) (: int) -> {positive},
                    on _ (=> int) -> {fallback},
                end;
            }}"#);
        assert_eq!(compile(&plain).unwrap(), compile(&grouped).unwrap(),
                   "annotation must not alter guard call or branch lowering");
    }
}

#[test]
fn grouped_clause_is_scoped_to_value_return_dispatch() {
    rejected(r#"pub fnc main(): int {
        return match 7 over
            on n when n > 0 (: ) -> 42,
            on _ -> 0,
        end;
    }"#, "E_SYNTAX");
    rejected(r#"pub fnc main(): int {
        do match 7 over
            on _ (: int) -> { return 42; }
        end
        return 0;
    }"#, "E_SYNTAX");
}


#[test]
fn whole_arm_postfix_preserves_outer_join_and_ternary_scope() {
    let plain = "pub fnc main(): int { return match<int> 7 over on n when n > 0 -> n > 5 ? n + 35 : 0, on _ -> 17, end; }";
    let typed = "pub fnc main(): int { return match<int> 7 over on n when n > 0 -> n > 5 ? n + 35 : 0 as <int>, on _ -> 17 as <int>, end; }";
    assert_eq!(compile(plain).unwrap(), compile(typed).unwrap());
    rejected("pub fnc main(): int { return match<int> 7 over on _ -> 42 as <bool>, end; }", "E_TYPE");
    // Inside parentheses it is an ordinary exact ascription of the operand.
    accepted("pub fnc main(): int { return match<int> 7 over on _ -> (42 as <int>), end; }");
    rejected("pub fnc main(): int { return match<int> 7 over on _ -> 42 as <int> as <int>, end; }", "E_SYNTAX");
}
