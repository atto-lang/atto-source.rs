//! Reserved domain expressions never silently become scalar code.
use atto_compiler::{compile, compile_js};

#[test]
fn domain_expression_diagnostics_match_native_intent() {
    for word in ["cpu", "gpu", "quantum"] {
        for expr in [
            format!("{word} {{ 42 }}"),
            format!("{word} task {{ 42 }}"),
            format!("{word} {{ cpu {{ gpu {{ 42 }} }} }}"),
        ] {
            let source = format!("pub fnc main():int{{return {expr};}}");
            for d in [compile(&source).unwrap_err(), compile_js(&source).unwrap_err()] {
                assert_eq!(d.code, "E_EXECUTION_DOMAIN_UNSUPPORTED", "{source}: {d}");
                assert!(d.message.contains(&format!("execution domain '{word}'")), "{d}");
                assert!(d.message.contains("no implicit CPU fallback"), "{d}");
            }
        }
    }
}

#[test]
fn inert_domain_spellings_still_compile() {
    let source = "pub fnc main():int{ val int gpu_count=42; /* cpu gpu quantum */ return gpu_count; }";
    assert!(compile(source).is_ok());
    assert!(compile_js(source).is_ok());
}
