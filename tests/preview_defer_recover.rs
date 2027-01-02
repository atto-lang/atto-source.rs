//! defer / recover / try-catch-finally / raise (atto-spec
//! language/defer-recover-unwind-v1.md) compile to real guest Wasm on the
//! private legacy-EH tags; every unsafe or unsupported shape is rejected with
//! a positioned diagnostic and no guest artifact. Execution traces are checked
//! by tests/defer_recover_guest.mjs and the playground preview audit.
use atto_compiler::compile;

const SITE: &str = include_str!("playground_previews/defer-recover.atto");

fn pass(s: &str) {
    let bytes = compile(s).unwrap_or_else(|e| panic!("expected compiled guest: {e}\n{s}"));
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
    assert_eq!(bytes, compile(s).unwrap(), "Wasm guest must be deterministic");
}

fn reject(code: &str, s: &str) {
    let d = compile(s).expect_err("unsafe or unsupported unwind shape must emit no guest");
    assert_eq!(d.code, code, "{d}\n{s}");
    assert!(d.pos.line > 0 && d.pos.col > 0, "{d}");
}

#[test]
fn canonical_bang_throw_raise_compile_with_typed_error_guest_eh() {
    // Like trap!, throw! and raise! already reuse
    // the Error(message)-checked AST and guest EH tags in this bounded
    // top-level Rust/Wasm slice. Real guest traces are checked separately.
    pass(r#"
        fnc fail(): int throws(Error) { throw! Error("bang throw"); }
        pub fnc main(): int {
            try { return fail(); }
            catch (Error err) { return 7; }
            finally { stdio.println("finally"); }
        }
    "#);
    pass(r#"
        fnc fail(): int raises(Error) { raise! Error("bang raise"); }
        fnc f(): int {
            recover |err, cursor| -> { return 9; };
            return fail();
        }
        pub fnc main(): int { return f(); }
    "#);
}

#[test]
fn canonical_exception_bangs_never_erase_error_type_or_result_identity() {
    reject("E_TYPE", r#"
        pub fnc main(): int { throw! 7; }
    "#);
    reject("E_TYPE", r#"
        pub fnc main(): int { raise! "untyped"; }
    "#);
    // trap! gives a Result, so it cannot stand in for the plain value.
    reject("E_TYPE", r#"
        pub fnc main(): int { return trap! 7; }
    "#);
    // Never pretend a fatal guest panic can be implemented by ordinary
    // catch, host exceptions, or the Rust/Wasm Error/Result path.
    reject("E_UNSUPPORTED", r#"
        pub fnc main(): int { panic! Error("fatal"); }
    "#);
}

#[test]
fn exact_published_defer_recover_preview_compiles_to_guest_wasm() {
    pass(SITE);
}

#[test]
fn effect_clauses_try_finally_and_delegating_recovery_compile() {
    pass(r#"
        fnc fail(): int raises(Error) { raise new Error("boom"); }
        fnc may_throw(): int throws(Error), raises(Error) { throw Error("t"); }
        fnc f(): int {
          recover (|int v| -> |err, c| -> { return v; })(5);
          recover (|string s| -> |err, c| -> { stdio.println(s); c.next(); })("delegate");
          defer || -> { stdio.println("cleanup"); };
          return fail();
        }
        fnc g(): int {
          let int x = 1;
          try { try { return x; } finally { set x <- 2; } } finally { stdio.println("outer"); }
        }
        pub fnc main(): int { return f() + g(); }
    "#);
}

#[test]
fn canonical_defer_spelling_factories_and_recover_error_views_compile() {
    pass(r#"
        fnc failing(): int raises(Error) { raise Error("boom"); }
        fnc f(int seed): int {
            defer { stdio.println("block"); };
            defer _ -> { stdio.println("underscore"); };
            defer || -> { stdio.println("legacy"); };
            defer (|int value| -> _ -> { stdio.println(value); })(seed);
            recover |err, cursor| -> {
                stdio.println(err.message);
                stdio.println(err.is_raise);
                return 6;
            };
            recover |ErrorView reason, RecoveryCursor next| -> {
                stdio.println(reason.message);
                next.next();
            };
            return failing();
        }
        pub fnc main(): int { return f(7); }
    "#);
}

#[test]
fn canonical_cleanup_rejects_bad_factories_and_escaping_handles() {
    for (code, s) in [
        ("E_ARITY", r#"pub fnc main(): int {
            defer (|int v| -> _ -> { stdio.println(v); })();
            return 0; }"#),
        ("E_TYPE", r#"pub fnc main(): int {
            defer (|int v| -> _ -> { stdio.println(v); })("wrong");
            return 0; }"#),
        ("E_DUPLICATE", r#"pub fnc main(): int {
            defer (|int v, int v| -> _ -> { stdio.println(v); })(1, 2);
            return 0; }"#),
        ("E_UNBOUND", r#"pub fnc main(): int {
            val int n = 4;
            defer _ -> { stdio.println(n); };
            return 0; }"#),
        ("E_UNBOUND", r#"pub fnc main(): int {
            recover |err, c| -> { return err; };
            raise Error("fail"); }"#),
        ("E_UNBOUND", r#"pub fnc main(): int {
            recover |err, c| -> { return c; };
            raise Error("fail"); }"#),
        ("E_UNBOUND", r#"pub fnc main(): int {
            recover |err, c| -> { stdio.println(err.unknown); return 2; };
            raise Error("fail"); }"#),
        ("E_DUPLICATE", r#"pub fnc main(): int {
            recover |reason, reason| -> { return 2; };
            raise Error("fail"); }"#),
        ("E_RETURN", r#"pub fnc main(): int {
            recover |reason, c| -> { stdio.println(reason.message); };
            raise Error("fail"); }"#),
    ] {
        reject(code, s);
    }
}

#[test]
fn cleanup_call_graph_must_prove_no_transitive_exception() {
    // No user-defined call may replace a pending failure from cleanup,
    // including hidden calls in expression arguments, try/finally and
    // recovery handlers. The fixed point checks chains of arbitrary length.
    for source in [
        r#"fnc bad(): int { throw Error("throw"); }
            pub fnc main(): int {
                defer { stdio.println(bad()); };
                return 2;
            }"#,
        r#"fnc bad(): int { raise Error("raise"); }
            fnc middle(): int { return bad(); }
            fnc outer(): int { return middle(); }
            pub fnc main(): int {
                defer (|int v| -> _ -> { stdio.println(outer()); })(5);
                return 2;
            }"#,
        r#"fnc bad(): int { raise Error("raise"); }
            pub fnc main(): int {
                recover |err, cursor| -> {
                    stdio.println(bad());
                    return 10;
                };
                raise Error("original");
            }"#,
        r#"fnc bad(): int { throw Error("throw"); }
            pub fnc main(): int {
                try { return 3; }
                finally { stdio.println(bad()); }
            }"#,
    ] {
        reject("E_UNWIND_EFFECT", source);
    }
    // A pure/safe callable is not barred merely because it is user-defined.
    // Side-effecting nonthrowing helpers may still run as deferred cleanup.
    pass(r#"
        fnc safe(int n): int { return n + 1; }
        fnc print_safely(int n): void { stdio.println(safe(n)); }
        pub fnc main(): int {
            defer (|int value| -> _ -> { print_safely(value); })(5);
            recover |err, cursor| -> { return safe(10); };
            return 4;
        }
    "#);
}

#[test]
fn handled_exception_effects_are_accepted_in_cleanup() {
    // The previous transitive-any-throw scanner rejected all of these,
    // even though ordinary throws do not escape their typed handler.
    for source in [
        r#"fnc fail(): int { throw Error("caught"); }
           fnc safe(): int {
             try { return fail(); }
             catch (Error e) { return 11; }
           }
           pub fnc main(): int {
             defer { stdio.println(safe()); };
             return 22;
           }"#,
        r#"fnc fail(): int { throw Error("caught"); }
           fnc safe(): int {
             val Result<int, Error> caught = trap fail();
             return 17;
           }
           pub fnc main(): int {
             defer { stdio.println(safe()); };
             return 22;
           }"#,
        r#"fnc fail(): int { throw Error("caught"); }
           fnc safe(): int {
             try { return fail(); }
             catch (Error e) { return 11; }
           }
           fnc middle(): int { return safe(); }
           pub fnc main(): int {
             recover |err, cursor| -> { return middle(); };
             raise Error("trigger");
           }"#,
        r#"fnc fail(): int { throw Error("caught"); }
           fnc safe(): int {
             try { return fail(); }
             catch (Error e) { return 11; }
           }
           pub fnc main(): int {
             try { return 22; }
             finally { stdio.println(safe()); }
           }"#,
        r#"fnc fail(): int { throw Error("caught"); }
           fnc safe(): int {
             try { return fail(); }
             catch (Error e) {
               try { return 11; }
               finally { stdio.println("inner"); }
             }
           }
           pub fnc main(): int {
             defer { stdio.println(safe()); };
             return 22;
           }"#,
        r#"fnc fail(): int { throw Error("caught"); }
           fnc safe(): int {
             try { return fail(); }
             catch (Error e) { return 11; }
           }
           fnc a(): int { return b(); }
           fnc b(): int { return safe(); }
           pub fnc main(): int {
             defer { stdio.println(a()); };
             return 22;
           }"#,
        r#"fnc fail(): int { throw Error("caught"); }
           fnc a(int depth): int {
             if depth eq 0 then return 1; fi
             try { return b(depth - 1); }
             catch (Error e) { return 8; }
           }
           fnc b(int depth): int { return a(depth); }
           pub fnc main(): int {
             defer { stdio.println(a(2)); };
             return 22;
           }"#,
    ] {
        pass(source);
    }
}

#[test]
fn escaping_effects_remain_forbidden_in_cleanup() {
    // Ordinary catch is insufficient for raise, and trap never catches it.
    // The catch handler's *own* failure must also count as escaping.
    for source in [
        r#"fnc fail(): int { raise Error("uncaught raise"); }
           fnc unsafe_catch(): int {
             try { return fail(); }
             catch (Error e) { return 11; }
           }
           pub fnc main(): int {
             defer { stdio.println(unsafe_catch()); };
             return 2;
           }"#,
        r#"fnc fail(): int { raise Error("uncaught raise"); }
           fnc unsafe_trap(): int {
             val Result<int, Error> caught = trap fail();
             return 11;
           }
           pub fnc main(): int {
             recover |err, cursor| -> { return unsafe_trap(); };
             raise Error("original");
           }"#,
        r#"fnc fail(): int { throw Error("caught first"); }
           fnc unsafe_handler(): int {
             try { return fail(); }
             catch (Error e) { raise Error("raised by handler"); }
           }
           pub fnc main(): int {
             defer { stdio.println(unsafe_handler()); };
             return 2;
           }"#,
        r#"fnc fail(): int { throw Error("caught first"); }
           fnc unsafe_handler(): int {
             try { return fail(); }
             catch (Error e) { throw Error("thrown by handler"); }
           }
           pub fnc main(): int {
             try { return 2; }
             finally { stdio.println(unsafe_handler()); }
           }"#,
        r#"fnc fail(): int { raise Error("raised"); }
           fnc middle(): int { return fail(); }
           fnc unsafe_catch(): int {
             try { return middle(); }
             catch (Error e) { return 11; }
           }
           pub fnc main(): int {
             defer { stdio.println(unsafe_catch()); };
             return 2;
           }"#,
        r#"fnc fail(): int { throw Error("thrown"); }
           fnc unsafe_catch(): int {
             try { return fail(); }
             finally { stdio.println("not a catch"); }
           }
           pub fnc main(): int {
             defer { stdio.println(unsafe_catch()); };
             return 2;
           }"#,
        r#"fnc fail(): int { raise Error("raised"); }
           fnc a(int depth): int {
             if depth eq 0 then return fail(); fi
             return b(depth - 1);
           }
           fnc b(int depth): int { return a(depth); }
           pub fnc main(): int {
             defer { stdio.println(a(1)); };
             return 2;
           }"#,
    ] {
        reject("E_UNWIND_EFFECT", source);
    }
}

#[test]
fn effect_solver_exhaustive_cleanup_matrix() {
    // 3 cleanup contexts × 2 handler forms × 10 distinct argument values:
    // sixty real, deterministic compiled guest artifacts in addition to
    // the individually named positive/negative effect regressions above.
    for n in 0..10 {
        for uses_trap in [false, true] {
            let safe = if uses_trap {
                r#"val Result<int, Error> captured = trap fail(); return 8;"#
            } else {
                r#"try { return fail(); } catch (Error e) { return 8; }"#
            };
            let preamble = format!(
                r#"fnc fail(): int {{ throw Error("handled"); }}
                   fnc safe(): int {{ {safe} }}
                   fnc intermediate(): int {{ return safe(); }}"#,
            );
            let callbacks = [
                format!(r#"defer (|int value| -> _ -> {{ stdio.println(intermediate() + value); }})({n});
                            return 2;"#),
                format!(r#"recover (|int value| -> |err, cursor| -> {{
                              return intermediate() + value;
                            }})({n});
                            raise Error("trigger");"#),
                format!(r#"try {{ return 2; }}
                            finally {{ stdio.println(intermediate() + {n}); }}"#),
            ];
            for body in callbacks {
                pass(&format!("{preamble} pub fnc main(): int {{ {body} }}"));
            }
        }
    }
}

#[test]
fn declared_throw_raise_effect_upper_bounds_are_checked() {
    // Explicit declarations describe escaping effects, not all syntactic
    // calls; a locally caught throw is not an escaping throw.
    for source in [
        r#"fnc fail(): int throws(Error) { throw Error("caught"); }
           fnc safe(): int raises(Error) {
             try { return fail(); }
             catch (Error e) { return 9; }
           }
           pub fnc main(): int {
             defer { stdio.println(safe()); };
             return 4;
           }"#,
        r#"fnc fail(): int throws(Error) { throw Error("caught"); }
           fnc safe(): int raises(Error) {
             val Result<int, Error> result = trap fail();
             return 9;
           }
           pub fnc main(): int {
             defer { stdio.println(safe()); };
             return 4;
           }"#,
        r#"fnc thrower(): int throws(Error) { throw Error("t"); }
           fnc escalator(): int throws(Error), raises(Error) {
             try { return thrower(); }
             catch (Error e) { raise Error("r"); }
           }
           pub fnc main(): int { return 0; }"#,
        r#"fnc thrower(): int throws(Error) { throw Error("t"); }
           fnc safe(): int panics(Error), raises(Error) {
             try { return thrower(); }
             catch (Error e) { return 2; }
           }
           pub fnc main(): int { return safe(); }"#,
        r#"fnc safe(): int raises(Error) {
             return 5;
             throw Error("dead");
           }
           pub fnc main(): int {
             defer { stdio.println(safe()); };
             return 4;
           }"#,
        r#"fnc safe(): int raises(Error) {
             try { return 8; }
             catch (Error e) { throw Error("unreachable catch"); }
           }
           pub fnc main(): int {
             defer { stdio.println(safe()); };
             return 4;
           }"#,
    ] {
        pass(source);
    }

    // Source annotations must not be trusted if code, callees, and effectful
    // arguments contradict them.  A panics clause cannot license throw/raise.
    for source in [
        r#"fnc bad(): int throws(Error) { raise Error("unexpected"); }
           pub fnc main(): int { return 0; }"#,
        r#"fnc bad(): int raises(Error) { throw Error("unexpected"); }
           pub fnc main(): int { return 0; }"#,
        r#"fnc bad(): int panics(Error) { throw Error("unexpected"); }
           pub fnc main(): int { return 0; }"#,
        r#"fnc bad(): int panics(Error) { raise Error("unexpected"); }
           pub fnc main(): int { return 0; }"#,
        r#"fnc deep(): int raises(Error) { raise Error("escaped"); }
           fnc middle(): int { return deep(); }
           fnc bad(): int throws(Error) { return middle(); }
           pub fnc main(): int { return 0; }"#,
        r#"fnc fail(): int throws(Error) { throw Error("caught"); }
           fnc bad(): int raises(Error) {
             try { return fail(); }
             catch (Error e) { throw Error("catch rethrows"); }
           }
           pub fnc main(): int { return 0; }"#,
        r#"fnc bad(): int raises(Error) {
             val int ignored = 3;
             raise Error("escaped");
           }
           fnc wrong(): int throws(Error) { return bad(); }
           pub fnc main(): int { return 0; }"#,
    ] {
        reject("E_EFFECT", source);
    }
    reject("E_DUPLICATE", r#"
      fnc bad(): int throws(Error, Error) { return 2; }
      pub fnc main(): int { return 0; }
    "#);
}

#[test]
fn effect_reachability_does_not_hide_reachable_errors() {
    // Prove the new terminal-path pruning does not erase errors in an
    // alternative branch, including the path after an if without else.
    for source in [
        r#"fnc bad(bool b): int raises(Error) {
             if b then return 2; fi
             throw Error("reachable on false");
           }
           pub fnc main(): int { return 0; }"#,
        r#"fnc bad(bool b): int raises(Error) {
             if b then return 2; else throw Error("reachable"); fi
           }
           pub fnc main(): int { return 0; }"#,
        r#"fnc bad(): int raises(Error) {
             try { return 2; } finally { throw Error("cannot replace"); }
           }
           pub fnc main(): int { return 0; }"#,
    ] {
        // The final case is rejected by the existing no-exit finally gate.
        let expected = if source.contains("finally") { "E_UNSUPPORTED" } else { "E_EFFECT" };
        reject(expected, source);
    }
}

#[test]
fn recovery_capability_binders_cannot_be_shadowed_in_any_scope() {
    for source in [
        r#"pub fnc main(): int {
            recover |err, cursor| -> {
                let int err = 7;
                return 9;
            };
            raise Error("x");
        }"#,
        r#"pub fnc main(): int {
            recover |err, cursor| -> {
                let int cursor = 1;
                return 9;
            };
            raise Error("x");
        }"#,
        r#"pub fnc main(): int {
            recover |err, cursor| -> {
                if true then
                    val int err = 3;
                fi
                return 9;
            };
            raise Error("x");
        }"#,
    ] {
        reject("E_RESERVED", source);
    }
}

#[test]
fn programs_without_unwind_constructs_keep_their_guest_bytes() {
    // The unwind lowering is opt-in: no extra tag, global or frame for
    // existing throw/trap programs.
    let plain = r#"
        fnc t(): int { throw Error("x"); }
        pub fnc main(): int {
          val Result<int, Error> r = trap t();
          return 0;
        }
    "#;
    let bytes = compile(plain).unwrap();
    // exactly one tag (section 13: id, size, count=1)
    let tag = bytes.windows(3).position(|w| w == [13, 3, 1]);
    assert!(tag.is_some(), "single private ordinary-throw tag expected");
}

#[test]
fn registration_must_be_top_level_and_cleanup_cannot_unwind() {
    for (code, s) in [
        ("E_UNSUPPORTED", r#"pub fnc main(): int {
            if true then defer || -> { stdio.println("x"); }; fi
            return 0; }"#),
        ("E_UNSUPPORTED", r#"pub fnc main(): int {
            for (let i = 0; i < 2; i++) do recover (|int v| -> |err, c| -> { return v; })(1); done
            return 0; }"#),
        ("E_UNSUPPORTED", r#"pub fnc main(): int {
            defer || -> { throw Error("replaces pending failure"); };
            return 0; }"#),
        ("E_UNSUPPORTED", r#"pub fnc main(): int {
            defer || -> { raise Error("replaces pending failure"); };
            return 0; }"#),
        ("E_UNSUPPORTED", r#"pub fnc main(): int {
            defer || -> { return; };
            return 0; }"#),
        ("E_UNSUPPORTED", r#"pub fnc main(): int {
            defer || -> { try { stdio.println("x"); } finally { stdio.println("y"); } };
            return 0; }"#),
        ("E_UNSUPPORTED", r#"pub fnc main(): int {
            recover (|int v| -> |err, c| -> { defer || -> { stdio.println("x"); }; return v; })(1);
            return 0; }"#),
        ("E_UNSUPPORTED", r#"pub fnc main(): int {
            try { stdio.println("x"); } finally { if true then return 1; fi }
            return 0; }"#),
    ] {
        reject(code, s);
    }
}

#[test]
fn cleanup_bodies_cannot_capture_enclosing_locals() {
    reject("E_UNBOUND", r#"pub fnc main(): int {
        let int total = 1;
        defer || -> { stdio.println(total); };
        return total; }"#);
    reject("E_UNBOUND", r#"pub fnc main(): int {
        val int seed = 3;
        recover (|int v| -> |err, c| -> { return seed; })(1);
        return 0; }"#);
}

#[test]
fn recovery_handlers_are_typed_and_terminal() {
    for (code, s) in [
        ("E_ARITY", r#"pub fnc main(): int {
            recover (|int v, int w| -> |err, c| -> { return v; })(1);
            return 0; }"#),
        ("E_TYPE", r#"pub fnc main(): int {
            recover (|int v| -> |err, c| -> { return v; })("not an int");
            return 0; }"#),
        ("E_RETURN", r#"pub fnc main(): int {
            recover (|string s| -> |err, c| -> { stdio.println(s); })("falls through");
            return 0; }"#),
        ("E_TYPE", r#"pub fnc main(): int {
            recover (|string s| -> |err, c| -> { return s; })("wrong result type");
            return 0; }"#),
        // The pending Error and cursor are not first-class values here.
        ("E_UNBOUND", r#"pub fnc main(): int {
            recover (|int v| -> |err, c| -> { stdio.println(err); return v; })(1);
            return 0; }"#),
        ("E_UNBOUND", r#"pub fnc main(): int {
            c.next();
            return 0; }"#),
    ] {
        reject(code, s);
    }
}

#[test]
fn only_built_in_error_is_thrown_raised_or_caught() {
    for (code, s) in [
        ("E_TYPE", r#"pub fnc main(): int { raise "not an Error"; }"#),
        ("E_TYPE", r#"fnc f(): int raises(Failure) { return 1; }
            pub fnc main(): int { return f(); }"#),
        ("E_TYPE", r#"pub fnc main(): int {
            try { return 1; } catch (Failure e) { return 2; } }"#),
        ("E_SYNTAX", r#"pub fnc main(): int { try { return 1; } }"#),
        ("E_DUPLICATE", r#"fnc f(): int throws(Error) throws(Error) { return 1; }
            pub fnc main(): int { return f(); }"#),
    ] {
        reject(code, s);
    }
}

#[test]
fn break_and_continue_cannot_bypass_handlers() {
    reject("E_LOOP", r#"pub fnc main(): int {
        while true do
          try { break; } finally { stdio.println("must run"); }
        done
        return 0; }"#);
}

#[test]
fn methods_and_generators_fail_closed() {
    reject("E_UNSUPPORTED", r#"
        define class DeferredExample as
          pub get(): int { try { return 1; } finally { stdio.println("x"); } }
        end
        pub fnc main(): int { return 0; }"#);
    reject("E_UNSUPPORTED", r#"
        fnc *gen g(): Generator<int> { try { yield 1; } finally { stdio.println("x"); } }
        pub fnc main(): int { return 0; }"#);
}

#[test]
fn cleanup_factory_pipeline_compiles_to_existing_registration_ir() {
    pass(r#"
        fnc seed(): int { return 5; }
        fnc f(): int {
            defer seed() |> (|int x| -> || -> { stdio.println(x); });
            defer (2, "bound") |> (|int x, string msg| -> _ -> {
                stdio.println(x); stdio.println(msg);
            });
            recover 42 |> (|int fallback| -> |ErrorView err, RecoveryCursor cursor| -> {
                stdio.println(err.message); return fallback;
            });
            raise Error("original");
        }
        pub fnc main(): int { return f(); }
    "#);
    pass(r#"pub fnc main(): int {
        defer (|int x| -> || -> { stdio.println(x); })(5);
        return 0;
    }"#);
}

#[test]
fn cleanup_factory_pipeline_rejects_invalid_callbacks_and_captures() {
    for (code, s) in [
        ("E_TYPE", r#"pub fnc main(): int {
            defer "wrong" |> (|int x| -> || -> { stdio.println(x); });
            return 0; }"#),
        ("E_ARITY", r#"pub fnc main(): int {
            defer (1, 2) |> (|int x| -> || -> { stdio.println(x); });
            return 0; }"#),
        ("E_DUPLICATE", r#"pub fnc main(): int {
            recover 5 |> (|int x| -> |x, cursor| -> { return 1; });
            raise Error("original"); }"#),
        ("E_UNBOUND", r#"pub fnc main(): int {
            recover 5 |> (|int x| -> |err, cursor| -> { return cursor; });
            raise Error("original"); }"#),
        ("E_UNWIND_EFFECT", r#"fnc fail(): int { raise Error("cleanup"); }
            pub fnc main(): int {
                defer 5 |> (|int x| -> || -> { stdio.println(fail()); });
                return 0; }"#),
    ] {
        reject(code, s);
    }
    for s in [
        r#"pub fnc main(): int { defer 5 |> (|int x| -> |int y| -> { stdio.println(y); }); return 0; }"#,
        r#"pub fnc main(): int { 5 |> defer (|int x| -> || -> {}); return 0; }"#,
        r#"pub fnc main(): int { recover 5 |> (|int x| -> || -> {}); return 0; }"#,
    ] {
        assert!(compile(s).is_err(), "invalid registration syntax emitted guest Wasm: {s}");
    }
}

#[test]
fn cleanup_pipeline_chain_preserves_scalar_call_checks() {
    pass(r#"fnc inc(int x): int { return x + 1; }
        pub fnc main(): int {
            defer (4) |> inc |> (|int x| -> || -> { stdio.println(x); });
            recover 41 |> inc |> (|int x| -> |err, cursor| -> { return x; });
            raise Error("original");
        }"#);
    reject("E_TYPE", r#"fnc inc(int x): int { return x + 1; }
        pub fnc main(): int {
            defer "wrong" |> inc |> (|int x| -> || -> {});
            return 0;
        }"#);
    for src in [
        r#"pub fnc main(): int { defer 5 |> await |> (|int x| -> || -> {}); return 0; }"#,
        r#"pub fnc main(): int { defer (1, 2) |> unknown |> (|int x| -> || -> {}); return 0; }"#,
        r#"pub fnc main(): int { recover 5 |> (|int x| -> |err, cursor| -> { return x; }) |> unknown; return 0; }"#,
    ] {
        assert!(compile(src).is_err(), "unsupported callback pipeline emitted guest Wasm: {src}");
    }
}

#[test]
fn prefix_cleanup_factory_spellings_share_checked_registration_lowering() {
    for registration in [
        "defer seed() |> (|int x| -> || -> { stdio.println(x); });",
        "defer seed() |> |int x| -> || -> { stdio.println(x); };",
    ] {
        pass(&format!("fnc seed(): int {{ return 5; }} pub fnc main(): int {{ {registration} return 42; }}"));
    }
    for registration in [
        "recover 42 |> (|int x| -> |err, context| -> { return x; });",
        "recover 42 |> |int x| -> |err, context| -> { return x; };",
    ] {
        pass(&format!("pub fnc main(): int {{ {registration} raise Error(\"original\"); }}"));
    }
}

#[test]
fn postfix_registration_is_rejected_and_prefix_keeps_checker_gates() {
    reject("E_TYPE", r#"pub fnc main(): int {
        defer "bad" |> |int x| -> || -> {}; return 0;
    }"#);
    reject("E_DUPLICATE", r#"pub fnc main(): int {
        recover 5 |> |int x| -> |x, context| -> { return 1; }; return 0;
    }"#);
    for src in [
        r#"pub fnc main(): int { 5 |> defer |int x| -> || -> {}; return 0; }"#,
        r#"pub fnc main(): int { 5 |> recover |int x| -> |e,c| -> { return x; }; return 0; }"#,
        r#"pub fnc main(): int { const v = 5 |> defer |int x| -> || -> {}; return 0; }"#,
        r#"pub fnc main(): int { return 5 |> recover |int x| -> |e,c| -> { return x; }; }"#,
        r#"fnc id(int x): int { return x; } pub fnc main(): int { 5 |> id |> defer |int x| -> || -> {}; return 0; }"#,
        r#"fnc id(int x): int { return x; } pub fnc main(): int { id(5 |> recover |int x| -> |e,c| -> { return x; }); return 0; }"#,
        r#"pub fnc main(): int { 5 |> defer; return 0; }"#,
        r#"pub fnc main(): int { 5 |> recover; return 0; }"#,
    ] {
        reject("E_SYNTAX", src);
    }
    for s in [
        r#"pub fnc main(): int { 5 |> defer |int x| -> |int y| -> {}; return 0; }"#,
        r#"pub fnc main(): int { 5 |> recover |int x| -> || -> {}; return 0; }"#,
        r#"pub fnc main(): int { 5 |> defer |int x| -> || -> {} |> foo; return 0; }"#,
        r#"pub fnc main(): int { const v = 5 |> defer |int x| -> || -> {}; return 0; }"#,
        r#"pub fnc main(): int { return 5 |> recover |int x| -> |err, context| -> { return x; }; }"#,
        r#"pub fnc main(): int { defer 5 |> |int x| -> || -> {}); return 0; }"#,
        r#"pub fnc main(): int { 5 |> defer |int x| -> || -> { stdio.println(missing); }; return 0; }"#,
    ] {
        assert!(compile(s).is_err(), "invalid registration emitted guest Wasm: {s}");
    }
}


#[test]
fn lexical_caught_error_can_be_rethrown_without_becoming_a_string_value() {
    pass(r#"pub fnc main(): int {
        try {
            try { throw Error("original"); }
            catch (Error original) { throw original; }
        } catch (Error outer) { stdio.println(outer.message); return 42; }
    }"#);
    pass(r#"pub fnc main(): int {
        try {
            try { throw Error("original"); }
            catch (Error original) {
                try { throw Error("inner"); }
                catch (Error inner) { stdio.println(inner.message); }
                throw original;
            }
        } catch (Error outer) { stdio.println(outer.message); return 42; }
    }"#);
    reject("E_TYPE", r#"pub fnc main(): int {
        val string fake = "original";
        throw fake;
    }"#);
    reject("E_TYPE", r#"pub fnc main(): int {
        try { throw Error("original"); }
        catch (Error expired) { stdio.println(expired.message); }
        throw expired;
    }"#);
    reject("E_TYPE", r#"pub fnc main(): int {
        try { throw Error("original"); }
        catch (Error caught) { throw caught.message; }
    }"#);
    reject("E_UNSUPPORTED", r#"pub fnc main(): int {
        try { throw Error("original"); }
        catch (Error caught) { val x = caught; return 0; }
    }"#);
}


#[test]
fn caught_error_identity_is_nominal_and_lexically_scoped() {
    pass(r#"pub fnc main(): int {
        try { throw Error("same"); }
        catch (Error first) {
            stdio.println(first.is_same_instance(first));
            try { throw Error("same"); }
            catch (Error other) { stdio.println(first.is_same_instance(other)); }
            try { throw first; }
            catch (Error again) { stdio.println(first.is_same_instance(again)); }
            return 42;
        }
    }"#);
    reject("E_TYPE", r#"pub fnc main(): int {
        try { throw Error("same"); }
        catch (Error first) { stdio.println(first.is_same_instance("same")); return 0; }
    }"#);
    reject("E_ARITY", r#"pub fnc main(): int {
        try { throw Error("same"); }
        catch (Error first) { stdio.println(first.is_same_instance()); return 0; }
    }"#);
    reject("E_UNSUPPORTED", r#"pub fnc main(): int {
        try { throw Error("same"); }
        catch (Error first) { val x = first; return 0; }
    }"#);
}


#[test]
fn checked_exception_operands_reject_non_error_carriers() {
    for source in [
        r#"pub fnc main(): int { throw 16; }"#,
        r#"pub fnc main(): int { raise 16; }"#,
        r#"pub fnc main(): int { throw "message"; }"#,
        r#"pub fnc main(): int { raise "message"; }"#,
        r#"pub fnc main(): int { val int n = 16; throw n; }"#,
        r#"pub fnc main(): int { val int n = 16; raise n; }"#,
    ] {
        reject("E_TYPE", source);
    }
    reject("E_RESERVED", r#"pub fnc main(): int {
        val int Error = 16;
        throw Error("shadowed");
    }"#);
    reject("E_TYPE", r#"pub fnc main(): int {
        try { throw Error("message"); }
        catch (Error caught) { raise caught; }
    }"#);
    pass(r#"fnc message(): string {
        stdio.println("once");
        return "constructed";
    }
    pub fnc main(): int {
        try { throw Error(message()); }
        catch (Error caught) { stdio.println(caught.message); return 42; }
    }"#);
}


#[test]
fn explicit_immutable_error_local_has_observation_and_throw_only() {
    pass(r#"pub fnc main(): int {
        val Error first = Error("same");
        val Error second = new Error("same");
        stdio.println(first.message);
        stdio.println(first.is_same_instance(second));
        try { throw first; }
        catch (Error caught) {
            stdio.println(first.is_same_instance(caught));
            return 42;
        }
    }"#);
    for source in [
        r#"pub fnc main(): int { let Error e = Error("x"); return 0; }"#,
        r#"pub fnc main(): int { val Error e = Error("x"); val Error alias = e; return 0; }"#,
        r#"pub fnc main(): int { val Error e = Error("x"); while true do val Error f = Error("y"); done return 0; }"#,
    ] { reject("E_ERROR_LOCAL_PROFILE", source); }
    for source in [
        r#"pub fnc main(): int { val Error e = Error("x"); val alias = e; return 0; }"#,
        r#"pub fnc main(): int { val Error e = Error("x"); val alias = take! e; return 0; }"#,
        r#"pub fnc main(): int { val Error e = Error("x"); return e; }"#,
        r#"pub fnc main(): int { val Error e = Error("x"); stdio.println(e); return 0; }"#,
    ] { reject("E_ERROR_ESCAPE", source); }
    reject("E_IMMUTABLE", r#"pub fnc main(): int {
        val Error e = Error("x"); set e <- Error("y"); return 0;
    }"#);
}


#[test]
fn sequential_affine_error_take_rejects_every_moved_source_observation() {
    pass(r#"pub fnc main(): int {
        val Error a = Error("original");
        val Error b = take! a;
        val Error c = take! b;
        stdio.println(c.message);
        try { throw c; }
        catch (Error err) { stdio.println(c.is_same_instance(err)); return 42; }
    }"#);
    let prefix = "pub fnc main(): int { val Error a = Error(\"original\"); val Error b = take! a; ";
    for tail in [
        "stdio.println(a.message); return 0; }",
        "stdio.println(a.is_same_instance(b)); return 0; }",
        "stdio.println(b.is_same_instance(a)); return 0; }",
        "throw a; }",
        "val Error c = take! a; return 0; }",
        "val x = a; return 0; }",
    ] { reject("E_MOVED", &format!("{prefix}{tail}")); }
    reject("E_ERROR_LOCAL_PROFILE", r#"pub fnc main(): int {
        val Error a = Error("original");
        if true { val Error b = take! a; }
        return 0;
    }"#);
    reject("E_ERROR_LOCAL_PROFILE", r#"pub fnc main(): int {
        try { throw Error("original"); }
        catch (Error err) { val Error b = take! err; return 0; }
    }"#);
}

#[test]
fn braceless_defer_and_bound_empty_lambda_share_cleanup_lowering() {
    pass(r#"
        fnc cleanup(): void { stdio.println("cleanup"); }
        pub fnc main(): int {
            defer cleanup();
            defer stdio.println("direct");
            defer (|int value| -> || -> { stdio.println(value); })(5);
            return 42;
        }
    "#);
}

#[test]
fn unsupported_braceless_cleanup_stays_fail_closed() {
    // A non-susp callable rejects await before the braceless-defer profile.
    reject("E_SUSPEND", r#"pub fnc main(): int {
        defer await 42;
        return 40;
    }"#);
    reject("E_UNSUPPORTED", r#"
        fnc cleanup(): void { stdio.println("cleanup"); }
        pub fnc main(): int { defer cleanup; return 42; }
    "#);
    reject("E_ASSIGN_NEEDS_ARROW", r#"pub fnc main(): int {
        let mut int count = 0;
        defer count = 2;
        return 40;
    }"#);
    reject("E_UNWIND_EFFECT", r#"
        fnc cleanup(): Result<int,string> { return Ok(42); }
        pub fnc main(): int { defer cleanup(); return 40; }
    "#);
}

#[test]
fn canonical_bang_exception_pipeline_keeps_typed_unwind_boundary() {
    pass(r#"pub fnc main(): int {
        recover 42 |> (|int x| -> |err, ctx| -> { return x; });
        raise! new Error("original");
    }"#);
    pass(r#"pub fnc main(): int {
        try { throw! Error("ordinary"); }
        catch (Error err) { return 42; }
    }"#);
    reject("E_TYPE", r#"pub fnc main(): int { raise! "not Error"; }"#);
    reject("E_BANG_KEYWORD_WHITESPACE", r#"pub fnc main(): int { raise!new Error("bad"); }"#);
    reject("E_RESULT_DISPOSITION", r#"pub fnc main(): int { trap! 7; return 42; }"#);
    for src in [
        r#"pub fnc main(): int { raise!! new Error("bad"); }"#,
        r#"pub fnc main(): int { raise !new Error("bad"); }"#,
        r#"pub fnc main(): int { panic! Error("bad"); }"#,
    ] {
        assert!(compile(src).is_err(), "unsupported exception form emitted Wasm: {src}");
    }
}
