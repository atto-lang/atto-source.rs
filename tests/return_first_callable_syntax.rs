//! Return-first <- and begin/end syntax. These forms are alternative
//! declarations; duplicate names in one unit remain an error. Runtime
//! conformance requires actually executing the compiled guest.
use atto_compiler::{compile, lexer::{lex, Tok}, parser::Parser};
use atto_compiler::ast::Type;
use atto_compiler::target_syntax::parse_target_declarations;

const INT_FORMS: &[&str] = &[
    "fnc calculate(int x) -> int { return x * 2; }",
    "fnc calculate(int x): int { return x * 2; }",
    "fnc <int> calculate(int x) { return x * 2; }",
    "fnc <int> <- calculate(int x) { return x * 2; }",
    "fnc <int> • calculate(int x) { return x * 2; }",
    "fnc calculate(int x): int -> { return x * 2; }",
    "fnc int <- calculate(int x) { return x * 2; }",
    "int <- calculate(int x) { return x * 2; }",
    "int <- calculate(int x) return x * 2; end",
    "int <- calculate(int x) begin return x * 2; end",
    "fnc int <- calculate(int x) begin return x * 2; end",
    "fnc calculate(int x) -> int begin return x * 2; end",
];

#[test]
fn all_requested_int_forms_share_signature_and_compile_to_wasm() {
    for header in INT_FORMS {
        let source = format!("{header}\npub fnc main() -> int {{ return calculate(21); }}");
        let p = Parser::new(lex(&source).unwrap()).parse_program().unwrap();
        assert_eq!(p.funcs[0].name, "calculate", "{header}");
        assert_eq!(p.funcs[0].params.len(), 1, "{header}");
        assert_eq!(p.funcs[0].ret, Type::Int, "{header}");
        let guest = compile(&source).unwrap();
        assert_eq!(&guest[..8], &[0, 97, 115, 109, 1, 0, 0, 0], "{header}");
    }
}

#[test]
fn void_forms_support_empty_brace_begin_and_bare_end_bodies() {
    for header in [
        "fnc reset() -> void { }",
        "fnc reset(): void { }",
        "fnc reset(): void -> { }",
        "fnc void <- reset() { }",
        "void <- reset() { }",
        "void <- reset() end",
        "void <- reset() begin end",
        "fnc void <- reset() begin end",
    ] {
        let src = format!("{header}\npub fnc main() -> int {{ reset(); return 0; }}");
        let p = Parser::new(lex(&src).unwrap()).parse_program().unwrap();
        assert_eq!(p.funcs[0].ret, Type::Void, "{header}");
        assert!(!compile(&src).unwrap().is_empty(), "{header}");
    }
}

#[test]
fn infer_forms_resolve_int_and_do_not_fallback_to_void() {
    for header in [
        "fnc calculate_other() -> infer { return 42; }",
        "fnc calculate_other(): infer { return 42; }",
        "fnc calculate_other(): infer -> { return 42; }",
        "fnc infer <- calculate_other() { return 42; }",
        "infer <- calculate_other() { return 42; }",
        "infer <- calculate_other() return 42; end",
        "infer <- calculate_other() begin return 42; end",
        "fnc infer <- calculate_other() begin return 42; end",
    ] {
        let src = format!("{header}\npub fnc main() -> int {{ return calculate_other(); }}");
        let p = Parser::new(lex(&src).unwrap()).parse_program().unwrap();
        assert_eq!(p.funcs[0].ret, Type::Int, "{header}");
        assert!(!compile(&src).unwrap().is_empty(), "{header}");
    }
}

#[test]
fn return_first_inline_methods_obey_normal_class_method_semantics() {
    let src = r#"
        define class Counter as
          int <- calculate(int x) { return x * 2; }
          fnc void <- reset() begin end
          infer <- double(int x) begin return x * 2; end
        end
        pub fnc main() -> int { return 0; }
    "#;
    let p = Parser::new(lex(src).unwrap()).parse_program().unwrap();
    assert_eq!(p.classes[0].methods.len(), 3);
    assert_eq!(p.classes[0].methods[0].ret, Type::Int);
    assert_eq!(p.classes[0].methods[1].ret, Type::Void);
    assert_eq!(p.classes[0].methods[2].ret, Type::Int);
}

#[test]
fn return_first_target_header_scanner_preserves_signature() {
    let src = "fnc int <- calculate(int x) begin return x * 2; end";
    let headers = parse_target_declarations(&lex(src).unwrap()).unwrap();
    assert!(headers.receivers.is_empty());
    let src2 = "int <- calculate(int x) return x * 2; end";
    parse_target_declarations(&lex(src2).unwrap()).unwrap();
}

