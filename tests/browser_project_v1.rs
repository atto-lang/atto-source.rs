use atto_compiler::{
    browser_project_v1::{compile_package_request, compile_request},
    compile_with_imports, SOURCE_CAP,
};
use std::{io, path::Path};

fn pack(files: &[(&str, &str)], entry: u16) -> Vec<u8> {
    let mut out = b"ATP1".to_vec();
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&entry.to_le_bytes());
    for (path, source) in files {
        out.extend_from_slice(&(path.len() as u16).to_le_bytes());
        out.extend_from_slice(&(source.len() as u32).to_le_bytes());
        out.extend_from_slice(path.as_bytes());
        out.extend_from_slice(source.as_bytes());
    }
    out
}
const MAIN: &str = "use namespace demo; import * as math from \"./math.atto\"; pub fnc main(): int { return math.double(21); }";
const MATH: &str = "use namespace helpers; fnc twice(int x): int { return x+x; } pub fnc double(int x): int { return twice(x); }";

#[test]
fn package_request_resolves_the_current_manifest_without_ambient_dependencies() {
    let main = MAIN.replace(r#"import * as math from "./math.atto";"#,
        "import namespace helpers from pkg 'demo';")
        .replace("math.double", "helpers.double");
    let math = "use namespace helpers; pub fnc double(int x): int { return x+x; }";
    let project = pack(&[("main.atto", &main), ("math.atto", math)], 0);
    let manifest = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[namespaces]\nhelpers = \"math.atto\"\n";
    let request = |manifest: &str| {
        let mut bytes = b"ATM1".to_vec();
        bytes.extend_from_slice(&(manifest.len() as u16).to_le_bytes());
        bytes.extend_from_slice(manifest.as_bytes());
        bytes.extend_from_slice(&project);
        bytes
    };
    let valid = request(manifest);
    assert!(compile_package_request(&valid).unwrap().starts_with(b"\0asm\x01\0\0\0"));
    for end in 0..valid.len() {
        assert!(compile_package_request(&valid[..end]).is_err(), "accepted prefix {end}");
    }
    assert_eq!(compile_package_request(&request(&manifest.replace("demo", "other"))).unwrap_err().code, "E_PACKAGE_UNDECLARED");
    let depends = format!("{manifest}[dependencies]\n\"@acme.bar.baz\" = {{ path = \"../baz\" }}\n");
    assert_eq!(compile_package_request(&request(&depends)).unwrap_err().code, "E_UNSUPPORTED");
    assert_eq!(compile_package_request(&request(&manifest.replace("math.atto", "missing.atto"))).unwrap_err().code, "E_IMPORT_PATH");
    assert_eq!(compile_package_request(&request(&manifest.replace("math.atto", "../math.atto"))).unwrap_err().code, "E_MANIFEST");
    assert_eq!(compile_package_request(&request(&" ".repeat(8193))).unwrap_err().code, "E_MANIFEST");
}

#[test]
fn project_transport_reuses_checked_linker_and_is_order_independent() {
    let data = pack(&[("main.atto", MAIN), ("math.atto", MATH)], 0);
    let actual = compile_request(&data).unwrap();
    assert!(actual.starts_with(b"\0asm\x01\0\0\0"));
    let expected = compile_with_imports(MAIN, Path::new("main.atto"), |p| {
        if p == Path::new("math.atto") { Ok(MATH.to_owned()) }
        else { Err(io::Error::from(io::ErrorKind::NotFound)) }
    }).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(actual, compile_request(&pack(&[("math.atto", MATH), ("main.atto", MAIN)], 1)).unwrap());
}

#[test]
fn rejects_every_truncation_and_invalid_envelopes() {
    let data = pack(&[("main.atto", MAIN), ("math.atto", MATH)], 0);
    for n in 0..data.len() { assert!(compile_request(&data[..n]).is_err(), "prefix {n}"); }
    let mut trailing = data.clone(); trailing.push(0);
    assert_eq!(compile_request(&trailing).unwrap_err().code, "E_PROJECT_FORMAT");
    assert_eq!(compile_request(&pack(&[("main.atto", MAIN)], 1)).unwrap_err().code, "E_PROJECT_FORMAT");
    assert_eq!(compile_request(&vec![0; SOURCE_CAP+1]).unwrap_err().code, "E_SOURCE_LIMIT");
    let mut invalid = pack(&[("main.atto", "x")], 0);
    *invalid.last_mut().unwrap() = 255;
    assert_eq!(compile_request(&invalid).unwrap_err().code, "E_UTF8");
}

#[test]
fn project_authority_is_closed_and_private_symbols_stay_private() {
    for path in ["../math.atto", "/math.atto", "a//math.atto", "a/./math.atto", "a/../math.atto", "a\\math.atto", "http:math.atto", "math.txt"] {
        assert_eq!(compile_request(&pack(&[("main.atto", MAIN), (path, MATH)], 0)).unwrap_err().code, "E_IMPORT_PATH", "{path}");
    }
    assert_eq!(compile_request(&pack(&[("main.atto", MAIN), ("main.atto", MATH)], 0)).unwrap_err().code, "E_DUPLICATE");
    assert!(compile_request(&pack(&[("main.atto", MAIN)], 0)).is_err());
    let private = MAIN.replace("math.double", "math.twice");
    assert_eq!(compile_request(&pack(&[("main.atto", &private), ("math.atto", MATH)], 0)).unwrap_err().code, "E_PRIVATE");
    let escaped = MAIN.replace("./math.atto", "../math.atto");
    assert_eq!(compile_request(&pack(&[("main.atto", &escaped), ("math.atto", MATH)], 0)).unwrap_err().code, "E_IMPORT_PATH");
}

