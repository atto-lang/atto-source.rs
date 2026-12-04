use atto_compiler::namespace_recheck::{Edition, UnitFacts, UnitId, plan};
const ABI_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ABI_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
fn id(pkg: &str, path: &str) -> UnitId { UnitId::new(pkg,path).unwrap() }
fn unit(pkg:&str,path:&str,source:&str,edition:Edition,root:Option<&str>,abi:Option<&str>,imports:Vec<UnitId>)->UnitFacts {
    UnitFacts::from_resolved(id(pkg,path),source,edition,root,abi,imports).unwrap()
}
fn v3(path:&str, source:&str, abi:Option<&str>, imports:Vec<UnitId>)->UnitFacts{
    unit("shop",path,source,Edition::ProposedV3,Some("shop_app"),abi,imports)
}
#[test]
fn explicit_edition_and_scope_identity() {
    let body="pub fnc f(): int { return 1; }";
    let a=v3("src/a.atto",body,Some(ABI_A),vec![]);
    let b=v3("src/b.atto",body,Some(ABI_A),vec![]);
    let file=v3("src/a.atto",&format!("use file namespace; {body}"),Some(ABI_A),vec![]);
    assert_eq!(a.scope(),file.scope());
    assert_ne!(a.scope(),b.scope());
    let default=format!("use default namespace; {body}");
    let root=v3("src/a.atto",&default,Some(ABI_A),vec![]);
    let named=v3("other/b.atto",&format!("use namespace shop_app; {body}"),Some(ABI_A),vec![]);
    assert_eq!(root.scope(),named.scope());
    let old=unit("shop","src/a.atto",&default,Edition::V2,Some("shop_app"),Some(ABI_A),vec![]);
    assert_ne!(old.scope(),root.scope());
    assert_eq!(old.scope(),unit("shop","src/a.atto",body,Edition::V2,None,Some(ABI_A),vec![]).scope());
    assert_eq!(a.scope(),unit("shop","src/a.atto",&default,Edition::ProposedV3,None,Some(ABI_A),vec![]).scope());
    let folder=format!("use folder namespace; {body}");
    let f=v3("src/a.atto",&folder,Some(ABI_A),vec![]);
    assert_eq!(f.scope(),v3("src/b.atto",&folder,Some(ABI_A),vec![]).scope());
    assert_ne!(f.scope(),v3("other/src/b.atto",&folder,Some(ABI_A),vec![]).scope());
    assert_ne!(f.scope(),v3("src/b.atto",&format!("use namespace src; {body}"),Some(ABI_A),vec![]).scope());
    assert_ne!(f.scope(),unit("other","src/a.atto",&folder,Edition::ProposedV3,Some("shop_app"),Some(ABI_A),vec![]).scope());
    assert_eq!(v3("src/a.atto",&format!("use default namespace(1); {body}"),Some(ABI_A),vec![]).scope(),
               v3("src/b.atto",&format!("use namespace src; {body}"),Some(ABI_A),vec![]).scope());
}
#[test]
fn shared_scope_membership_and_body_only_edit() {
    let a=v3("a.atto","use default namespace; fnc f():int{return 1;}",Some(ABI_A),vec![]);
    let b=v3("other/b.atto","use namespace shop_app; fnc g():int{return 2;}",Some(ABI_A),vec![]);
    let c=v3("other/c.atto","fnc h():int{return 3;}",Some(ABI_A),vec![]);
    let before=vec![a.clone(),b.clone(),c.clone()];
    assert!(plan(&before,&before).unwrap().recheck.is_empty());
    let edited=v3("a.atto","use default namespace; fnc f():int{return 4;}",Some(ABI_A),vec![]);
    let p=plan(&before,&[edited.clone(),b.clone(),c.clone()]).unwrap();
    assert_eq!(p.recheck,[a.id().clone()].into_iter().collect());
    let changed=v3("a.atto","use default namespace; fnc f():int{return 4;}",Some(ABI_B),vec![]);
    assert_eq!(plan(&before,&[changed,b.clone(),c.clone()]).unwrap().recheck,
        [a.id().clone(),b.id().clone()].into_iter().collect());
    let moved=v3("a.atto","use file namespace; fnc f():int{return 4;}",Some(ABI_A),vec![]);
    assert_eq!(plan(&before,&[moved,b.clone(),c.clone()]).unwrap().recheck,
        [a.id().clone(),b.id().clone()].into_iter().collect());
    let removed=plan(&before,&[b.clone(),c]).unwrap();
    assert_eq!(removed.removed,[a.id().clone()].into_iter().collect());
    assert_eq!(removed.recheck,[b.id().clone()].into_iter().collect());
}
#[test]
fn old_new_dependency_closure_and_negative_lookups() {
    let a=v3("a.atto","fnc f():int{return 1;}",Some(ABI_A),vec![]);
    let b=v3("b.atto","fnc g():int{return 2;}",Some(ABI_A),vec![a.id().clone()]);
    let c=v3("c.atto","fnc h():int{return 3;}",Some(ABI_A),vec![b.id().clone()]);
    let before=vec![a.clone(),b.clone(),c.clone()];
    let after=vec![b.clone(),c.clone()];
    let p=plan(&before,&after).unwrap();
    assert_eq!(p.recheck,[b.id().clone(),c.id().clone()].into_iter().collect());
    let restored=plan(&after,&before).unwrap();
    assert_eq!(restored.recheck,before.iter().map(|x|x.id().clone()).collect());
    let rebound=v3("b.atto","fnc g():int{return 2;}",Some(ABI_A),vec![id("other","a.atto")]);
    assert_eq!(plan(&before,&[a,rebound,c.clone()]).unwrap().recheck,
        [b.id().clone(),c.id().clone()].into_iter().collect());
}
#[test]
fn unverified_interface_is_conservative_and_inventory_order_independent() {
    let a=v3("a.atto","define class C { int x; }",None,vec![]);
    let b=v3("b.atto","fnc g():int{return 2;}",Some(ABI_A),vec![a.id().clone()]);
    let edited=v3("a.atto","define class C { bool x; }",None,vec![]);
    let before=[a.clone(),b.clone()];
    let p=plan(&before,&[edited.clone(),b.clone()]).unwrap();
    assert_eq!(p.recheck,[a.id().clone(),b.id().clone()].into_iter().collect());
    assert_eq!(p,plan(&[b.clone(),a],&[b,edited]).unwrap());
}
#[test]
fn bad_facts_and_duplicate_inventory_rejected() {
    assert!(UnitId::new("shop","../x.atto").is_err());
    assert!(UnitId::new("","a.atto").is_err());
    let a=v3("a.atto","fnc f():int{return 1;}",Some(ABI_A),vec![]);
    assert!(plan(&[],&[a.clone(),a]).is_err());
    assert!(UnitFacts::from_resolved(id("shop","a.atto"),"use default namespace; fnc f():int{return 1;}",
       Edition::ProposedV3,Some("bad-name"),Some(ABI_A),vec![]).is_err());
    assert!(UnitFacts::from_resolved(id("shop","a.atto"),"fnc f():int{return 1;}",
       Edition::V2,None,Some("bad"),vec![]).is_err());
}