#[test]
fn invalid_return_first_forms_reject_before_guest_emission() {
    for (decl, code) in [
        ("int < - calculate(int x) { return x; }", "E_TOPLEVEL"),
        ("int <- calculate(int x) -> int { return x; }", "E_RETURN_ANNOTATION"),
    ] {
        let src = format!("{decl}\npub fnc main() -> int {{ return 0; }}");
        let d = compile(&src).unwrap_err();
        assert_eq!(d.code, code, "{decl}: {d}");
    }
}

#[test]
fn return_first_unclosed_begin_requires_matching_end() {
    let d = compile("int <- calculate(int x) begin return x;").unwrap_err();
    assert_eq!(d.code, "E_EOF", "{d}");
}

#[test]
fn return_first_nonvoid_requires_a_return_on_every_path() {
    for decl in [
        "int <- calculate(int x) begin end",
        "int <- calculate(int x) end",
    ] {
        let src = format!("{decl}\npub fnc main() -> int {{ return 0; }}");
        let d = compile(&src).unwrap_err();
        assert_eq!(d.code, "E_RETURN", "{decl}: {d}");
    }
}

#[test]
fn duplicate_spelling_variants_do_not_create_overloads() {
    let src = r#"
        fnc calculate(int x) -> int { return x; }
        int <- calculate(int x) begin return x; end
        pub fnc main() -> int { return 0; }
    "#;
    let d = compile(src).unwrap_err();
    assert_eq!(d.code, "E_DUPLICATE", "{d}");
}

#[test]
fn left_arrow_is_one_contiguous_header_token() {
    let packed = lex("int<-calculate(int x) { return x; }").unwrap();
    assert!(packed.iter().any(|t| t.tok == Tok::LeftArrow));
    let spaced = lex("int < - calculate(int x) { return x; }").unwrap();
    assert!(!spaced.iter().any(|t| t.tok == Tok::LeftArrow));
    assert!(spaced.iter().any(|t| t.tok == Tok::Lt));
    let relational = lex("int <= x").unwrap();
    assert!(relational.iter().any(|t| t.tok == Tok::Le));
}

#[test]
fn explicit_begin_end_preserves_void_and_inferred_void() {
    for declaration in [
        "fnc empty(): void begin end",
        "fnc inferred() -> infer begin end",
        "void <- empty() begin end",
        "infer <- inferred() begin end",
    ] {
        let src = format!("{declaration}\npub fnc main() -> int {{ return 0; }}");
        let p = Parser::new(lex(&src).unwrap()).parse_program().unwrap();
        assert_eq!(p.funcs[0].ret, Type::Void, "{declaration}");
    }
}

#[test]
fn nested_generic_return_first_headers_preserve_complete_declared_type() {
    // The parser must scan over balanced '<...>' before locating '<-';
    // return-first is not restricted to a single-token scalar type.
    let src = r#"
        fnc Option<int> <- optional() { return Some(7); }
        Result<int,string> <- result() begin return Ok(8); end
        Option<Result<int,string>> <- nested() return None; end
        define class C as
          Option<int> <- value() { return Some(9); }
        end
        pub fnc main() -> int { return 0; }
    "#;
    let p = Parser::new(lex(src).unwrap()).parse_program().unwrap();
    assert_eq!(p.funcs[0].ret, Type::OptionInt);
    assert_eq!(p.funcs[1].ret, Type::ResultIntStr);
    assert_eq!(p.funcs[2].ret, Type::OptionResultIntStr);
    assert_eq!(p.classes[0].methods[0].ret, Type::OptionInt);
}