#[test]
fn project_prelink_diagnostics_follow_original_record_identity() {
    use atto_compiler::browser_project_v1::compile_request_located;
    let invalid = "pub fnc double(int x): int { return @; }";
    let first = compile_request_located(&pack(&[("main.atto", MAIN), ("math.atto", invalid)], 0)).unwrap_err();
    let second = compile_request_located(&pack(&[("math.atto", invalid), ("main.atto", MAIN)], 1)).unwrap_err();
    assert_eq!(first.file_index, Some(1));
    assert_eq!(second.file_index, Some(0));
    assert_eq!(first.diagnostic, second.diagnostic);
    let missing = compile_request_located(&pack(&[("main.atto", MAIN)], 0)).unwrap_err();
    assert_eq!(missing.diagnostic.code, "E_IMPORT");
    assert_eq!(missing.file_index, Some(0));
    let private = MAIN.replace("math.double", "math.twice");
    let private = compile_request_located(&pack(&[("math.atto", MATH), ("main.atto", &private)], 1)).unwrap_err();
    assert_eq!(private.diagnostic.code, "E_PRIVATE");
    assert_eq!(private.file_index, Some(1));
}

#[test]
fn malformed_frames_name_no_file_and_checker_errors_name_theirs() {
    use atto_compiler::browser_project_v1::compile_request_located;
    assert_eq!(compile_request_located(b"ATP1").unwrap_err().file_index, None);
    let bad_type = "pub fnc double(int x): int { return true; }";
    let data = pack(&[("main.atto", MAIN), ("math.atto", bad_type)], 0);
    let error = compile_request_located(&data).unwrap_err();
    assert_eq!(error.file_index, Some(1));
    assert_eq!(error.diagnostic.code, "E_TYPE");
    assert_eq!(error.diagnostic.pos.col, bad_type.find("true").unwrap() as u32 + 1);
    assert_eq!(error.diagnostic, compile_request(&data).unwrap_err());
    let reordered = compile_request_located(&pack(&[("math.atto", bad_type), ("main.atto", MAIN)], 1)).unwrap_err();
    assert_eq!(reordered.file_index, Some(0));
    assert_eq!(reordered.diagnostic, error.diagnostic);
    // The checker knows the file of the function it checks.
    let unknown = "pub fnc double(int x): int { return missing(); }";
    let error = compile_request_located(&pack(&[("main.atto", MAIN), ("math.atto", unknown)], 0)).unwrap_err();
    assert_eq!(error.file_index, Some(1));
}

#[test]
fn package_errors_name_their_source_record() {
    use atto_compiler::browser_project_v1::compile_package_request_located;
    let main = "use namespace demo;\nimport namespace helpers from pkg 'demo';\npub fnc main(): int { return helpers.double(21); }";
    let math = "use namespace helpers;\npub fnc double(int x): int { return x + x; }";
    let manifest = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[namespaces]\nhelpers = \"math.atto\"\n";
    let compile = |manifest: &str, main: &str, math: &str| {
        let mut request = b"ATM1".to_vec();
        request.extend_from_slice(&(manifest.len() as u16).to_le_bytes());
        request.extend_from_slice(manifest.as_bytes());
        request.extend_from_slice(&pack(&[("math.atto", math), ("main.atto", main)], 1));
        compile_package_request_located(&request)
    };
    assert!(compile(manifest, main, math).is_ok());
    let error = compile(manifest, main, &math.replace("x + x", "oops")).unwrap_err();
    assert_eq!((error.file_index, error.diagnostic.code, error.diagnostic.pos.line), (Some(0), "E_UNBOUND", 2));
    let error = compile(manifest, &main.replace("(21)", "(oops)"), math).unwrap_err();
    assert_eq!((error.file_index, error.diagnostic.code, error.diagnostic.pos.line), (Some(1), "E_UNBOUND", 3));
    // A built-in library in the entry file changes neither the file nor the line.
    let plain = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";
    let mixed = "import core.num.{fnc clamp as bound};\nimport fnc double from \"./math.atto\";\npub fnc main(): int { return bound(double(21), 0, 100); }";
    let double = "\n\npub fnc double(int x): int { return x + x; }";
    assert!(compile(plain, mixed, double).is_ok());
    for wrong in ["oops", "true"] {
        let error = compile(plain, mixed, &double.replace("x + x", wrong)).unwrap_err();
        assert_eq!((error.file_index, error.diagnostic.pos.line), (Some(0), 3), "{:?}", error.diagnostic);
    }
    let error = compile(plain, &mixed.replace("(21)", "(oops)"), double).unwrap_err();
    assert_eq!((error.file_index, error.diagnostic.pos.line), (Some(1), 3), "{:?}", error.diagnostic);
    // The manifest is not a source record.
    assert_eq!(compile("nonsense", main, math).unwrap_err().file_index, None);
}

