//! New nominal declaration/constructor syntax must use the existing checked
//! class constructor path, never an unlocked state or identity-bearing struct.
use atto_compiler::{compile, lexer::lex};
use atto_compiler::target_syntax::{parse_target_declarations, lower_class_receivers};

const CLASS: &str = r#"
    declare class Counter;
    define class Counter as
        pub let int value = 0;
    end
    pub constructor (Counter)(int initial): self {
        self.value = initial;
    }
    pub mtd (Counter self) get_value(): int {
        return self.value;
    }
    pub fnc main(): int {
        val counter = new Counter(42);
        return counter.get_value();
    }
"#;

#[test]
fn forward_class_constructor_and_receiver_lower_through_existing_checked_ast() {
    let toks = lex(CLASS).unwrap();
    let h = parse_target_declarations(&toks).unwrap();
    assert_eq!(h.class_forwards, ["Counter"]);
    assert_eq!(h.classes, ["Counter"]);
    assert_eq!(h.constructors.len(), 1);
    assert_eq!(h.receivers.len(), 1);
    let lowered = lower_class_receivers(&toks, &h).unwrap();
    assert!(!lowered.iter().any(|t| matches!(&t.tok, atto_compiler::lexer::Tok::Ident(s) if s == "declare")));
    let wasm = compile(CLASS).expect("existing class ctor/receiver must emit real checked Wasm");
    assert_eq!(&wasm[0..8], &[0, 97, 115, 109, 1, 0, 0, 0]);
    assert_eq!(wasm, compile(CLASS).unwrap(), "deterministic guest output");
}

#[test]
fn constructor_header_uses_nominal_owner_and_self_result() {
    let source = "define class C as end pub constructor (C)(): self {} pub fnc main(): int { val c = new C(); return 7; }";
    let h = parse_target_declarations(&lex(source).unwrap()).unwrap();
    assert_eq!(h.constructors.len(), 1);
    assert_eq!(h.constructors[0].owner, "C");
    assert!(compile(source).is_ok(), "stateless class ctor must use existing AST");
}

#[test]
fn guarded_class_state_parses_but_never_downgrades_to_unlocked_fields() {
    let state = r#"
        declare class Counter;
        define state on class Counter as { let int count = 0; }
        pub constructor (Counter)(int initial): self {
          self.handle_state(critical-write |s| -> {s.count = initial;});
        }
    "#;
    let h = parse_target_declarations(&lex(state).unwrap()).unwrap();
    assert_eq!(h.state_owners, ["Counter"]);
    assert_eq!(compile(state).unwrap_err().code, "E_UNSUPPORTED");
    let d = compile("declare class C; define state on class C as {").unwrap_err();
    assert_eq!(d.code, "E_EOF");
    let d = compile("define state on class Missing as {}").unwrap_err();
    assert_eq!(d.code, "E_UNBOUND");
}

#[test]
fn struct_receivers_cannot_silently_use_heap_class_shape_lowering() {
    for source in [
        "define struct Point as int x; end mtd (Point self) get(): int {return self.x;}",
        "define struct Point as int x; end constructor (Point)(int x): self {self.x = x;}",
        "declare struct Point; pub mtd (Point self) get(): int {return 1;}",
    ] {
        let d = compile(source).unwrap_err();
        assert_eq!(d.code, "E_UNSUPPORTED", "{source}: {d}");
    }
}

#[test]
fn constructor_ownership_linking_and_duplicate_headers_fail_closed() {
    for (source, expected) in [
        ("pub constructor (Missing)(): self {}", "E_UNBOUND"),
        ("declare actor A; pub constructor (A)(): self {}", "E_ACTOR"),
        ("define class C as constructor() {} end constructor (C)(): self {}", "E_DUPLICATE"),
        ("define class C as end constructor (C)(): self {} constructor (C)(int x): self {}", "E_DUPLICATE"),
        ("declare class C; constructor (C)(): self {}", "E_UNSUPPORTED"),
    ] {
        let d = compile(source).unwrap_err();
        assert_eq!(d.code, expected, "{source}: {d}");
    }
}