fn bound(path:&str, source:&str, abi:&str, imports:Vec<UnitId>, binding:Option<&str>)->UnitFacts {
    UnitFacts::from_resolved_with_bindings(id("shop",path),source,Edition::V2,None,
        Some(abi),imports,binding).unwrap()
}
#[test]
fn same_provider_binding_changes_and_unknown_bindings_are_not_hits() {
    let a=bound("a.atto","fnc f():int{return 1;}",ABI_A,vec![],Some(ABI_A));
    let b=bound("b.atto","fnc g():int{return 2;}",ABI_A,vec![a.id().clone()],Some(ABI_A));
    let c=bound("c.atto","fnc h():int{return 3;}",ABI_A,vec![b.id().clone()],Some(ABI_A));
    let before=vec![a.clone(),b.clone(),c.clone()];
    assert!(plan(&before,&before).unwrap().recheck.is_empty());
    for digest in [Some(ABI_B),None] {
        let changed=bound("b.atto","fnc g():int{return 2;}",ABI_A,vec![a.id().clone()],digest);
        let after=vec![a.clone(),changed,c.clone()];
        let p=plan(&before,&after).unwrap();
        assert!(p.reparse.is_empty());
        assert_eq!(p.recheck,[b.id().clone(),c.id().clone()].into_iter().collect());
        if digest.is_none() {
            assert_eq!(plan(&after,&after).unwrap().recheck,p.recheck);
        }
    }
    assert!(UnitFacts::from_resolved_with_bindings(id("shop","b.atto"),"fnc g():int{return 2;}",
        Edition::V2,None,Some(ABI_A),vec![],Some("invalid")).is_err());
}

#[test]
fn root_namespace_and_file_identity_bounds() {
    for root in ["", "parent", "self", "super", "pkg", "a..b", "a."] {
        assert!(UnitFacts::from_resolved(id("shop","a.atto"),"use default namespace;",
            Edition::ProposedV3,Some(root),Some(ABI_A),vec![]).is_err(),"{root}");
    }
    let root=vec!["a";33].join(".");
    assert!(UnitFacts::from_resolved(id("shop","a.atto"),"use default namespace;",
        Edition::ProposedV3,Some(&root),Some(ABI_A),vec![]).is_err());
    for path in [".atto","dir/.atto"] { assert!(UnitId::new("shop",path).is_err()); }
}