#[test]
fn scalar_return_origins_distinguish_entry_and_equal_dependency_coordinates() {
    use atto_compiler::browser_project_v1::compile_request_located;
    let root_bad = MAIN.replace("return math.double(21);", "return true;");
    let err = compile_request_located(&pack(&[("math.atto", MATH), ("main.atto", &root_bad)], 1)).unwrap_err();
    assert_eq!(err.file_index, Some(1));
    assert_eq!(err.diagnostic.code, "E_TYPE");
    assert_eq!(err.diagnostic.pos.col, root_bad.find("true").unwrap() as u32 + 1);

    let root = "import * as a from \"./a.atto\"; import * as b from \"./b.atto\"; pub fnc main(): int { return a.value()+b.value(); }";
    let good = "pub fnc value(): int { return 42; }";
    let bad = "pub fnc value(): int { return true; }";
    assert_eq!(good.find("42"), bad.find("true"));
    let err = compile_request_located(&pack(&[("main.atto", root), ("a.atto", good), ("b.atto", bad)], 0)).unwrap_err();
    assert_eq!(err.file_index, Some(2));
    assert_eq!(err.diagnostic.code, "E_TYPE");
    assert_eq!(err.diagnostic.pos.col, bad.find("true").unwrap() as u32 + 1);

    let bad_int = "pub fnc value(): bool { return 42; }";
    let err = compile_request_located(&pack(&[("b.atto", bad_int), ("main.atto", root), ("a.atto", good)], 1)).unwrap_err();
    assert_eq!(err.file_index, Some(0));
    assert_eq!(err.diagnostic.code, "E_TYPE");
    assert_eq!(err.diagnostic.pos.col, bad_int.find("42").unwrap() as u32 + 1);
}

#[test]
fn structurally_verified_scalar_bodies_attribute_general_checker_errors() {
    use atto_compiler::browser_project_v1::compile_request_located;
    for (source, code) in [
        ("pub fnc double(int x): int { return x + true; }", "E_TYPE"),
        ("pub fnc double(int x): int { val a: int = true; return x; }", "E_TYPE"),
        ("pub fnc double(int x): int { return missing; }", "E_UNBOUND"),
    ] {
        let data = pack(&[("main.atto", MAIN), ("math.atto", source)], 0);
        let d = compile_request_located(&data).unwrap_err();
        assert_eq!(d.file_index, Some(1), "{source}: {:?}", d);
        assert_eq!(d.diagnostic.code, code);
        assert_eq!(d.diagnostic, compile_request(&data).unwrap_err());
        let reordered = compile_request_located(&pack(&[("math.atto", source), ("main.atto", MAIN)], 1)).unwrap_err();
        assert_eq!(reordered.file_index, Some(0));
        assert_eq!(reordered.diagnostic, d.diagnostic);
    }
}

#[test]
fn structurally_verified_nested_scalar_control_flow_keeps_file_identity() {
    use atto_compiler::browser_project_v1::compile_request_located;
    for source in [
        "pub fnc double(int x): int { if true then return x + false; else return x; fi }",
        "pub fnc double(int x): int { while true do val y: int = false; done return x; }",
        "pub fnc double(int x): int { loop { val y: int = false; break; } return x; }",
    ] {
        let data = pack(&[("main.atto", MAIN), ("math.atto", source)], 0);
        let d = compile_request_located(&data).unwrap_err();
        assert_eq!(d.diagnostic.code, "E_TYPE", "{source}: {:?}", d);
        assert_eq!(d.file_index, Some(1), "{source}: {:?}", d);
        let swapped = compile_request_located(&pack(&[("math.atto", source), ("main.atto", MAIN)], 1)).unwrap_err();
        assert_eq!(swapped.file_index, Some(0));
        assert_eq!(d.diagnostic, swapped.diagnostic);
        assert_eq!(d.diagnostic, compile_request(&data).unwrap_err());
    }
}

#[test]
fn verified_call_bindings_attribute_argument_errors_to_callers() {
    use atto_compiler::browser_project_v1::compile_request_located;
    let math = "pub fnc double(int x): int { return x+x; }";
    let qualified = MAIN.replace("math.double(21)", "math.double(true)");
    let named = "import double as twice from \"./math.atto\"; pub fnc main(): int { return twice(true); }";
    for root in [&qualified[..], named] {
        let data = pack(&[("math.atto", math), ("main.atto", root)], 1);
        let d = compile_request_located(&data).unwrap_err();
        assert_eq!(d.diagnostic.code, "E_TYPE", "{root}: {:?}", d);
        assert_eq!(d.file_index, Some(1), "{root}: {:?}", d);
        assert_eq!(d.diagnostic.pos.col, root.find("true").unwrap() as u32 + 1);
        assert_eq!(d.diagnostic, compile_request(&data).unwrap_err());
    }
    let sibling = "fnc twice(int x): int { return x+x; } pub fnc double(int x): int { return twice(true); }";
    let d = compile_request_located(&pack(&[("main.atto", MAIN), ("math.atto", sibling)], 0)).unwrap_err();
    assert_eq!(d.diagnostic.code, "E_TYPE");
    assert_eq!(d.file_index, Some(1));
    assert_eq!(d.diagnostic.pos.col, sibling.find("true").unwrap() as u32 + 1);
}


#[test]
fn graph_plan_diamond_deduplicates_units_but_preserves_each_edge() {
    use atto_compiler::browser_project_v1::plan_request;
    let root = "import a from './a.atto'; import b from './b.atto'; pub fnc main(): int { return a()+b(); }";
    let a = "import value from './shared.atto'; pub fnc a(): int { return value(); }";
    let b = "import value from './shared.atto'; pub fnc b(): int { return value(); }";
    let shared = "pub fnc value(): int { return 21; }";
    let files = [("shared.atto",shared),("main.atto",root),("b.atto",b),("a.atto",a),("unused.atto","@")];
    let plan = plan_request(&pack(&files,1)).unwrap();
    assert_eq!(plan.entry,1);
    assert_eq!(plan.postorder,vec![0,3,2,1]);
    assert_eq!(plan.edges.iter().map(|e|(e.importer,e.dependency)).collect::<Vec<_>>(),vec![(1,3),(3,0),(1,2),(2,0)]);
    let reversed = [("a.atto",a),("b.atto",b),("main.atto",root),("shared.atto",shared)];
    let plan2 = plan_request(&pack(&reversed,2)).unwrap();
    assert_eq!(plan2.postorder,vec![3,0,1,2]);
    assert_eq!(plan2.edges.len(),4);
    // Graph planning does not yet make transitive compilation executable.
    assert!(compile_request(&pack(&files,1)).is_err());
}