#[test]
fn return_first_out_of_line_class_method_compiles_through_checked_guest_lowering() {
    // Out-of-line mtd must use the same typed class method checker, not a
    // syntax-only shortcut or an unchecked receiver dispatch path.
    for body in [
        "{ return self.value; }",
        "begin return self.value; end",
        "return self.value; end",
    ] {
        let src = format!(r#"
            declare class Counter;
            define class Counter as
              pub let int value = 0;
            end
            pub constructor (Counter)(int initial): self {{
              self.value = initial;
            }}
            pub mtd (Counter self) int <- get_value() {body}
            pub fnc main() -> int {{
              val counter = new Counter(42);
              return counter.get_value();
            }}
        "#);
        let guest = compile(&src).unwrap_or_else(|e|
            panic!("return-first out-of-line class method {body}: {e}"));
        assert_eq!(&guest[..8], &[0, 97, 115, 109, 1, 0, 0, 0]);
    }
}

#[test]
fn angle_return_header_uses_normal_typed_parser_and_target_scanner() {
    let prefix = "fnc <int> twice(int x) { return x * 2; }\npub fnc main() -> int { return twice(21); }";
    let suffix = "fnc twice(int x): int { return x * 2; }\npub fnc main() -> int { return twice(21); }";
    let a = Parser::new(lex(prefix).unwrap()).parse_program().unwrap();
    let b = Parser::new(lex(suffix).unwrap()).parse_program().unwrap();
    assert_eq!(a.funcs[0].ret, b.funcs[0].ret);
    assert_eq!(a.funcs[0].params[0].ty, b.funcs[0].params[0].ty);
    parse_target_declarations(&lex(prefix).unwrap()).unwrap();
    // These sources have identical executable meaning; emitted bytes may
    // retain source location metadata, so check executable compilation here.
    for source in [prefix, suffix] {
        assert_eq!(&compile(source).unwrap()[..8], &[0, 97, 115, 109, 1, 0, 0, 0]);
    }
}

#[test]
fn angle_return_nested_type_and_negative_controls() {
    let src = "fnc <Option<Result<int,string>>> nested() { return None; }\npub fnc main() -> int { return 0; }";
    let p = Parser::new(lex(src).unwrap()).parse_program().unwrap();
    assert_eq!(p.funcs[0].ret, Type::OptionResultIntStr);
    for (decl, code) in [
        ("fnc <int> f(): int { return 1; }", "E_RETURN_ANNOTATION"),
        ("fnc <int> f() {}", "E_RETURN"),
    ] {
        let src = format!("{decl}\npub fnc main() -> int {{ return 0; }}");
        assert_eq!(compile(&src).unwrap_err().code, code, "{decl}");
    }
    for decl in [
        "fnc <> f() { return 1; }",
        "fnc <int f() { return 1; }",
        "fnc <int,string> f() { return 1; }",
        "fnc <Missing> f() { return 1; }",
        "fnc <int> <- • f() { return 1; }",
        "fnc <int> • <- f() { return 1; }",
        "fnc <int> <- <- f() { return 1; }",
        "fnc <int> • • f() { return 1; }",
        "fnc <int> < - f() { return 1; }",
        "fnc <int> <- f(): int { return 1; }",
    ] {
        let src = format!("{decl}\npub fnc main() -> int {{ return 0; }}");
        assert!(compile(&src).is_err(), "{decl}");
    }
}

#[test]
fn angle_optional_separator_target_scanner_agrees_with_named_parser() {
    for marker in ["", "<-", "•"] {
        let header = format!("fnc <int> {marker} twice(int x) {{ return x * 2; }}");
        parse_target_declarations(&lex(&header).unwrap()).unwrap();
        let src = format!("{header}\npub fnc main() -> int {{ return twice(21); }}");
        assert_eq!(Parser::new(lex(&src).unwrap()).parse_program().unwrap().funcs[0].ret, Type::Int);
        assert_eq!(&compile(&src).unwrap()[..8], &[0,97,115,109,1,0,0,0]);
    }
    for marker in ["<- •", "• <-", "<- <-", "• •", "< -"] {
        let header = format!("fnc <int> {marker} twice(int x) {{ return x * 2; }}");
        assert!(parse_target_declarations(&lex(&header).unwrap()).is_err(), "{header}");
    }
}

// Finite grammar-refinement check over real lexer, scanner and compiler.
#[test]
fn bounded_angle_separator_language_refines_reference() {
    let tokens = ["<-", "•", "< -", "*", "->", ":"];
    let mut words = vec![String::new()];
    for a in tokens {
        words.push(a.to_string());
        for b in tokens {
            words.push(format!("{a} {b}"));
        }
    }
    for intro in ["", "fnc ", "routine "] {
        for word in &words {
            let expected = matches!(word.as_str(), "" | "<-" | "•");
            let src = format!("{intro}<int> {word} twice(int x) {{ return x * 2; }}\npub fnc main(): int {{ return twice(21); }}");
            let scanned = lex(&src).ok().is_some_and(|t| parse_target_declarations(&t).is_ok());
            let parsed = lex(&src).ok().is_some_and(|t| Parser::new(t).parse_program().is_ok());
            assert_eq!(scanned, expected, "scanner {src}");
            assert_eq!(parsed, expected, "parser {src}");
            assert_eq!(compile(&src).is_ok(), expected, "compiler {src}");
        }
    }
}
#[test]
fn angle_inline_class_method_headers_are_typed() {
    for intro in ["", "mtd ", "fnc "] {
        for sep in ["", "<-", "•"] {
            let src = format!("define class Counter as {intro}<int> {sep} twice(int x) {{ return x * 2; }} end\npub fnc main(): int {{ return 0; }}");
            let p = Parser::new(lex(&src).unwrap()).parse_program().unwrap();
            assert_eq!(p.classes[0].methods[0].ret, Type::Int, "{src}");
        }
    }
}


#[test]
fn receiverless_mtd_and_bare_left_returns_execute_identically() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let script = r#"
      const fs = require('node:fs');
      (async () => {
        const deny = () => { throw Error('unexpected host import'); };
        const {instance} = await WebAssembly.instantiate(fs.readFileSync(0), {
          atto: {print_i64:deny,print_bool:deny,print_str:deny,print_newline:deny,
                 actor_spawn:deny,actor_send:deny}
        });
        if (instance.exports.main() !== 42n) throw Error('wrong guest main result');
        if (instance.exports.panic_code && instance.exports.panic_code.value !== 0)
          throw Error('guest panic');
      })().catch(e => {console.error(e); process.exitCode=1;});
    "#;
    for intro in ["", "mtd "] {
        for result in ["int <-", "int •", "<int>", "<int> <-", "<int> •"] {
            let source = format!("pub {intro}{result} main() {{ return 42; }}");
            let headers = parse_target_declarations(&lex(&source).unwrap()).unwrap();
            assert!(headers.receivers.is_empty(), "{source}");
            assert_eq!(headers.function_sites.len(), 1, "{source}");
            let bytes = compile(&source).unwrap_or_else(|e| panic!("{source}: {e}"));
            let mut child = Command::new("node").arg("-e").arg(script)
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
                .spawn().expect("Node required for real guest execution");
            child.stdin.take().unwrap().write_all(&bytes).unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "{source}: {}", String::from_utf8_lossy(&out.stderr));
        }
    }
}

