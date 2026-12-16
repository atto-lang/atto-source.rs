use atto_compiler::{browser_project_v1::compile_request, compile_with_imports, SOURCE_CAP};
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
fn malformed_and_unattributed_checker_errors_never_guess_a_file() {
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
    // Other combined checker errors are not certified by this narrow hook.
    let unknown = "pub fnc double(int x): int { return missing(); }";
    let error = compile_request_located(&pack(&[("main.atto", MAIN), ("math.atto", unknown)], 0)).unwrap_err();
    assert_eq!(error.file_index, None);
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
fn workspace_projection_uses_actual_compiler_graph_across_record_permutations() {
    use atto_compiler::browser_project_v1::plan_request;
    use std::collections::BTreeSet;
    let files = [
        ("packages/contracts/shared.atto", "pub fnc value(): int { return 21; }"),
        ("apps/orders/main.atto", "import a from '../../packages/domain/a.atto'; import b from '../../packages/domain/b.atto'; pub fnc main(): int { return a()+b(); }"),
        ("packages/domain/b.atto", "import value from '../contracts/shared.atto'; pub fnc b(): int { return value(); }"),
        ("packages/domain/a.atto", "import value from '../contracts/shared.atto'; pub fnc a(): int { return value(); }"),
        ("apps/payments/main.atto", "pub fnc main(): int { return 7; }"),
    ];
    fn permutations(items: &mut [usize], offset: usize, result: &mut Vec<Vec<usize>>) {
        if offset == items.len() {
            result.push(items.to_vec());
            return;
        }
        for i in offset..items.len() {
            items.swap(offset, i);
            permutations(items, offset + 1, result);
            items.swap(offset, i);
        }
    }
    let mut orders = Vec::new();
    permutations(&mut [0, 1, 2, 3, 4], 0, &mut orders);
    assert_eq!(orders.len(), 120);
    let owner = |path: &str| -> &'static str {
        if path.starts_with("apps/orders/") { "orders" }
        else if path.starts_with("apps/payments/") { "payments" }
        else if path.starts_with("packages/domain/") { "domain" }
        else if path.starts_with("packages/contracts/") { "contracts" }
        else { panic!("unexpected fixture path") }
    };
    let expected = BTreeSet::from([("domain", "contracts"), ("orders", "domain")]);
    for order in orders {
        let records: Vec<_> = order.iter().map(|&i| files[i]).collect();
        let entry = order.iter().position(|&i| i == 1).unwrap() as u16;
        let plan = plan_request(&pack(&records, entry)).unwrap();
        assert_eq!(plan.entry, entry);
        assert_eq!(plan.postorder.len(), 4);
        assert_eq!(plan.edges.len(), 4);
        assert!(!plan.postorder.iter().any(|&i| owner(records[i as usize].0) == "payments"));
        let projected: BTreeSet<_> = plan.edges.iter().filter_map(|edge| {
            let a = owner(records[edge.importer as usize].0);
            let b = owner(records[edge.dependency as usize].0);
            (a != b).then_some((a, b))
        }).collect();
        assert_eq!(projected, expected);
    }
}