#[test]
fn graph_plan_immediate_edge_errors_and_cycles_are_located() {
    use atto_compiler::browser_project_v1::plan_request;
    let root = "import a from './a.atto'; pub fnc main(): int { return a(); }";
    let missing = "import value from './missing.atto'; pub fnc a(): int { return value(); }";
    let err = plan_request(&pack(&[("main.atto",root),("a.atto",missing)],0)).unwrap_err();
    assert_eq!((err.file_index,err.diagnostic.code),(Some(1),"E_IMPORT"));
    let cyclic = "import main from './main.atto'; pub fnc a(): int { return main(); }";
    let err = plan_request(&pack(&[("a.atto",cyclic),("main.atto",root)],1)).unwrap_err();
    assert_eq!((err.file_index,err.diagnostic.code),(Some(0),"E_IMPORT_CYCLE"));
    let a = "import value from './shared.atto'; pub fnc a(): int { return value(); }";
    let root = "import a from './a.atto'; import hidden from './shared.atto'; pub fnc main(): int { return a(); }";
    let shared = "fnc hidden(): int { return 1; } pub fnc value(): int { return hidden(); }";
    let err = plan_request(&pack(&[("a.atto",a),("shared.atto",shared),("main.atto",root)],2)).unwrap_err();
    assert_eq!((err.file_index,err.diagnostic.code),(Some(2),"E_PRIVATE"));
    let err = plan_request(b"ATP1").unwrap_err();
    assert_eq!(err.file_index,None);
}

#[test]
fn graph_plan_nested_relative_paths_preserve_original_ordinals() {
    use atto_compiler::browser_project_v1::plan_request;
    let root = "import a from './sub/a.atto'; pub fnc main(): int { return a(); }";
    let a = "import value from '../shared.atto'; pub fnc a(): int { return value(); }";
    let plan = plan_request(&pack(&[("src/shared.atto","pub fnc value(): int { return 42; }"),("src/sub/a.atto",a),("src/main.atto",root)],2)).unwrap();
    assert_eq!(plan.postorder,vec![0,1,2]);
}


#[test]
fn transitive_token_linker_executes_diamond_deterministically() {
    use atto_compiler::browser_project_v1::compile_request_transitive_located as compile;
    let root = "import a from './a.atto'; import b from './b.atto'; pub fnc main(): int { return a()+b(); }";
    let a = "import value from './shared.atto'; pub fnc a(): int { return value(); }";
    let b = "import * as common from './shared.atto'; pub fnc b(): int { return common.value(); }";
    let shared = "pub fnc value(): int { return 21; }";
    let files = [("shared.atto",shared),("main.atto",root),("b.atto",b),("a.atto",a)];
    let bytes=compile(&pack(&files,1)).unwrap();
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
    assert_eq!(bytes,compile(&pack(&[("a.atto",a),("b.atto",b),("main.atto",root),("shared.atto",shared)],2)).unwrap());
    assert!(compile_request(&pack(&files,1)).is_err());
}

#[test]
fn transitive_linker_attributes_caller_errors_and_denies_ambient_authority() {
    use atto_compiler::browser_project_v1::compile_request_transitive_located as compile;
    let root = "import a from './a.atto'; pub fnc hidden(): int { return 9; } pub fnc main(): int { return a(); }";
    let dep = "import * as s from './shared.atto'; pub fnc a(): int { return s.value(true); }";
    let shared = "pub fnc value(int x): int { return x; }";
    let err=compile(&pack(&[("shared.atto",shared),("main.atto",root),("a.atto",dep)],1)).unwrap_err();
    assert_eq!((err.file_index,err.diagnostic.code),(Some(2),"E_TYPE"));
    let private = "fnc value(int x): int { return x; }";
    let err=compile(&pack(&[("shared.atto",private),("main.atto",root),("a.atto",dep)],1)).unwrap_err();
    assert_eq!((err.file_index,err.diagnostic.code),(Some(2),"E_PRIVATE"));
    let ambient = "pub fnc a(): int { return hidden(); }";
    let err=compile(&pack(&[("main.atto",root),("a.atto",ambient)],0)).unwrap_err();
    assert_eq!((err.file_index,err.diagnostic.code),(Some(1),"E_UNBOUND"));
}


#[test]
fn graph_rejects_reserved_import_alias_even_when_unused() {
    use atto_compiler::browser_project_v1::{plan_request,compile_request_transitive_located};
    for source in [
        "import * as shared from './shared.atto'; pub fnc main(): int { return 42; }",
        "import value as shared from './shared.atto'; pub fnc main(): int { return 42; }",
    ] {
        let data = pack(&[("shared.atto","pub fnc value(): int { return 21; }"),("main.atto",source)],1);
        let planned = plan_request(&data).unwrap_err();
        let compiled = compile_request_transitive_located(&data).unwrap_err();
        assert_eq!(planned,compiled);
        assert_eq!((planned.file_index,planned.diagnostic.code),(Some(1),"E_SYNTAX"));
        assert_eq!(planned.diagnostic.pos.col,1);
    }
}