#[test]
fn receiverless_mtd_rejects_name_first_and_mixed_markers() {
    for source in [
        "pub mtd main(): int { return 42; }",
        "pub mtd <int> <- • main() { return 42; }",
        "pub mtd <int> • <- main() { return 42; }",
        "pub mtd <int> <- <- main() { return 42; }",
        "pub mtd <int> main(): int { return 42; }",
        "pub mtd <> main() { return 42; }",
        "pub mtd<int> main() { return 42; }",
    ] {
        assert!(parse_target_declarations(&lex(source).unwrap()).is_err(), "{source}");
        assert!(compile(source).is_err(), "{source}");
    }
}


#[test]
fn wrapped_infer_and_explicit_end_bodies_execute_real_guests() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    for intro in ["", "mtd ", "fnc "] {
        for ty in ["int", "infer"] {
            for sep in ["", "<-", "•"] {
                for body in ["{ return 42; }", "begin return 42; end", "return 42; end"] {
                    let source = format!("pub {intro}<{ty}> {sep} main() {body}");
                    let tokens = lex(&source).unwrap();
                    parse_target_declarations(&tokens).unwrap_or_else(|e| panic!("{source}: {e}"));
                    let program = Parser::new(tokens).parse_program().unwrap_or_else(|e| panic!("{source}: {e}"));
                    assert_eq!(program.funcs[0].ret, Type::Int, "{source}");
                    let bytes = compile(&source).unwrap_or_else(|e| panic!("{source}: {e}"));
                    let script = "const fs=require('node:fs');const m=new WebAssembly.Module(fs.readFileSync(0));const i=new WebAssembly.Instance(m,{});if(i.exports.main()!==42n)process.exit(1)";
                    let mut child = Command::new("node").args(["-e",script]).stdin(Stdio::piped()).spawn().expect("Node required");
                    child.stdin.take().unwrap().write_all(&bytes).unwrap();
                    assert!(child.wait().unwrap().success(), "{source}");
                }
            }
        }
    }
    for source in [
        "pub <infer> main(): int { return 42; }",
        "pub <infer> <- • main() { return 42; }",
        "pub <int> main() 42; end",
        "pub <int> main() return 42;",
    ] {
        assert!(compile(source).is_err(), "unexpected artifact: {source}");
    }
}


// Recover unique negative controls from #854 without replacing the newer
// shared parser/target scanner or repeating the already expanded guest suite.
#[test]
fn bare_wrapped_return_headers_reject_mixed_markers_and_duplicates() {
    for source in [
        "pub <int> <- • main() { return 42; }",
        "pub <int> • <- main() { return 42; }",
        "pub <int> <- <- main() { return 42; }",
        "pub <int> main(): int { return 42; }",
        "pub <> main() { return 42; }",
        "pub <int,string> main() { return 42; }",
        "pub <int> main() {}",
        "pub <int> main();",
        "int <- foo() { return 1; } <int> • foo() { return 2; } pub fnc main(): int { return foo(); }",
    ] {
        assert!(compile(source).is_err(), "unexpected executable artifact: {source}");
    }
}
