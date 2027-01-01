//! `pub[pkg]` in a file that is compiled by itself: no other file can use it,
//! and the guest does not export it. tests/package-dependencies.mjs has packages.
use atto_compiler::compile;

fn exports(source: &str, name: &str) -> bool {
    let wasm = compile(source).unwrap_or_else(|d| panic!("{source}: {d}"));
    wasm.windows(name.len()).any(|w| w == name.as_bytes())
}

#[test]
fn a_marked_function_is_not_exported_from_the_guest() {
    let source = "MARKfnc helper_name(): int { return 42; } pub fnc main(): int { return helper_name(); }";
    assert!(exports(&source.replace("MARK", "pub "), "helper_name"));
    assert!(!exports(&source.replace("MARK", "pub[pkg] "), "helper_name"));
    assert_eq!(compile(&source.replace("MARK", "pub[pkg] ")).unwrap().len(), compile(&source.replace("MARK", "")).unwrap().len());
}

#[test]
fn marked_classes_modules_and_members_work_in_their_file() {
    compile("define pub[pkg] class Box as pub let int n = 6; end
        define pub[pkg] module m as
            pub[pkg] fnc f(): int { return g(); }
            fnc g(): int { return 1; }
        end
        pub fnc main(): int { val b = new Box(); return b.n + m.f(); }").unwrap();
}

#[test]
fn other_scopes_and_double_marks_stay_errors() {
    for header in ["pub[friend] fnc", "pub[pkg] pub fnc", "pub[pkg] internal fnc", "pub[pkg] external fnc", "pub[] fnc"] {
        assert!(compile(&format!("{header} f(): int {{ return 1; }} pub fnc main(): int {{ return 0; }}")).is_err(), "{header}");
    }
    // A method of a class keeps its own rule.
    assert!(compile("define class C as pub[pkg] fnc f(): int { return 1; } end
        pub fnc main(): int { return 0; }").is_err());
}