#[test]
fn single_typed_function_imports_reuse_checked_project_linker() {
    use atto_compiler::browser_project_v1::{compile_request_located as direct, compile_request_transitive_located as transitive};
    let dep = "fnc hidden(int x): int { return x; } pub fnc double(int x): int { return x+x; }";
    let plain = "import double as calc from './math.atto'; pub fnc main(): int { return calc(21); }";
    let typed = "import fnc double as calc from './math.atto'; pub fnc main(): int { return calc(21); }";
    let grouped = "import fnc [double as calc] from './math.atto'; pub fnc main(): int { return calc(21); }";
    // Only the transitive call links classes, so only it can miss one.
    for (compile, no_class) in [(direct as fn(&[u8]) -> _, "E_UNSUPPORTED"), (transitive, "E_UNBOUND")] {
        let expected = compile(&pack(&[("main.atto",plain),("math.atto",dep)],0)).unwrap();
        assert_eq!(expected, compile(&pack(&[("main.atto",grouped),("math.atto",dep)],0)).unwrap());
        assert_eq!(expected, compile(&pack(&[("main.atto",typed),("math.atto",dep)],0)).unwrap());
        assert_eq!(expected, compile(&pack(&[("math.atto",dep),("main.atto",typed)],1)).unwrap());
        for (root, code) in [
            ("import fnc hidden from './math.atto'; pub fnc main(): int { return hidden(42); }", "E_PRIVATE"),
            ("import fnc missing from './math.atto'; pub fnc main(): int { return 42; }", "E_UNBOUND"),
            ("import class ReplayWindow from './math.atto'; pub fnc main(): int { return 42; }", no_class),
            ("import fnc double from '../math.atto'; pub fnc main(): int { return double(21); }", "E_IMPORT_PATH"),
        ] {
            let d=compile(&pack(&[("math.atto",dep),("main.atto",root)],1)).unwrap_err();
            assert_eq!((d.file_index,d.diagnostic.code),(Some(1),code),"{root}: {:?}", d);
        }
    }
}

#[test]
fn explicit_local_namespace_is_the_checked_public_file_view() {
    use atto_compiler::browser_project_v1::{compile_request_located as direct, compile_request_transitive_located as transitive};
    let dep = "use namespace helpers; fnc hidden(int x): int { return x; } pub fnc double(int x): int { return x+x; }";
    let star = "import * as math from './math.atto'; pub fnc main(): int { return math.double(21); }";
    let explicit = "import namespace math from './math.atto'; pub fnc main(): int { return math.double(21); }";
    let alias = "import namespace helpers as math from './math.atto'; pub fnc main(): int { return math.double(21); }";
    for compile in [direct as fn(&[u8]) -> _, transitive] {
        let expected = compile(&pack(&[("main.atto",star),("math.atto",dep)],0)).unwrap();
        for main in [explicit, alias] {
            assert_eq!(expected, compile(&pack(&[("main.atto",main),("math.atto",dep)],0)).unwrap());
            assert_eq!(expected, compile(&pack(&[("math.atto",dep),("main.atto",main)],1)).unwrap());
        }
        for (main, code) in [
            ("import namespace math from './math.atto'; pub fnc main(): int { return math.hidden(42); }", "E_PRIVATE"),
            ("import namespace math from './math.atto'; pub fnc main(): int { return math.absent(42); }", "E_UNBOUND"),
            ("import namespace math from '../math.atto'; pub fnc main(): int { return 42; }", "E_IMPORT_PATH"),
            ("import namespace math from './missing.atto'; pub fnc main(): int { return 42; }", "E_IMPORT"),
            ("import namespace helpers as math from './math.atto'; import * as math from './math.atto'; pub fnc main(): int { return 42; }", "E_DUPLICATE"),
            ("import namespace math from pkg 'demo'; pub fnc main(): int { return 42; }", "E_UNSUPPORTED"),
        ] {
            let d = compile(&pack(&[("main.atto",main),("math.atto",dep)],0)).unwrap_err();
            assert_eq!(d.diagnostic.code,code,"{main}: {d:?}");
        }
    }
}


#[test]
fn package_browser_links_real_module_and_qualified_class() {
    const MANIFEST: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";
    const LIB: &str = "export pub module Lib; define module Lib as pub define class Point as pub int x: 42; end pub fnc twice(int x): int { return x+x; } fnc hidden(): int { return 7; } end";
    let build = |root: &str, dep: &str, reverse: bool| {
        let mut records = [("src/main.atto", root), ("src/lib.atto", dep), ("src/unused.atto", "@")];
        if reverse { records.reverse(); }
        let mut bytes = b"ATM1".to_vec();
        bytes.extend_from_slice(&(MANIFEST.len() as u16).to_le_bytes());
        bytes.extend_from_slice(MANIFEST.as_bytes());
        bytes.extend_from_slice(&pack(&records, if reverse { 2 } else { 0 }));
        compile_package_request(&bytes)
    };
    for root in [
        "import module Lib from './lib.atto'; pub fnc main(): int { return Lib.twice(21); }",
        "import module Lib as L from './lib.atto'; pub fnc main(): int { return L.twice(21); }",
        "import module Lib from './lib.atto'; pub fnc main(): int { let p = new Lib.Point(); return p.x; }",
    ] {
        let wasm = build(root, LIB, false).unwrap();
        assert!(wasm.starts_with(b"\0asm\x01\0\0\0"));
        assert_eq!(wasm, build(root, LIB, true).unwrap(), "{root}");
    }
    for (root, dep) in [
        ("import module Lib from './lib.atto'; pub fnc main(): int { return Lib.hidden(); }", LIB),
        ("import module Lib from './lib.atto'; pub fnc main(): int { return Lib.twice(true); }", LIB),
        ("import module Lib from './missing.atto'; pub fnc main(): int { return 42; }", LIB),
        ("import module Lib from './lib.atto'; pub fnc main(): int { return 42; }", "pub fnc Lib(): int { return 42; }"),
        ("import module Lib from './lib.atto'; pub fnc main(): int { let p = new Lib.Point(); return p.x; }", "export pub module Lib; define module Lib as define class Point as pub int x: 42; end end"),
        ("import class Point from './lib.atto'; pub fnc main(): int { return 42; }", LIB),
    ] {
        for reverse in [false, true] {
            assert!(build(root, dep, reverse).is_err(), "accepted {root}");
        }
    }
}