#[test]
fn exhaustive_three_unit_reverse_closure_against_fixed_point() {
    let paths=["a.atto","b.atto","c.atto"];
    let ids=paths.map(|p|id("shop",p));
    let snapshot=|graph:u16, roots:u8| -> Vec<UnitFacts> {
        (0..3).map(|i|bound(paths[i],"fnc f():int{return 1;}",
            if roots&(1<<i)!=0 {ABI_B} else {ABI_A},
            (0..3).filter(|&j|graph&(1<<(3*i+j))!=0).map(|j|ids[j].clone()).collect(),
            Some(ABI_A))).collect()
    };
    for graph in 0u16..512 {
        let before=snapshot(graph,0);
        for roots in 0u8..8 {
            let after=snapshot(graph,roots);
            let mut expected=roots;
            loop {
                let prior=expected;
                for i in 0..3 {
                    for j in 0..3 {
                        if graph&(1<<(3*i+j))!=0 && prior&(1<<j)!=0 { expected|=1<<i; }
                    }
                }
                if prior==expected {break;}
            }
            let actual=plan(&before,&after).unwrap();
            assert!(actual.reparse.is_empty());
            assert_eq!(actual.recheck,(0..3).filter(|&i|expected&(1<<i)!=0)
                .map(|i|ids[i].clone()).collect(),"graph={graph} roots={roots}");
        }
    }
    println!("NAMESPACE_RECHECK_FIXED_POINT|4096 bounded graph/root cases");
}

#[test]
fn actual_resolver_binding_facts_drive_same_provider_recheck() {
    use atto_compiler::static_import_graph::{PackageId, Origin, ExportView, Scope as ImportScope, Tier};
    use atto_compiler::import_v2::Kind;
    let package=PackageId::new("@foo/bar/baz","1.0.0",ABI_A).unwrap();
    let mut view=ExportView::new(Origin::External(package.clone()));
    for (name,kind,public) in [("n",Kind::Namespace,true),("n.A",Kind::Class,true),
        ("n.B",Kind::Class,true),("n.Private",Kind::Class,false)] {
        view.add(name,name,kind,public).unwrap();
    }
    let scope=|name:&str|{
        let mut s=ImportScope::new();
        s.package(package.clone(),Some("p")).unwrap();
        s.bind_verified("Item",Tier::Explicit,view.lookup(name).unwrap()).unwrap();
        s
    };
    let a=scope("n.A");
    let b=scope("n.B");
    let x=a.incremental_nominal_binding_digest(&["Item","p.n.A"],&view,ABI_A).unwrap();
    assert_eq!(x,a.incremental_nominal_binding_digest(&["p.n.A","Item"],&view,ABI_A).unwrap());
    let y=b.incremental_nominal_binding_digest(&["Item","p.n.A"],&view,ABI_A).unwrap();
    assert_ne!(x,y);
    assert_ne!(x,a.incremental_nominal_binding_digest(&["Item","p.n.A"],&view,ABI_B).unwrap());
    for names in [vec![],vec!["Item","Item"],vec!["Item","p.n.Private"],vec!["p.n.Missing"]] {
        assert!(a.incremental_nominal_binding_digest(&names,&view,ABI_A).is_err());
    }
    let provider=bound("provider.atto","fnc f():int{return 1;}",ABI_A,vec![],Some(ABI_A));
    let consumer=|digest:&str|bound("consumer.atto","fnc g():int{return 2;}",ABI_A,
        vec![provider.id().clone()],Some(digest));
    let before=vec![provider.clone(),consumer(&x)];
    let after=vec![provider.clone(),consumer(&y)];
    let p=plan(&before,&after).unwrap();
    assert!(p.reparse.is_empty());
    assert_eq!(p.recheck,[consumer(&y).id().clone()].into_iter().collect());
    assert!(plan(&after,&after).unwrap().recheck.is_empty());
    let mut changed_kind=ExportView::new(Origin::External(package));
    changed_kind.add("n","n",Kind::Namespace,true).unwrap();
    changed_kind.add("n.A","n.A",Kind::Enum,true).unwrap();
    let mut s=ImportScope::new();
    s.bind_verified("Item",Tier::Explicit,changed_kind.lookup("n.A").unwrap()).unwrap();
    let enum_id=s.incremental_nominal_binding_digest(&["Item"],&changed_kind,ABI_A).unwrap();
    assert_ne!(enum_id,a.incremental_nominal_binding_digest(&["Item"],&view,ABI_A).unwrap());
}
