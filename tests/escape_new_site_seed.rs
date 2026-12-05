use atto_compiler::{compile,escape_new_site_seed::compile_with_checked_new_seed};

#[test]
fn checked_constructor_sites_are_partial_and_snapshot_bound(){
    let source="define class C as pub let int x = 21; end pub fnc main(): int { val a = new C(); val b = new C(); return a.x+b.x; }";
    let (bytes,report)=compile_with_checked_new_seed(source,"src/main.atto").unwrap();
    assert_eq!(bytes,compile(source).unwrap());
    assert_eq!(report.coverage,"partial");
    assert!(!report.placement_authorized);
    assert_eq!(report.sites.len(),2);
    assert_ne!(report.sites[0].id,report.sites[1].id);
    assert!(report.sites.iter().all(|s|s.class=="C"&&s.boundary_mask==32));
    assert_eq!(report,compile_with_checked_new_seed(source,"src/main.atto").unwrap().1);
    let other=compile_with_checked_new_seed(source,"src/other.atto").unwrap().1;
    assert_ne!(report.sites[0].id,other.sites[0].id);
    let changed=compile_with_checked_new_seed(&format!("{source}\n"),"src/main.atto").unwrap().1;
    assert_ne!(report.sites[0].id,changed.sites[0].id);
}

#[test]
fn empty_inventory_is_not_no_escape_and_rejections_leave_no_capture(){
    let scalar="pub fnc main(): int { return 42; }";
    for (source,unit) in [("pub fnc main(): int { return new Missing(); }","src/main.atto"),
        (scalar,"../main.atto")] {
        assert!(compile_with_checked_new_seed(source,unit).is_err());
        assert!(!atto_compiler::index_export::enabled());
    }
    let (_,report)=compile_with_checked_new_seed(scalar,"src/main.atto").unwrap();
    assert!(report.sites.is_empty());
    assert_eq!(report.coverage,"partial");
    assert!(!report.placement_authorized);
}

#[test]
fn nested_index_capture_is_not_destroyed(){
    atto_compiler::index_export::begin();
    assert!(compile_with_checked_new_seed("pub fnc main(): int { return 42; }","src/main.atto").is_err());
    assert!(atto_compiler::index_export::enabled());
    let _=atto_compiler::index_export::finish();
}

#[test]
fn direct_return_root_is_independent_of_unknown(){
    let source=include_str!("fixtures/pass/53-class-param-and-return.atto");
    let (bytes,report)=compile_with_checked_new_seed(source,"src/main.atto").unwrap();
    assert_eq!(bytes,compile(source).unwrap());
    assert_eq!(report.sites.len(),1);
    assert_eq!(report.sites[0].boundary_mask,33);
    assert!(!report.placement_authorized);
}