#[test]
fn mixed_local_namespace_and_function_groups_use_one_checked_source_edge() {
    use atto_compiler::browser_project_v1::{compile_request_located as direct, compile_request_transitive_located as transitive};
    let provider = "pub fnc double(int x): int { return x+x; } fnc hidden(int x): int { return x; }";
    let body = " pub fnc main(): int { return math.double(10)+calc(11); }";
    let headers = [
        "import * as math from './lib.atto'; import fnc double as calc from './lib.atto';",
        "import (namespace math, fnc double as calc) from './lib.atto';",
        "import [fnc double as calc, namespace math] from './lib.atto';",
        "import namespace math, fnc double as calc from './lib.atto';",
    ];
    for compile in [direct as fn(&[u8]) -> _, transitive] {
        let baseline = format!("{}{body}", headers[0]);
        let expected = compile(&pack(&[("main.atto",&baseline),("lib.atto",provider)],0)).unwrap();
        for header in &headers[1..] {
            let root = format!("{header}{body}");
            assert_eq!(expected,compile(&pack(&[("main.atto",&root),("lib.atto",provider)],0)).unwrap());
            assert_eq!(expected,compile(&pack(&[("lib.atto",provider),("main.atto",&root)],1)).unwrap());
        }
        let star = "import * as math from './lib.atto'; pub fnc main(): int { return math.double(21); }";
        let expected = compile(&pack(&[("main.atto",star),("lib.atto",provider)],0)).unwrap();
        for clause in ["namespace (math)", "namespace [math]", "(namespace math)", "[namespace math]"] {
            let root = format!("import {clause} from './lib.atto'; pub fnc main(): int {{ return math.double(21); }}");
            assert_eq!(expected,compile(&pack(&[("main.atto",&root),("lib.atto",provider)],0)).unwrap());
        }
        for clause in [
            "(namespace math, fnc hidden as calc)",
            "(namespace math, fnc absent as calc)",
            "(namespace math, fnc double as math)",
            "(namespace math, class Point)",
            "(namespace math, module Lib)",
            "(namespace math, namespace other)",
            "(namespace math as dotted.alias, fnc double as calc)",
        ] {
            let root = format!("import {clause} from './lib.atto'; pub fnc main(): int {{ return 42; }}");
            assert!(compile(&pack(&[("main.atto",&root),("lib.atto",provider)],0)).is_err(), "{root}");
        }
    }
}


#[test]
fn editable_manifest_selects_one_public_local_class_constructor() {
    const MANIFEST: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";
    const PROVIDER: &str = "use namespace geometry; pub define class Point as pub int x: 42; end";
    let build = |root: &str, provider: &str, reverse: bool| {
        let mut records = [("src/main.atto", root), ("src/point.atto", provider)];
        if reverse { records.reverse(); }
        let mut request = b"ATM1".to_vec();
        request.extend_from_slice(&(MANIFEST.len() as u16).to_le_bytes());
        request.extend_from_slice(MANIFEST.as_bytes());
        request.extend_from_slice(&pack(&records, if reverse { 1 } else { 0 }));
        compile_package_request(&request)
    };
    let direct = "use namespace demo; import class Point from './point.atto'; pub fnc main(): int { let p = new Point(); return p.x; }";
    let alias = "use namespace demo; import class Point as P from './point.atto'; pub fnc main(): int { let p = new P(); return p.x; }";
    let expected = build(direct, PROVIDER, false).unwrap();
    assert!(expected.starts_with(b"\0asm"));
    for root in [direct, alias] {
        for reverse in [false, true] {
            assert_eq!(expected, build(root, PROVIDER, reverse).unwrap());
        }
    }
    // Explicit annotations may produce different guest bytes from inference,
    // but alias spelling and input-record order must not alter either form.
    for (a, b) in [
        (direct.replace("let p =", "let Point p ="), alias.replace("let p =", "let P p =")),
        (direct.replace("let p =", "let p: Point ="), alias.replace("let p =", "let p: P =")),
    ] {
        let typed = build(&a, PROVIDER, false).unwrap();
        for reverse in [false, true] {
            assert_eq!(typed, build(&a, PROVIDER, reverse).unwrap());
            assert_eq!(typed, build(&b, PROVIDER, reverse).unwrap());
        }
    }
    for (root, provider) in [
        (direct, "define class Point as pub int x: 42; end"),
        (direct, "pub define class Other as pub int x: 42; end"),
        (direct, "pub fnc Point(): int { return 42; }"),
        (direct, "pub define class Point as int x: 42; end"),
        ("import class Point from './missing.atto'; pub fnc main(): int { return 0; }", PROVIDER),
        ("import class Point from '../..//point.atto'; pub fnc main(): int { return 0; }", PROVIDER),
        ("import class Point from './point.atto'; pub fnc main(): int { let Point p = 42; return 0; }", PROVIDER),
        ("import class Point from './point.atto'; pub fnc main(): int { let Point = 42; return 0; }", PROVIDER),
        ("import class Point from './point.atto'; pub fnc main(): int { let p = new Point(); return p.Point; }", PROVIDER),
        ("import class Point as P from './point.atto'; pub fnc main(): int { let p = new AttoLocalClassBridgeV1.Point(); return p.x; }", PROVIDER),
        ("import class Point from './point.atto'; import fnc other from './point.atto'; pub fnc main(): int { return 0; }", PROVIDER),
    ] {
        for reverse in [false, true] {
            assert!(build(root, provider, reverse).is_err(), "{root} / {provider}");
        }
    }
    // The general typed-selection linker admits class parameter types and
    // providers that publish more than one declaration.
    for (root, provider) in [
        ("import class Point from './point.atto'; fnc get(Point p): int { return p.x; } pub fnc main(): int { return get(new Point()); }", PROVIDER),
        (direct, "pub define class Point as pub int x: 42; end pub fnc other(): int { return 0; }"),
        ("import class Point, fnc other from './point.atto'; pub fnc main(): int { let p = new Point(); return p.x + other(); }",
            "pub define class Point as pub int x: 42; end pub fnc other(): int { return 0; }"),
    ] {
        for reverse in [false, true] {
            assert!(build(root, provider, reverse).is_ok(), "{root} / {provider}");
        }
    }
}

