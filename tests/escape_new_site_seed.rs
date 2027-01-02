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

#[test]
fn adjacent_typed_store_retains_fresh_leaf_but_scalar_flow_does_not(){
    let src="define class Leaf as pub val int n = 42; end define class Parcel as pub let Leaf child = new Leaf(); pub let int extra = 0; end pub fnc main(): int { let mut a = new Parcel(); a.child = new Leaf(); a.extra = 1; return a.child.n; }";
    let (bytes,report)=compile_with_checked_new_seed(src,"src/main.atto").unwrap();
    assert_eq!(bytes,compile(src).unwrap());
    assert_eq!(report.retains.len(),1);
    let h=report.sites.iter().find(|s|s.id==report.retains[0].from).unwrap();
    let r=report.sites.iter().find(|s|s.id==report.retains[0].to).unwrap();
    assert_eq!((&*h.class,&*r.class),("Parcel","Leaf"));
    assert_eq!(h.boundary_mask,32);assert_eq!(r.boundary_mask,32);
    assert!(!report.placement_authorized);
    let separated=src.replace("a.child = new Leaf();","a.extra = 2; a.child = new Leaf();");
    assert_eq!(compile_with_checked_new_seed(&separated,"src/main.atto").unwrap().1.retains.len(),1);
    let blocked=src.replace("a.child = new Leaf();","block { val k = 1; } a.child = new Leaf();");
    assert!(compile_with_checked_new_seed(&blocked,"src/main.atto").unwrap().1.retains.is_empty());
    let scalar=src.replace("a.child = new Leaf();","val k = 1; a.child = new Leaf();");
    assert_eq!(compile_with_checked_new_seed(&scalar,"src/main.atto").unwrap().1.retains.len(),1);
}

#[test]
fn explicit_move_transfers_return_origin_without_inventing_allocation(){
    let src="define class Parcel as pub let int value = 42; end fnc make(): Parcel { let a = new Parcel(); let b = move! a; let c = move! b; return c; } fnc read(Parcel p): int { return p.value; } pub fnc main(): int { val owner = make(); return read(owner); }";
    let (bytes,r)=compile_with_checked_new_seed(src,"src/main.atto").unwrap();
    assert_eq!(bytes,compile(src).unwrap());
    assert_eq!(r.sites.len(),1);
    assert_eq!(r.sites[0].class,"Parcel");
    assert_eq!(r.sites[0].boundary_mask,33);
    assert!(r.retains.is_empty());
    assert!(!r.placement_authorized);
    let invalid=src.replace("return c;","return a;");
    assert!(compile_with_checked_new_seed(&invalid,"src/main.atto").is_err());
    let blocked=src.replace("let c = move! b;","block { val k = 1; } let c = move! b;");
    assert_eq!(compile_with_checked_new_seed(&blocked,"src/main.atto").unwrap().1.sites[0].boundary_mask,32);
    // The new owner may write, also when a call made the object. The old name may not.
    let write="define class Parcel as pub let int value = 42; end pub fnc main(): int { let a = new Parcel(); let mut b = move! a; b.value = 41; return b.value; }";
    let (bytes,r)=compile_with_checked_new_seed(write,"src/main.atto").unwrap();
    assert_eq!(bytes,compile(write).unwrap());
    assert_eq!((r.sites.len(),r.retains.len(),r.placement_authorized),(1,0,false));
    let old_name=write.replace("b.value = 41;","a.value = 41;");
    assert!(compile_with_checked_new_seed(&old_name,"src/main.atto").is_err());
    let from_call=write.replace("pub fnc main()","fnc make(): Parcel { return new Parcel(); } pub fnc main()").replace("let a = new Parcel();","let a = make();");
    assert_eq!(compile_with_checked_new_seed(&from_call,"src/main.atto").unwrap().0,compile(&from_call).unwrap());
}

