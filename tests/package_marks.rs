//! `pub[pkg]` in a file that is compiled by itself: no other file can use it. tests/package-dependencies.mjs has packages.
use atto_compiler::compile;

#[test]
fn a_marked_function_compiles_like_an_unmarked_one() {
    // The same width, so that every position is the same too.
    let source = "MARK fnc helper(): int { return 42; } pub fnc main(): int { return helper(); }";
    assert_eq!(compile(&source.replace("MARK", "pub[pkg]")).unwrap(), compile(&source.replace("MARK", "        ")).unwrap());
}

#[test]
fn marked_classes_modules_and_members_work_in_their_file() {
    compile("define pub[pkg] class Parcel as pub let int n = 6; end
        define pub[pkg] module m as
            pub[pkg] fnc f(): int { return g(); }
            fnc g(): int { return 1; }
        end
        pub fnc main(): int { val b = new Parcel(); return b.n + m.f(); }").unwrap();
}

#[test]
fn other_scopes_and_double_marks_stay_errors() {
    for header in ["pub[friend] fnc", "pub[pkg] pub fnc", "pub pub[pkg] fnc", "pub[pkg] internal fnc", "pub[pkg] external fnc", "pub[] fnc"] {
        assert!(compile(&format!("{header} f(): int {{ return 1; }} pub fnc main(): int {{ return 0; }}")).is_err(), "{header}");
    }
    // A method of a class keeps its own rule.
    assert!(compile("define class C as pub[pkg] fnc f(): int { return 1; } end
        pub fnc main(): int { return 0; }").is_err());
}