/// Every spec v2 local import kind links through one editable-manifest
/// lane, alone or combined in one program, with fail-closed denials.
#[test]
fn editable_manifest_links_every_local_import_kind_together() {
    const MANIFEST: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";
    const MATH: &str = "use namespace math; fnc twice(int x): int { return x + x; } pub fnc double(int x): int { return twice(x); } pub fnc one(): int { return 1; }";
    const LIB: &str = "export pub module Lib; define module Lib as pub define class Point as pub int x: 40; end fnc base(): int { return 21; } pub fnc twice(int x): int { return x + x; } pub fnc answer(): int { return twice(base()); } end";
    const SHAPES: &str = "use namespace shapes; pub define class Point as pub int x: 40; end";
    let build = |root: &str, reverse: bool| {
        let root = format!("use namespace demo; {root}");
        let mut records = vec![("main.atto", root.as_str()), ("math.atto", MATH), ("lib.atto", LIB), ("shapes.atto", SHAPES)];
        if reverse { records.reverse(); }
        let entry = if reverse { 3 } else { 0 };
        let mut request = b"ATM1".to_vec();
        request.extend_from_slice(&(MANIFEST.len() as u16).to_le_bytes());
        request.extend_from_slice(MANIFEST.as_bytes());
        request.extend_from_slice(&pack(&records, entry));
        compile_package_request(&request)
    };
    // Each accepted root is reachable-only: unused providers are not supplied.
    let only = |root: &str, keep: &[&str], reverse: bool| {
        let root = format!("use namespace demo; {root}");
        let mut records = vec![("main.atto", root.as_str())];
        for (p, s) in [("math.atto", MATH), ("lib.atto", LIB), ("shapes.atto", SHAPES)] {
            if keep.contains(&p) { records.push((p, s)); }
        }
        if reverse { records.reverse(); }
        let entry = if reverse { records.len() as u16 - 1 } else { 0 };
        let mut request = b"ATM1".to_vec();
        request.extend_from_slice(&(MANIFEST.len() as u16).to_le_bytes());
        request.extend_from_slice(MANIFEST.as_bytes());
        request.extend_from_slice(&pack(&records, entry));
        compile_package_request(&request)
    };
    for (root, keep) in [
        ("import * as m from './math.atto'; pub fnc main(): int { return m.double(21); }", &["math.atto"][..]),
        ("import namespace math from './math.atto'; pub fnc main(): int { return math.double(21); }", &["math.atto"]),
        ("import namespace math as m from './math.atto'; pub fnc main(): int { return m.double(21); }", &["math.atto"]),
        ("import math from './math.atto'; pub fnc main(): int { return math.double(21); }", &["math.atto"]),
        ("import math as m from './math.atto'; pub fnc main(): int { return m.double(21); }", &["math.atto"]),
        ("import fnc double from './math.atto'; pub fnc main(): int { return double(21); }", &["math.atto"]),
        ("import fnc double as d, one from './math.atto'; pub fnc main(): int { return d(20) + one() + one(); }", &["math.atto"]),
        ("import fnc [double as d, one] from './math.atto'; pub fnc main(): int { return d(20) + one() + one(); }", &["math.atto"]),
        ("import namespace math, fnc one from './math.atto'; pub fnc main(): int { return math.double(20) + one() + one(); }", &["math.atto"]),
        ("import namespace math from './math.atto'; import fnc one from './math.atto'; pub fnc main(): int { return math.double(20) + one() + one(); }", &["math.atto"]),
        ("import module Lib from './lib.atto'; pub fnc main(): int { return Lib.twice(21); }", &["lib.atto"]),
        ("import module Lib as L from './lib.atto'; pub fnc main(): int { return L.answer(); }", &["lib.atto"]),
        ("import (module Lib as L) from './lib.atto'; pub fnc main(): int { return L.twice(21); }", &["lib.atto"]),
        ("import class Point as P from './shapes.atto'; pub fnc main(): int { let p: P = new P(); return p.x + 2; }", &["shapes.atto"]),
    ] {
        let wasm = only(root, keep, false).unwrap_or_else(|d| panic!("{root}: {d:?}"));
        assert!(wasm.starts_with(b"\0asm\x01\0\0\0"));
        assert_eq!(wasm, only(root, keep, true).unwrap(), "record order changed guest: {root}");
    }
    let all = "import module Lib as L from './lib.atto'; import namespace math from './math.atto'; \
        import fnc one from './math.atto'; import class Point from './shapes.atto'; \
        pub fnc main(): int { let p = new Point(); return p.x - L.twice(1) + math.double(1) + one() + one(); }";
    assert_eq!(build(all, false).unwrap(), build(all, true).unwrap());
    for (root, code) in [
        ("import fnc twice from './math.atto'; pub fnc main(): int { return twice(21); }", "E_PRIVATE"),
        ("import fnc missing from './math.atto'; pub fnc main(): int { return 42; }", "E_UNBOUND"),
        ("import class double from './math.atto'; pub fnc main(): int { return 42; }", "E_IMPORT_KIND"),
        ("import fnc Point from './shapes.atto'; pub fnc main(): int { return 42; }", "E_IMPORT_KIND"),
        ("import fnc one from './math.atto'; fnc one(): int { return 1; } pub fnc main(): int { return one(); }", "E_DUPLICATE"),
        ("import fnc one as o, double as o from './math.atto'; pub fnc main(): int { return 42; }", "E_DUPLICATE"),
        ("import fnc one from '../math.atto'; pub fnc main(): int { return 42; }", "E_IMPORT_PATH"),
        ("import class Point, fnc one, module x, y from './math.atto'; pub fnc main(): int { return 42; }", "E_SYNTAX"),
        ("import fnc one from './math.atto'; pub fnc main(): int { let f = one; return 42; }", "E_UNSUPPORTED"),
        ("import class Point from './shapes.atto'; pub fnc main(): int { let Point = 42; return Point; }", "E_DUPLICATE"),
        ("import module Lib, fnc one from './lib.atto'; pub fnc main(): int { return 42; }", "E_UNSUPPORTED"),
    ] {
        for reverse in [false, true] {
            let error = build(root, reverse).expect_err(root);
            assert_eq!(error.code, code, "{root}: {error:?}");
        }
    }
}