#[test]
fn constructor_whitespace_aliases_have_same_tokens_ast_and_guest_bytes() {
    let headers = [
        "constructor (Counter)(int initial)",
        "constructor (Counter) (int initial)",
        "constructor(Counter) (int initial)",
    ];
    let mut canonical_tokens = None;
    let mut canonical_lowered = None;
    let mut canonical_wasm = None;
    for header in headers {
        let source = format!(r#"
            define class Counter as
                pub let int value = 0;
            end
            pub {header}: self {{
                self.value = initial;
            }}
            pub fnc main(): int {{
                val counter = new Counter(42);
                return counter.value;
            }}
        "#);
        let tokens = lex(&source).unwrap();
        let parsed = parse_target_declarations(&tokens).unwrap();
        assert_eq!(parsed.classes, ["Counter"]);
        assert_eq!(parsed.constructors.len(), 1);
        assert_eq!(parsed.constructors[0].owner, "Counter");
        assert!(parsed.constructors[0].public);
        let lexemes = tokens.iter().map(|t| t.tok.clone()).collect::<Vec<_>>();
        if let Some(ref baseline) = canonical_tokens {
            assert_eq!(&lexemes, baseline, "constructor spacing changed token sequence");
        } else {
            canonical_tokens = Some(lexemes);
        }
        let lowered = lower_class_receivers(&tokens, &parsed).unwrap();
        let lexemes = lowered.iter().map(|t| t.tok.clone()).collect::<Vec<_>>();
        if let Some(ref baseline) = canonical_lowered {
            assert_eq!(&lexemes, baseline, "constructor spacing changed lowered AST tokens");
        } else {
            canonical_lowered = Some(lexemes);
        }
        let wasm = compile(&source).expect("all three forms must compile to checked class guest");
        assert_eq!(&wasm[..8], &[0, 97, 115, 109, 1, 0, 0, 0]);
        if let Some(ref baseline) = canonical_wasm {
            assert_eq!(&wasm, baseline, "constructor spacing changed Wasm guest bytes");
        } else {
            canonical_wasm = Some(wasm);
        }
    }
}

#[test]
fn whitespace_variations_do_not_create_constructor_overloads() {
    let source = r#"
        define class Counter as end
        constructor (Counter)(): self {}
        constructor(Counter) (): self {}
    "#;
    let error = parse_target_declarations(&lex(source).unwrap()).unwrap_err();
    assert_eq!(error.code, "E_DUPLICATE");
    let error = compile(source).unwrap_err();
    assert_eq!(error.code, "E_DUPLICATE");

    for source in [
        "define class Counter as end constructor (Counter)(int initial): self",
        "define class Counter as end constructor (Counter) (int initial): self",
        "define class Counter as end constructor(Counter) (int initial): self",
    ] {
        assert!(compile(source).is_err(), "header without a body is incomplete");
    }
}

#[test]
fn existing_standalone_state_syntax_bypasses_out_of_line_class_state_proposal() {
    let valid = include_str!("fixtures/pass/180-standalone-state-critical.atto");
    let guest = compile(valid).expect("standalone state must retain its old checked lowering");
    assert_eq!(&guest[..8], b"\0asm\x01\0\0\0");
    let invalid = include_str!("fixtures/fail/180-state-unguarded-self.atto");
    let diagnostic = compile(invalid).expect_err("unguarded state must still fail closed");
    assert_eq!(diagnostic.code, "E_STATE_ACCESS", "{diagnostic}");
}

#[test]
fn out_of_line_constructor_self_is_not_publishable_before_completion() {
    // The out-of-line constructor's 'self' is a construction place, not a
    // borrowable, publishable ordinary object. A hostile caller must not be
    // able to observe partially initialized fields or leak the object.
    for body in [
        "leak(self);",
        "val aliased = self;",
        "return self;",
        "self.get_value();",
        "leak( (self) );",
    ] {
        let source = format!(r#"
            define class Counter as
                pub let int value = 0;
                get_value(): int {{ return self.value; }}
            end
            fnc leak(Counter value): void {{ }}
            constructor(Counter) (int initial): self {{ {body} }}
            pub fnc main(): int {{ val c = new Counter(42); return c.value; }}
        "#);
        let e = compile(&source).expect_err("under-construction self must fail closed");
        assert_eq!(e.code, "E_OWNERSHIP", "{body}: {e}");
    }
}

#[test]
fn out_of_line_constructor_field_writes_and_quoted_self_remain_valid() {
    let source = r#"
        define class Counter as
            pub let int value = 0;
        end
        constructor (Counter) (int initial): self {
            // self is mentioned here but comments are not AST identifiers.
            val note = "self is a construction capability";
            self.value = initial;
        }
        pub fnc main(): int {
            val c = new Counter(42);
            return c.value;
        }
    "#;
    let guest = compile(source).expect("lexically safe field writes must still compile");
    assert_eq!(&guest[..8], b"\0asm\x01\0\0\0");
    assert_eq!(guest, compile(source).unwrap());
}

#[test]
fn inline_constructor_matches_out_of_line_prepublication_ownership() {
    // Issue #362: legacy inline class constructors previously dispatched
    // self.method() while the same source under an out-of-line constructor
    // was rejected by an independent lexical gate. Both use the checked
    // production ClassDecl constructor body now.
    let rejected = [
        "publish(self);",
        "val alias = self;",
        "return self;",
        "self.peek();",
        "if initial eq 42 then self.peek(); fi",
        "take! self;",
    ];
    for body in rejected {
        let inline = format!(r#"
            define class Counter as
                pub let int value = 0;
                constructor(int initial) {{ {body} }}
                pub peek(): int {{ return self.value; }}
            end
            fnc publish(Counter c): void {{ }}
            pub fnc main(): int {{ val c = new Counter(42); return c.peek(); }}
        "#);
        let external = format!(r#"
            define class Counter as
                pub let int value = 0;
                pub peek(): int {{ return self.value; }}
            end
            constructor (Counter)(int initial): self {{ {body} }}
            fnc publish(Counter c): void {{ }}
            pub fnc main(): int {{ val c = new Counter(42); return c.peek(); }}
        "#);
        for (kind, source) in [("inline", inline), ("out-of-line", external)] {
            let d = compile(&source).expect_err("construction self must not escape or dispatch");
            assert_eq!(d.code, "E_OWNERSHIP", "{kind}: {body}: {d}");
        }
    }
}

#[test]
fn constructor_shared_guard_allows_direct_field_initialization_and_postpublication_dispatch() {
    let inline = r#"
        define class Counter as
            pub let int value = 0;
            constructor(int initial) {
                // "self.peek()" in a comment is not an executable call.
                val note = "self.peek()";
                self.value = initial;
            }
            pub peek(): int { return self.value; }
        end
        pub fnc main(): int {
            val c = new Counter(42);
            return c.peek();
        }
    "#;
    let external = r#"
        define class Counter as
            pub let int value = 0;
            pub peek(): int { return self.value; }
        end
        constructor(Counter) (int initial): self {
            val note = "self.peek()";
            self.value = initial;
        }
        pub fnc main(): int {
            val c = new Counter(42);
            return c.peek();
        }
    "#;
    for source in [inline, external] {
        let bytes = compile(source).expect("safe field writes must emit guest Wasm");
        assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
        assert_eq!(bytes, compile(source).unwrap(), "deterministic binary");
    }
}

#[test]
fn deferred_final_initializes_exactly_once_on_all_normal_constructor_paths() {
    let base = r#"
        define class Ticket as
            pub final int id;
            pub let int other = 0;
            constructor(int initial) {
                if initial eq 42 then
                    self.id = initial;
                else
                    self.id = 7;
                fi
            }
            pub get_id(): int { return self.id; }
        end
        pub fnc main(): int {
            val ticket = new Ticket(42);
            return ticket.get_id();
        }
    "#;
    let wasm = compile(base).expect("both branches initialize deferred final field");
    assert_eq!(&wasm[..8], b"\0asm\x01\0\0\0");
    assert_eq!(wasm, compile(base).unwrap(), "deterministic guest binary");
}

#[test]
fn deferred_final_normal_fallthrough_reads_and_double_writes_are_rejected() {
    let invalid = [
        ("", "E_INIT"),
        ("if initial eq 42 then self.id = initial; fi", "E_INIT"),
        ("val readback = self.id; self.id = initial;", "E_INIT_READ"),
        ("self.id = self.id;", "E_INIT_READ"),
        ("self.id = initial; self.id = 3;", "E_INIT_ONCE"),
        ("if initial eq 42 then self.id = 42; fi self.id = 7;", "E_INIT_ONCE"),
        ("return;", "E_INIT"),
        ("while initial eq 42 do self.id = 1; done", "E_INIT_FLOW"),
    ];
    for (body, code) in invalid {
        let source = format!(r#"
            define class Ticket as
                pub final int id;
                constructor(int initial) {{ {body} }}
            end
            pub fnc main(): int {{ val ticket = new Ticket(42); return ticket.id; }}
        "#);
        let e = compile(&source).expect_err("unsafe deferred final must fail compilation");
        assert_eq!(e.code, code, "{body}: {e}");
    }
}

#[test]
fn deferred_final_missing_constructor_or_initialized_final_rebinding_fails() {
    let no_ctor = r#"
        define class Ticket as
            pub final int id;
        end
        pub fnc main(): int { val ticket = new Ticket(); return ticket.id; }
    "#;
    assert_eq!(compile(no_ctor).unwrap_err().code, "E_INIT");
    let bound = r#"
        define class Ticket as
            pub final int id = 5;
            constructor(int value) { self.id = value; }
        end
        pub fnc main(): int { val ticket = new Ticket(42); return ticket.id; }
    "#;
    assert_eq!(compile(bound).unwrap_err().code, "E_IMMUTABLE");
}

#[test]
fn deferred_final_supports_out_of_line_constructor_with_same_flow_rules() {
    let valid = r#"
        define class Ticket as
            pub final int id;
        end
        constructor (Ticket)(int input): self {
            self.id = input;
        }
        pub fnc main(): int { val t = new Ticket(42); return t.id; }
    "#;
    assert_eq!(&compile(valid).unwrap()[..8], b"\0asm\x01\0\0\0");
    let invalid = valid.replace("self.id = input;", "val readback = self.id; self.id = input;");
    assert_eq!(compile(&invalid).unwrap_err().code, "E_INIT_READ");
}

#[test]
fn deferred_final_multi_field_branch_join_preserves_exactly_once_and_defaults() {
    // All of these paths must be proven initialized independently. A
    // declaration-initialized val field is not a deferred final obligation.
    let source = r#"
        define class Pair as
            pub final int left;
            pub final int right;
            pub val int base = 0;
            constructor(int initial) {
                if initial eq 42 then
                    self.left = initial;
                    self.right = 0;
                else
                    self.right = initial;
                    self.left = 0;
                fi
            }
            pub total(): int { return self.left + self.right + self.base; }
        end
        pub fnc main(): int {
            val pair = new Pair(42);
            return pair.total();
        }
    "#;
    let wasm = compile(source).expect("both finals are initialized on every path");
    assert_eq!(&wasm[..8], b"\0asm\x01\0\0\0");
    assert_eq!(wasm, compile(source).unwrap(), "deterministic Wasm output");

    let existing_defaults = r#"
        define class Counter as
            pub val int count = 42;
        end
        pub fnc main(): int { val c = new Counter(); return c.count; }
    "#;
    assert_eq!(&compile(existing_defaults).unwrap()[..8], b"\0asm\x01\0\0\0");
}

#[test]
fn deferred_final_multi_field_partial_or_duplicate_branches_fail_closed() {
    for (body, expected) in [
        ("self.left = initial;", "E_INIT"),
        ("if initial eq 42 then self.left = initial; self.right = 0; else self.left = initial; fi", "E_INIT"),
        ("if initial eq 42 then self.left = initial; fi self.left = 3; self.right = 0;", "E_INIT_ONCE"),
        ("if initial eq 42 then self.left = initial; return; else self.right = 0; fi", "E_INIT"),
        ("self.right = self.left; self.left = initial;", "E_INIT_READ"),
    ] {
        let program = format!(r#"
            define class Pair as
                pub final int left;
                pub final int right;
                constructor(int initial) {{ {body} }}
            end
            pub fnc main(): int {{ val pair = new Pair(42); return pair.left; }}
        "#);
        let diagnostic = compile(&program).expect_err("must not publish incomplete class");
        assert_eq!(diagnostic.code, expected, "{body}: {diagnostic}");
    }
}

#[test]
fn nonfinal_missing_initializer_never_gets_an_implicit_zero_value() {
    // Without a constructor nothing can assign the field. 'const' never
    // leaves its value to a constructor.
    for (declaration, code) in [
        ("pub let int count;", "E_INIT"),
        ("pub val int count;", "E_INIT"),
        ("pub const int count;", "E_UNSUPPORTED"),
        ("pub int count;", "E_INIT"),
    ] {
        let program = format!(r#"
            define class Counter as
                {declaration}
            end
            pub fnc main(): int {{ val c = new Counter(); return c.count; }}
        "#);
        let error = compile(&program).expect_err("non-final declaration without initializer must fail");
        assert_eq!(error.code, code, "{declaration}: {error}");
    }
}

#[test]
fn checked_ast_cannot_synthesize_missing_initializer_for_nonfinal_fields() {
    // This bypasses the source parser's no-initializer rule deliberately:
    // future specialized lowerings can construct AST fields directly. The
    // central checker must still reject absent initializers before codegen.
    for field in [
        "pub let int count = 42;",
        "pub val int count = 42;",
        "pub const int count = 42;",
        "pub int count = 42;",
    ] {
        let source = format!(r#"
            define class Counter as
                {field}
            end
            pub fnc main(): int {{
                val c = new Counter();
                return c.count;
            }}
        "#);
        let toks = lex(&source).expect("valid source tokens");
        let mut ast = atto_compiler::parser::Parser::new(toks)
            .parse_program().expect("valid source AST");
        assert_eq!(ast.classes.len(), 1, "{field}");
        assert_eq!(ast.classes[0].fields.len(), 1, "{field}");
        ast.classes[0].fields[0].init = None; // simulate unsafe future rewrite
        let diagnostic = atto_compiler::check::check(&ast)
            .expect_err("cannot lower synthesized missing initializer");
        assert_eq!(diagnostic.code, "E_INIT", "{field}: {diagnostic}");
    }
}

#[test]
fn protected_state_ast_cannot_inherit_deferred_final_authority() {
    // A source rewrite may synthesize a protected-state container from an
    // ordinary class AST. Its schema still requires a declaration initializer.
    let source = r#"
        define class Counter as
            pub final int count;
            constructor() { self.count = 42; }
        end
        pub fnc main(): int { val c = new Counter(); return c.count; }
    "#;
    let mut ast = atto_compiler::parser::Parser::new(lex(source).unwrap())
        .parse_program().expect("valid ordinary class AST");
    assert_eq!(ast.classes.len(), 1);
    assert!(ast.classes[0].fields[0].init.is_none());
    ast.classes[0].state_container = true;
    let diagnostic = atto_compiler::check::check(&ast)
        .expect_err("protected state cannot use ordinary class initialization authority");
    assert_eq!(diagnostic.code, "E_INIT", "{diagnostic}");
    assert!(diagnostic.to_string().contains("protected state field"));
}

fn class_p(fields: &str, body: &str) -> String {
    format!(r#"
        define class P as
            {fields}
            constructor(int x, int y) {{ {body} }}
        end
        pub fnc main(): int {{ val p = new P(19, 23); return p.a; }}
    "#)
}

fn rejected(fields: &str, body: &str) -> &'static str {
    let error = compile(&class_p(fields, body)).expect_err("must not publish an incomplete object");
    error.code
}

#[test]
fn a_let_field_needs_a_value_before_any_read_and_may_change_again() {
    const LET: &str = "pub let int a;";
    for body in [
        "self.a = x;",
        "self.a = x; self.a = y;",
        "self.a = x; self.a = self.a + y;",
        "if x eq 19 then self.a = x; fi self.a = y;",
        "if x eq 19 then self.a = x; else self.a = y; fi",
        "self.a = 0; for (let i = 0; i < 3; i++) { self.a = self.a + x; }",
        // A write in a loop counts for reads after it in the same pass.
        "for (let i = 0; i < 3; i++) { self.a = i; let int z = self.a; } self.a = y;",
    ] {
        compile(&class_p(LET, body)).unwrap_or_else(|e| panic!("{body}: {e}"));
    }
    for (body, code) in [
        ("", "E_INIT"),
        ("if x eq 19 then self.a = x; fi", "E_INIT"),
        ("if x eq 19 then return; fi self.a = y;", "E_INIT"),
        ("while x eq 19 do return; done self.a = y;", "E_INIT"),
        ("self.a = self.a + x;", "E_INIT_READ"),
        // The loop may run zero times.
        ("for (let i = 0; i < 3; i++) { self.a = i; }", "E_INIT"),
        ("for (let i = 0; i < 3; i++) { self.a = i; } self.a = self.a;", "E_INIT_READ"),
        // 'continue' reaches the update step without the write.
        ("for (let i = 0; i < 3; i = i + 1 + self.a) { if i eq 0 then continue; fi self.a = 0; } self.a = y;",
            "E_INIT_READ"),
    ] {
        assert_eq!(rejected(LET, body), code, "{body}");
    }
}

#[test]
fn a_val_field_or_one_without_a_binding_word_is_assigned_exactly_once() {
    for field in ["pub val int a;", "pub int a;"] {
        for body in ["self.a = x;", "if x eq 19 then self.a = x; else self.a = y; fi"] {
            compile(&class_p(field, body)).unwrap_or_else(|e| panic!("{field} {body}: {e}"));
        }
        for (body, code) in [
            ("", "E_INIT"),
            ("if x eq 19 then self.a = x; fi", "E_INIT"),
            ("self.a = self.a;", "E_INIT_READ"),
            ("self.a = x; self.a = y;", "E_INIT_ONCE"),
            ("if x eq 19 then self.a = x; fi self.a = y;", "E_INIT_ONCE"),
            ("while x eq 19 do self.a = x; done", "E_INIT_FLOW"),
        ] {
            assert_eq!(rejected(field, body), code, "{field} {body}");
        }
    }
    assert_eq!(rejected("pub const int a;", "self.a = x;"), "E_UNSUPPORTED");
}

#[test]
fn a_constructor_may_throw_but_not_raise_or_handle_errors() {
    const VAL: &str = "pub val int a;";
    for body in [
        "if x < 0 then throw! new Error(\"negative\"); fi self.a = x;",
        "self.a = x; if x < 0 then throw! new Error(\"negative\"); fi",
        "throw! new Error(\"never\");",
    ] {
        compile(&class_p(VAL, body)).unwrap_or_else(|e| panic!("{body}: {e}"));
    }
    for (body, code) in [
        // A throw on one path does not initialize the field on the others.
        ("if x < 0 then throw! new Error(\"negative\"); fi", "E_INIT"),
        ("throw! new Error(self.a);", "E_INIT_READ"),
        ("self.a = x; raise! new Error(\"escalate\");", "E_UNSUPPORTED"),
        ("self.a = x; try { throw! new Error(\"x\"); } catch (e) { }", "E_UNSUPPORTED"),
    ] {
        assert_eq!(rejected(VAL, body), code, "{body}");
    }
}

#[test]
fn a_method_may_throw_but_not_raise_or_handle_errors() {
    let run = |method: &str| compile(&format!(r#"
        define class P as
            pub let int a = 1;
            {method}
        end
        pub fnc main(): int {{ let mut P p = new P(); return p.get(1); }}
    "#)).map(|_| ()).map_err(|e| e.code);
    for method in [
        "pub get(int n): int { throw! new Error(\"never\"); }",
        "pub get(int n): int { if n < 0 then throw! new Error(\"negative\"); fi return n; }",
        "pub get(mut self, int n): int { self.a = n; if n < 0 then throw! new Error(\"negative\"); fi return n; }",
        "pub get(int n): int { val Option<int> o = Some(n); return o.unwrap(); }",
    ] {
        assert_eq!(run(method), Ok(()), "{method}");
    }
    for (method, code) in [
        ("pub get(int n): int { raise! new Error(\"escalate\"); }", "E_UNSUPPORTED"),
        ("pub get(int n): int { try { throw! new Error(\"x\"); } catch (e) { } return n; }", "E_UNSUPPORTED"),
        ("pub get(int n): int { throw! 7; }", "E_TYPE"),
    ] {
        assert_eq!(run(method), Err(code), "{method}");
    }
}

#[test]
fn callers_see_the_throw_of_a_method() {
    const GATE: &str = r#"
        define class Gate as
            pub let int a = 1;
            pub pass(int n): int { if n < 0 then throw! new Error("negative"); fi return n; }
            pub twice(int n): int { return self.pass(n) * 2; }
        end
    "#;
    let run = |rest: &str| compile(&format!("{GATE}{rest}")).map(|_| ()).map_err(|e| e.code);
    let main = "pub fnc main(): int { return make(1); }";
    for method in ["pass", "twice"] {
        for (signature, expected) in [
            ("fnc make(int n): int throws(Error)", Ok(())),
            ("fnc make(int n): int raises(Error)", Err("E_EFFECT")),
        ] {
            let source = format!("{signature} {{ val g = new Gate(); return g.{method}(n); }} {main}");
            assert_eq!(run(&source), expected, "{signature} {method}");
        }
        let cleanup = format!("pub fnc main(): int {{ val g = new Gate(); try {{ stdio.println(1); }} finally {{ g.{method}(1); }} return 1; }}");
        assert_eq!(run(&cleanup), Err("E_UNWIND_EFFECT"), "{method}");
    }
}

#[test]
fn an_actor_can_neither_throw_nor_reach_a_method_that_throws() {
    const GATE: &str = r#"
        define class Gate as
            pub let int a = 1;
            pub pass(int n): int { if n < 0 then throw! new Error("negative"); fi return n; }
            pub static fnc check(int n): int { if n < 0 then throw! new Error("negative"); fi return n; }
        end
    "#;
    for (helper, body, code) in [
        ("", "throw! new Error(\"x\");", "E_UNSUPPORTED"),
        (GATE, "val g = new Gate(); stdio.println(g.pass(mail.value));", "E_ISOLATION"),
        (GATE, "stdio.println(Gate.check(mail.value));", "E_ISOLATION"),
        ("fnc pass(int n): int { val g = new Gate(); return g.pass(n); }", "stdio.println(pass(mail.value));", "E_ISOLATION"),
    ] {
        let class = if helper.starts_with("fnc") { GATE } else { "" };
        let source = format!(r#"
            {class}
            {helper}
            define actor Worker as
                receive(ActorMail<int> mail): void {{ {body} }}
            end
            pub fnc main(): int {{ val w = spawn Worker(); w.send(1); return 0; }}
        "#);
        assert_eq!(compile(&source).unwrap_err().code, code, "{helper} {body}");
    }
}

#[test]
fn protected_state_cannot_throw() {
    for body in [
        "throw! new Error(\"x\");",
        "handle_state(critical-write |s| -> { throw! new Error(\"x\"); });",
    ] {
        let source = format!(r#"
            define state Counter as
              state {{ let int count: 0; }}
              pub change(): void {{ {body} }}
            end
            pub fnc main(): int {{ return 0; }}
        "#);
        let code = compile(&source).unwrap_err().code;
        assert!(matches!(code, "E_UNSUPPORTED" | "E_STATE_BORROW"), "{body}: {code}");
    }
}

#[test]
fn an_actor_cannot_reach_a_constructor_that_throws() {
    for (helper, body) in [
        ("", "val l = new Limit(mail.value); stdio.println(l.n);"),
        ("fnc limit(int n): int { val l = new Limit(n); return l.n; }", "stdio.println(limit(mail.value));"),
    ] {
        let source = format!(r#"
            define class Limit as
                pub val int n;
                constructor(int n) {{ if n < 0 then throw! new Error("negative"); fi self.n = n; }}
            end
            {helper}
            define actor Worker as
                receive(ActorMail<int> mail): void {{ {body} }}
            end
            pub fnc main(): int {{ val w = spawn Worker(); w.send(1); return 0; }}
        "#);
        assert_eq!(compile(&source).unwrap_err().code, "E_ISOLATION", "{body}");
    }
}

#[test]
fn callers_see_the_throw_of_a_constructor() {
    const LIMIT: &str = r#"
        define class Limit as
            pub val int n;
            constructor(int n) { if n < 0 then throw! new Error("negative"); fi self.n = n; }
        end
    "#;
    let run = |rest: &str| compile(&format!("{LIMIT}{rest}")).map(|_| ()).map_err(|e| e.code);
    let main = "pub fnc main(): int { return make(1); }";
    for (signature, expected) in [
        ("fnc make(int n): int throws(Error)", Ok(())),
        ("fnc make(int n): int raises(Error)", Err("E_EFFECT")),
    ] {
        let source = format!("{signature} {{ val l = new Limit(n); return l.n; }} {main}");
        assert_eq!(run(&source), expected, "{signature}");
    }
    let cleanup = "pub fnc main(): int { try { stdio.println(1); } finally { val l = new Limit(1); } return 1; }";
    assert_eq!(run(cleanup), Err("E_UNWIND_EFFECT"));
}