#[test]
fn checked_new_receipt_emits_explicit_class_kind(){
    let source="define class C as pub let int x = 21; end pub fnc main(): int { val a = new C(); return a.x; }";
    let receipt=atto_compiler::escape_new_site_seed::compile_checked_new_receipt(source,"src/main.atto").unwrap();
    // The browser compiler intentionally has no Cargo dependencies. For this
    // fixed ASCII fixture compare the entire canonical diagnostic envelope
    // against independently inspected typed fields, not substring checks.
    let (guest,report)=compile_with_checked_new_seed(source,"src/main.atto").unwrap();
    assert_eq!(report.sites.len(),1);
    assert!(report.retains.is_empty());
    assert_eq!(report.coverage,"partial");
    assert!(!report.placement_authorized);
    let site=&report.sites[0];
    assert_eq!(site.class,"C");
    assert_eq!(site.function,"main");
    let expected=format!(
        r#"{{"schema":"atto-checked-new-seed-v1","producer":"atto-source.rs","unit":"src/main.atto","source_sha256":"{}","guest_sha256":"{}","coverage":"partial","placement_authorized":false,"gap":"{}","sites":[{{"id":"{}","kind":"CLASS","function":"main","arity":{},"ordinal":{},"class":"C","line":{},"col":{},"boundary_mask":{}}}],"retains":[]}}"#,
        atto_compiler::sha256::hex_digest(source.as_bytes()),
        atto_compiler::sha256::hex_digest(&guest),
        report.gap,site.id,site.arity,site.ordinal,site.line,site.col,site.boundary_mask);
    assert_eq!(receipt,expected);
    assert_eq!(receipt,atto_compiler::escape_new_site_seed::compile_checked_new_receipt(source,"src/main.atto").unwrap());
}

#[test]
fn checked_new_receipt_preserves_independent_return_and_unknown_bits(){
    let source=include_str!("fixtures/pass/53-class-param-and-return.atto");
    let (guest,report)=compile_with_checked_new_seed(source,"src/main.atto").unwrap();
    assert_eq!(report.sites.len(),1);
    assert_eq!(report.sites[0].boundary_mask,33);
    assert!(!report.placement_authorized);
    let receipt=atto_compiler::escape_new_site_seed::compile_checked_new_receipt(source,"src/main.atto").unwrap();
    let site=&report.sites[0];
    let expected=format!(
        r#"{{"schema":"atto-checked-new-seed-v1","producer":"atto-source.rs","unit":"src/main.atto","source_sha256":"{}","guest_sha256":"{}","coverage":"partial","placement_authorized":false,"gap":"{}","sites":[{{"id":"{}","kind":"CLASS","function":"{}","arity":{},"ordinal":{},"class":"{}","line":{},"col":{},"boundary_mask":33}}],"retains":[]}}"#,
        atto_compiler::sha256::hex_digest(source.as_bytes()),
        atto_compiler::sha256::hex_digest(&guest),
        report.gap,site.id,site.function,site.arity,site.ordinal,site.class,site.line,site.col);
    assert_eq!(receipt,expected);
}

#[test]
fn checked_new_receipt_is_valid_json_and_remains_partial(){
    let source="define class C as pub let int x = 21; end pub fnc main(): int { val a = new C(); return a.x; }";
    let bytes=compile(source).unwrap();
    let receipt=atto_compiler::escape_new_site_seed::compile_checked_new_receipt(source,"src/main.atto").unwrap();
    assert!(receipt.starts_with('{') && receipt.ends_with('}'));
    for field in [
        r#""schema":"atto-checked-new-seed-v1""#,
        r#""producer":"atto-source.rs""#,
        r#""unit":"src/main.atto""#,
        r#""coverage":"partial""#,
        r#""placement_authorized":false"#,
        r#""class":"C""#,
        r#""boundary_mask":32"#,
        r#""retains":[]"#,
    ] {
        assert!(receipt.contains(field), "missing {field} in {receipt}");
    }
    assert!(receipt.contains("original allocation provenance"));
    assert!(receipt.contains(&format!(r#""guest_sha256":"{}""#, atto_compiler::sha256::hex_digest(&bytes))));
    assert_eq!(receipt.matches(r#""kind":"#).count(), 1);
}