#[test]
fn editable_manifest_diagnostics_name_source_namespaces_not_internal_aliases() {
    const MANIFEST: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";
    let main = "use namespace demo; import namespace math from './math.atto'; pub fnc main(): int { return math.twice(21); }";
    let math = "use namespace math; fnc twice(int x): int { return x + x; } pub fnc one(): int { return 1; }";
    let mut request = b"ATM1".to_vec();
    request.extend_from_slice(&(MANIFEST.len() as u16).to_le_bytes());
    request.extend_from_slice(MANIFEST.as_bytes());
    request.extend_from_slice(&pack(&[("main.atto", main), ("math.atto", math)], 0));
    let error = compile_package_request(&request).unwrap_err();
    assert_eq!(error.code, "E_PRIVATE");
    assert!(error.message.contains("math.twice"), "{}", error.message);
    assert!(!error.message.contains("__atto_"), "{}", error.message);
}


#[test]
fn editable_manifest_generated_import_edge_is_not_source_authority() {
    const MANIFEST: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";
    const MATH: &str = "use namespace math; pub fnc answer(): int { return 42; } fnc hidden(): int { return 7; } pub define class Point as pub int x: 1; end";
    let build = |root: &str, reverse: bool| {
        let mut records = [("main.atto", root), ("math.atto", MATH)];
        if reverse { records.reverse(); }
        let mut request = b"ATM1".to_vec();
        request.extend_from_slice(&(MANIFEST.len() as u16).to_le_bytes());
        request.extend_from_slice(MANIFEST.as_bytes());
        request.extend_from_slice(&pack(&records, if reverse { 1 } else { 0 }));
        compile_package_request(&request)
    };
    for (root, code) in [
        ("import fnc answer from './math.atto'; pub fnc main(): int { return AttoFnImport0.answer(); }", "E_RESERVED"),
        ("import fnc answer from './math.atto'; pub fnc main(): int { return AttoFnImport0.hidden(); }", "E_RESERVED"),
        ("import namespace math as AttoFnImport0 from './math.atto'; pub fnc main(): int { return 42; }", "E_RESERVED"),
        ("import fnc hidden from './math.atto'; pub fnc main(): int { return 42; }", "E_PRIVATE"),
        ("import class answer from './math.atto'; pub fnc main(): int { return 42; }", "E_IMPORT_KIND"),
        ("import fnc Point from './math.atto'; pub fnc main(): int { return 42; }", "E_IMPORT_KIND"),
        ("import fnc missing from './math.atto'; pub fnc main(): int { return 42; }", "E_UNBOUND"),
    ] {
        for reverse in [false, true] {
            let error = build(root, reverse).unwrap_err();
            assert_eq!(error.code, code, "{root}: {error:?}");
        }
    }
    let source = "import fnc answer from './math.atto'; pub fnc main(): int { let AttoFnImporter = 0; return answer() + AttoFnImporter; }";
    let expected = build(source, false).unwrap();
    assert_eq!(expected, build(source, true).unwrap());
}

#[test]
fn persistent_sequence_diagnostics_match_spec_in_both_compilers() {
    // atto-spec/contracts/persistent-immutable-collections-v1/cases.json
    for (body, code) in [
        ("const Vector<int> data = [1,2,3]; data[0] = 42;", "E_IMMUTABLE"),
        ("let Vector<int> data = [1,2,3]; data[0] = 42;", "E_IMMUTABLE"),
        ("val data = [];", "E_TYPE_INFERENCE"),
        ("val n = 42; const Vector<int> data = [n];", "E_NON_CONST_INITIALIZER"),
        // Collection lowering must preserve the ordinary wildcard diagnostic.
        ("val Vector<int> _ = [42];", "E_WILDCARD_BINDING"),
        ("const _: List<int> = [];", "E_WILDCARD_BINDING"),
        ("let _ as Set<int> = Set.of(1);", "E_WILDCARD_BINDING"),
        ("val Vector<int> a = [1]; val Map<string,int> _ = {};", "E_WILDCARD_BINDING"),
    ] {
        let source = format!("pub fnc main(): int {{ {body} return 0; }}");
        let frame = pack(&[("main.atto", &source)], 0);
        assert_eq!(atto_compiler::compile(&source).unwrap_err().code, code, "{body}");
        assert_eq!(compile_request(&frame).unwrap_err().code, code, "{body}");
    }
}
