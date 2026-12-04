//! Exact syntax fixture for /play's resource scope preview.
//! This tests the same scoped resource source as the playground preview.
//! Executed guest lifecycle evidence is checked separately in Chromium.
use atto_compiler::lexer::lex;
use atto_compiler::target_syntax::parse_target_declarations;

const PREVIEW: &str = r#"
import span from pkg "core.telemetry";
import sleep from pkg "std.time";

pub suspends fnc main(): int {
  using span("playground.demo") as current_span {
    with timeout(2000) {
      current_span.set_attribute("feature", "import");
      await sleep(1);
      stdio.println("span retained over suspension");
    }
  }
  return 0;
}
"#;

#[test]
fn named_imports_of_scoped_resource_example_are_supported_by_target_headers() {
    let source = r#"
        import span from pkg "core.telemetry";
        import sleep from pkg "std.time";
        pub fnc main(): int { return 0; }
    "#;
    let headers = parse_target_declarations(&lex(source).expect("lex")).expect("headers");
    assert_eq!(headers.imports, ["span", "sleep"]);
}

#[test]
fn exact_scoped_resource_demo_emits_real_wasm_guest() {
    let guest = atto_compiler::compile(PREVIEW)
        .expect("scoped span demo must compile into real guest Wasm");
    assert!(guest.starts_with(b"\0asm\x01\0\0\0"), "must emit Wasm header");
}

#[test]
fn scoped_profile_preserves_exact_imports_only() {
    assert_eq!(atto_compiler::library::expand(PREVIEW).unwrap(), PREVIEW);
    let reversed = PREVIEW.replace(
        "import span from pkg \"core.telemetry\";\nimport sleep from pkg \"std.time\";",
        "import sleep from pkg \"std.time\";\nimport span from pkg \"core.telemetry\";"
    );
    assert_eq!(atto_compiler::library::expand(&reversed).unwrap(), reversed);
    for source in [
        PREVIEW.replace("import span", "import foo"),
        PREVIEW.replace("core.telemetry", "core.num"),
        PREVIEW.replace("import sleep", "import span"),
        PREVIEW.replace("pub suspends", "import other from pkg \"external.test\";\npub suspends"),
        PREVIEW.replace("with timeout(2000)", "with another(2000)"),
        PREVIEW.replace("pub suspends", "pub"),
        PREVIEW.replace("return 0;", "import foo from pkg \"external.test\"; return 0;"),
    ] {
        assert!(atto_compiler::compile(&source).is_err(), "{source}");
        assert!(atto_compiler::library::expand(&source).is_err(), "{source}");
    }
    // Aliased imports are now checked by the closed typed v2 lane. Merely
    // renaming a binding without updating its use must still fail compilation.
    let unbound = PREVIEW.replace("import span", "import span as renamed");
    assert!(atto_compiler::compile(&unbound).is_err());
    let aliased = unbound.replace("using span(", "using renamed(");
    let ordinary = atto_compiler::compile(&aliased).unwrap();
    let linked = atto_compiler::compile_with_imports(&aliased,
        std::path::Path::new("main.atto"), |_| panic!("closed alias must not load files")).unwrap();
    assert_eq!(ordinary, linked);
    assert!(atto_compiler::compile_js(PREVIEW).is_err());
    assert!(atto_compiler::compile_function_coverage(PREVIEW).is_err());
}

#[test]
fn original_scoped_fixtures_compile_deterministically() {
    for source in [
        include_str!("fixtures/pass/205-play-scoped-span.atto"),
        include_str!("fixtures/pass/206-play-nested-scoped-spans.atto"),
    ] {
        let first = atto_compiler::compile(source).expect("original scoped fixture must compile");
        assert!(first.starts_with(b"\0asm\x01\0\0\0"));
        assert_eq!(first, atto_compiler::compile(source).expect("repeat compilation"));
    }
}

#[test]
fn closed_scoped_imports_match_file_linker_without_loader() {
    for source in [
        include_str!("fixtures/pass/205-play-scoped-span.atto"),
        include_str!("fixtures/pass/206-play-nested-scoped-spans.atto"),
    ] {
        let ordinary = atto_compiler::compile(source).unwrap();
        let linked = atto_compiler::compile_with_imports(
            source, std::path::Path::new("main.atto"),
            |_| panic!("closed scoped profile must never load a file"),
        ).unwrap();
        assert_eq!(ordinary, linked);
    }
}

#[test]
fn payload_enum_remains_unsupported_not_named_pattern() {
    let source = include_str!("fixtures/fail/67-enum-payload.atto");
    assert_eq!(atto_compiler::compile(source).unwrap_err().code, "E_UNSUPPORTED");
}
