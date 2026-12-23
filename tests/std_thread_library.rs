//! std/thread library-lane admission: registry identity, every import
//! spelling, and fail-closed rejections. Policy semantics themselves are
//! exercised by the guest fixture tests/atto_libraries/std_thread.atto.
use atto_compiler::library::{self, Layer};
use std::path::Path;

fn module_guest(spelling: &str) -> String {
    format!(r#"{spelling}
pub fnc main(): int {{
  if thread.bound_admissible(1) == false do return 1; fi
  if thread.quiescent(2, 2) == false do return 2; fi
  return 0;
}}
"#)
}

#[test]
fn thread_normalizes_under_every_registry_selector() {
    for selector in ["std/thread", "atto.std/thread", "std.thread", "std/thread.atto"] {
        assert_eq!(
            library::normalize(selector),
            Some((Layer::Std, "thread")),
            "{selector}");
    }
    assert!(library::is_reserved("std/thread"));
}

#[test]
fn expand_appends_the_compiler_owned_thread_unit() {
    let expanded = library::expand(
        r#"import module thread from "std/thread";
pub fnc main(): int { return 0; }"#)
        .expect("std/thread must expand");
    assert!(expanded.contains("define module thread as"));
    assert!(expanded.contains("pub fnc bound_admissible"));
    assert!(expanded.contains("pub fnc quiescent"));
}

#[test]
fn every_module_import_spelling_compiles_a_real_guest() {
    for spelling in [
        "import module thread from \"std/thread\";",
        "import module thread from \"atto.std/thread\";",
        "import std.thread;",
    ] {
        let wasm = atto_compiler::compile_with_path(&module_guest(spelling), Path::new("std_thread.atto"))
            .unwrap_or_else(|e| panic!("{spelling} must compile: {e}"));
        assert_eq!(&wasm[..4], &[0x00, 0x61, 0x73, 0x6d], "{spelling}");
    }
}

#[test]
fn typed_member_imports_resolve_against_public_thread_functions() {
    let wasm = atto_compiler::compile_with_path(
        r#"import fnc bound_admissible from "std/thread";
pub fnc main(): int {
  if bound_admissible(1) == false do return 1; fi
  return 0;
}
"#,
        Path::new("std_thread_member.atto"))
        .expect("typed member import must compile");
    assert_eq!(&wasm[..4], &[0x00, 0x61, 0x73, 0x6d]);
}

#[test]
fn mismatched_bindings_and_unknown_members_fail_closed() {
    let diagnostic = atto_compiler::compile(
        r#"import module thr from "std/thread";
pub fnc main(): int { return 0; }"#)
        .expect_err("binding must match the library unit name");
    assert_eq!(diagnostic.code, "E_IMPORT", "{diagnostic}");

    let diagnostic = atto_compiler::compile(
        r#"import fnc no_such_member from "std/thread";
pub fnc main(): int { return 0; }"#)
        .expect_err("unknown member must be rejected");
    assert_eq!(diagnostic.code, "E_UNBOUND", "{diagnostic}");

    // `spawn` is a language keyword, so it cannot even serve as an import
    // binding identifier; the clause fails closed before the registry lookup.
    let diagnostic = atto_compiler::compile(
        r#"import fnc spawn from "std/thread";
pub fnc main(): int { return 0; }"#)
        .expect_err("keyword binding is rejected before registry lookup");
    assert_eq!(diagnostic.code, "E_IMPORT", "{diagnostic}");
}