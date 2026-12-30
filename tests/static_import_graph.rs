//! Host-side static binding graph tests; not external-package guest evidence.
use atto_compiler::{import_v2::{parse_mixed, Kind}, lexer::lex,
    static_import_graph::{ExportView, Origin, PackageId, Scope, Target, Tier}};

fn id(name: &str) -> PackageId { PackageId::new(name, "1.0.0", &"a".repeat(64)).unwrap() }
fn builtin() -> Target {
    Target { origin: Origin::Builtin("std.http".into()), declaration: "http".into(), kind: Kind::Namespace }
}
fn external(name: &str) -> Origin { Origin::External(id(name)) }
fn graph() -> ExportView {
    let mut g = ExportView::new(external("@foo/bar/baz"));
    for (name, kind) in [("C", Kind::Class), ("D", Kind::Class), ("f", Kind::Fnc),
        ("g", Kind::Fnc), ("m", Kind::Module), ("n", Kind::Module), ("z", Kind::Namespace)] {
        g.add(name, name, kind, true).unwrap();
    }
    g.add("secret", "secret", Kind::Namespace, false).unwrap();
    g.add("secret.f", "secret.f", Kind::Fnc, true).unwrap();
    g.add("z.hidden", "z.hidden", Kind::Fnc, false).unwrap();
    g.add("z.open", "z.open", Kind::Fnc, true).unwrap();
    g.add("C.not_namespace", "C.not_namespace", Kind::Fnc, true).unwrap();
    g
}
fn mixed(src: &str) -> atto_compiler::import_v2::MixedImport {
    parse_mixed(&lex(src).unwrap(), 1).unwrap().0
}

#[test]
fn suffixes_preserve_authenticated_identity() {
    let p = id("@atto-lang/network/http");
    assert_eq!(p.suffixes(), ["http", "network.http", "atto_lang.network.http"]);
    let mut s = Scope::new();
    s.package(p.clone(), None).unwrap();
    for name in ["http.get", "network.http.get", "atto_lang.network.http.get"] {
        let r = s.resolve(name).unwrap();
        assert_eq!(r.target.origin, Origin::External(p.clone()));
        assert_eq!(r.remainder, "get");
    }
}
#[test]
fn same_project_collisions_are_lazy_and_order_independent() {
    for names in [["@atto-lang/network/http", "@acme/network/http"],
                  ["@acme/network/http", "@atto-lang/network/http"]] {
        let mut s = Scope::new();
        for name in names { s.package(id(name), None).unwrap(); }
        for name in ["http.get", "network.http.get", "http.nonexistent"] {
            assert_eq!(s.resolve(name).unwrap_err().code, "E_AMBIGUOUS");
        }
        assert_eq!(s.resolve("atto_lang.network.http.get").unwrap().target.origin, external("@atto-lang/network/http"));
        assert_eq!(s.resolve("acme.network.http.get").unwrap().target.origin, external("@acme/network/http"));
    }
}
#[test]
fn different_projects_disambiguate_intermediate_suffix() {
    let mut s = Scope::new();
    s.package(id("@a/network/http"), None).unwrap();
    s.package(id("@b/cloud/http"), None).unwrap();
    assert_eq!(s.resolve("http.get").unwrap_err().code, "E_AMBIGUOUS");
    assert_eq!(s.resolve("network.http.get").unwrap().target.origin, external("@a/network/http"));
    assert_eq!(s.resolve("cloud.http.get").unwrap().target.origin, external("@b/cloud/http"));
}
#[test]
fn normalization_and_version_do_not_merge_identities() {
    for other in [id("@atto_lang/network/http"),
        PackageId::new("@atto-lang/network/http", "2.0.0", &"b".repeat(64)).unwrap()] {
        let mut s = Scope::new();
        s.package(id("@atto-lang/network/http"), None).unwrap();
        s.package(other, None).unwrap();
        assert_eq!(s.resolve("atto_lang.network.http.get").unwrap_err().code, "E_AMBIGUOUS");
    }
}
#[test]
fn explicit_aliases_replace_suffixes_and_do_not_grant_builtin_identity() {
    let mut s = Scope::new();
    s.bind_verified("std.http", Tier::Implicit, builtin()).unwrap();
    s.package(id("@vendor/network/http"), Some("std.http")).unwrap();
    assert_eq!(s.resolve("std.http.get").unwrap().target.origin, external("@vendor/network/http"));
    assert_eq!(s.resolve("http.get").unwrap_err().code, "E_UNBOUND");
    assert_eq!(s.resolve("vendor.network.http.get").unwrap_err().code, "E_UNBOUND");
    s.bind_verified("official_http", Tier::Explicit, builtin()).unwrap();
    assert_eq!(s.resolve("official_http.get").unwrap().target.origin, builtin().origin);
    assert_eq!(s.package(id("@a/b/c"), Some("std.http")).unwrap_err().code, "E_DUPLICATE");
}
#[test]
fn tiers_do_not_fall_back_to_implicit_builtins() {
    let mut s = Scope::new();
    s.bind_verified("http", Tier::Implicit, builtin()).unwrap();
    s.bind_verified("std.http", Tier::Implicit, builtin()).unwrap();
    s.package(id("@a/network/http"), None).unwrap();
    assert_eq!(s.resolve("http.absent").unwrap().target.origin, external("@a/network/http"));
    assert_eq!(s.resolve("std.http.get").unwrap().target.origin, builtin().origin);
    s.bind_verified("http", Tier::Deliberate, builtin()).unwrap();
    assert_eq!(s.resolve("http.absent").unwrap_err().code, "E_AMBIGUOUS");
}
#[test]
fn explicit_non_namespace_blocks_lower_tiers_and_overlapping_prefix() {
    let mut s = Scope::new();
    s.bind_verified("http", Tier::Implicit, builtin()).unwrap();
    let f = Target { origin: Origin::Local("entry".into()), declaration: "http".into(), kind: Kind::Fnc };
    s.bind_verified("http", Tier::Explicit, f).unwrap();
    assert_eq!(s.resolve("http.get").unwrap_err().code, "E_IMPORT_KIND");
    assert_eq!(s.package(id("@a/b/c"), Some("http.child")).unwrap_err().code, "E_DUPLICATE");
}
#[test]
fn overlapping_namespace_prefixes_are_not_longest_match() {
    let mut s = Scope::new();
    s.package(id("@a/b/c"), Some("vendor")).unwrap();
    s.package(id("@d/e/f"), Some("vendor.child")).unwrap();
    assert_eq!(s.resolve("vendor.child.get").unwrap_err().code, "E_AMBIGUOUS");
}
#[test]
fn typed_selection_uses_parser_and_checks_export_identity() {
    let g = graph();
    let mut s = Scope::new();
    let m = mixed("import class [C, D as Data], fnc [f as fetch, g], module (m, n), namespace (z) from pkg '@foo/bar/baz';");
    s.bind_mixed(&g, &m).unwrap();
    for (local, remote, kind) in [("C","C",Kind::Class), ("Data","D",Kind::Class),
        ("fetch","f",Kind::Fnc), ("g","g",Kind::Fnc), ("m","m",Kind::Module),
        ("n","n",Kind::Module), ("z","z",Kind::Namespace)] {
        let t = s.resolve(local).unwrap().target;
        assert_eq!((t.declaration.as_str(), t.kind), (remote, kind));
        assert_eq!(t.origin, external("@foo/bar/baz"));
    }
    assert_eq!(s.resolve("D").unwrap_err().code, "E_UNBOUND");
}
#[test]
fn typed_list_failure_is_atomic_for_wrong_kind_private_missing_and_duplicate() {
    for (src, code) in [
        ("import class [C], fnc [D] from pkg '@foo/bar/baz';","E_IMPORT_KIND"),
        ("import class [C], fnc [secret.f] from pkg '@foo/bar/baz';","E_PRIVATE"),
        ("import class [C], fnc [z.hidden] from pkg '@foo/bar/baz';","E_PRIVATE"),
        ("import class [C], fnc [z.absent] from pkg '@foo/bar/baz';","E_UNBOUND"),
        ("import class [C], fnc [C.not_namespace] from pkg '@foo/bar/baz';","E_IMPORT_KIND"),
    ] {
        let mut s = Scope::new();
        assert_eq!(s.bind_mixed(&graph(), &mixed(src)).unwrap_err().code, code);
        assert_eq!(s.resolve("C").unwrap_err().code, "E_UNBOUND");
    }
    let mut s = Scope::new();
    s.bind_verified("fetch", Tier::Explicit, builtin()).unwrap();
    let m = mixed("import class [C], fnc [f as fetch] from pkg '@foo/bar/baz';");
    assert_eq!(s.bind_mixed(&graph(), &m).unwrap_err().code, "E_DUPLICATE");
    assert_eq!(s.resolve("C").unwrap_err().code, "E_UNBOUND");
}
#[test]
fn as_same_name_is_still_explicit_and_namespace_alias_is_not_value() {
    let mut s = Scope::new();
    s.package(id("@a/b/z"), None).unwrap();
    let m = mixed("import namespace [z as z] from pkg '@foo/bar/baz';");
    assert!(m.selectors[0].explicit_alias);
    s.bind_mixed(&graph(), &m).unwrap();
    let z = s.resolve("z").unwrap().target;
    assert_eq!(z.origin, external("@foo/bar/baz"));
    s.namespace_alias("alias", z.clone()).unwrap();
    assert_eq!(s.resolve("alias").unwrap().target, z);
    s.namespace_alias("chain", s.resolve("alias").unwrap().target).unwrap();
    assert_eq!(s.resolve("chain").unwrap().target, z);
    assert_eq!(s.namespace_alias("bad", graph().lookup("f").unwrap()).unwrap_err().code, "E_IMPORT_KIND");
}
#[test]
fn malformed_registry_and_binding_paths_fail_closed() {
    for name in ["@a/b","@a/b/c/d","@a//c","@a/../c","@a/b/c\\d","@a/b/c?x","https://example.test"] {
        assert_eq!(PackageId::new(name,"1.0.0",&"a".repeat(64)).unwrap_err().code,"E_IMPORT_PATH");
    }
    let mut s = Scope::new();
    for alias in ["", "a..b", "a/b", "class", "__atto_internal", "a.b.c.d.e.f.g.h.i"] {
        assert_eq!(s.package(id("@a/b/c"),Some(alias)).unwrap_err().code,"E_IMPORT_PATH");
    }
    assert!(s.resolve("c").is_err());
}
#[test]
fn capacity_is_atomic_across_automatic_suffixes() {
    let mut s = Scope::new();
    for i in 0..255 {
        s.package(id("@a/b/c"), Some(&format!("p{i}"))).unwrap();
    }
    assert_eq!(s.package(id("@a/b/c"), None).unwrap_err().code, "E_SOURCE_LIMIT");
    assert_eq!(s.resolve("c").unwrap_err().code, "E_UNBOUND");
    assert!(s.resolve("p254").is_ok());
}

#[test]
fn mismatched_export_view_cannot_supply_another_package_or_builtin() {
    let mut s = Scope::new();
    for src in [
        "import class [C] from pkg '@other/bar/baz';",
        "import class [C] from core.num;",
        "import class [C] from './lib.atto';",
        "import class [C] from pkg '@foo/bar/baz/subpath';",
    ] {
        assert_eq!(s.bind_mixed(&graph(), &mixed(src)).unwrap_err().code, "E_IMPORT_PATH");
        assert_eq!(s.resolve("C").unwrap_err().code, "E_UNBOUND");
    }
}

#[test]
fn missing_members_do_not_fall_back_and_interior_visibility_is_checked() {
    let mut s = Scope::new();
    s.package(id("@foo/bar/baz"), Some("p")).unwrap();
    let g = graph();
    assert_eq!(s.resolve_export("p.z.open", &g).unwrap().declaration, "z.open");
    assert_eq!(s.resolve_export("p.z.hidden", &g).unwrap_err().code, "E_PRIVATE");
    assert_eq!(s.resolve_export("p.z.absent", &g).unwrap_err().code, "E_UNBOUND");
    let other = ExportView::new(Origin::Builtin("std.http".into()));
    assert_eq!(s.resolve_export("p.z.open", &other).unwrap_err().code, "E_IMPORT_PATH");
}
#[test]
fn namespace_constant_forward_chains_and_interior_aliases_are_atomic() {
    let mut s = Scope::new();
    s.package(id("@foo/bar/baz"), Some("p")).unwrap();
    let g = graph();
    s.namespace_aliases(&[("first", "second"), ("second", "p.z")], &[&g]).unwrap();
    assert_eq!(s.resolve("first").unwrap().target.declaration, "z");
    assert_eq!(s.resolve_export("first.open", &g).unwrap().declaration, "z.open");
    assert_eq!(s.resolve_export("first.hidden", &g).unwrap_err().code, "E_PRIVATE");
    assert_eq!(s.namespace_aliases(&[("ok", "p"), ("bad", "p.z.hidden")], &[&g]).unwrap_err().code, "E_PRIVATE");
    assert_eq!(s.resolve("ok").unwrap_err().code, "E_UNBOUND");
    assert_eq!(s.namespace_aliases(&[("bad", "p.f")], &[&g]).unwrap_err().code, "E_IMPORT_KIND");
}
#[test]
fn pending_aliases_cannot_break_cycles_by_falling_back_to_deliberate_names() {
    let mut s = Scope::new();
    s.package(id("@a/network/http"), None).unwrap();
    assert_eq!(s.namespace_aliases(&[("http", "alias"), ("alias", "http")], &[]).unwrap_err().code, "E_IMPORT_CYCLE");
    assert_eq!(s.resolve("alias").unwrap_err().code, "E_UNBOUND");
    assert_eq!(s.resolve("http").unwrap().target.origin, external("@a/network/http"));
    assert_eq!(s.namespace_aliases(&[("x", "x")], &[]).unwrap_err().code, "E_IMPORT_CYCLE");
    assert_eq!(s.namespace_aliases(&[("x", "missing")], &[]).unwrap_err().code, "E_UNBOUND");
}

#[test]
fn all_alias_cycles_reject_before_any_export_lookup_and_publish_nothing() {
    for declarations in [
        vec![("z", "a"), ("a", "b"), ("b", "c"), ("c", "a"), ("missing", "unbound")],
        vec![("missing", "unbound"), ("c", "a"), ("b", "c"), ("a", "b"), ("z", "a")],
        vec![("a", "b.child"), ("b", "c"), ("c", "a")],
    ] {
        let mut scope = Scope::new();
        let d = scope.namespace_aliases(&declarations, &[]).unwrap_err();
        assert_eq!(d.code, "E_IMPORT_CYCLE");
        assert!(d.to_string().contains("a -> b -> c -> a"), "{d}");
        assert_eq!(scope.resolve("a").unwrap_err().code, "E_UNBOUND");
        assert_eq!(scope.resolve("z").unwrap_err().code, "E_UNBOUND");
    }
}

#[test]
fn long_alias_chains_are_bounded_and_nonrecursive() {
    let mut scope = Scope::new();
    scope.package(id("@a/b/c"), Some("root")).unwrap();
    let names: Vec<_> = (0..255).map(|i| format!("alias{i}")).collect();
    let aliases: Vec<_> = names.iter().enumerate().map(|(i,n)| {
        (n.as_str(), names.get(i+1).map_or("root", String::as_str))
    }).collect();
    scope.namespace_aliases(&aliases, &[]).unwrap();
    assert_eq!(scope.resolve("alias0").unwrap().target.origin, external("@a/b/c"));
    assert_eq!(scope.namespace_aliases(&[("extra", "root")], &[]).unwrap_err().code, "E_SOURCE_LIMIT");
    assert_eq!(scope.resolve("extra").unwrap_err().code, "E_UNBOUND");
}

#[test]
fn exact_binding_rechecks_kind_visibility_and_canonical_identity() {
    let g=graph();
    for (decl,kind,code) in [
        ("z.hidden",Kind::Fnc,"E_PRIVATE"),
        ("secret.f",Kind::Fnc,"E_PRIVATE"),
        ("C",Kind::Fnc,"E_IMPORT_KIND"),
        ("missing",Kind::Class,"E_UNBOUND"),
        ("",Kind::Class,"E_IMPORT_KIND"),
    ] {
        let mut s=Scope::new();
        s.bind_verified("forged",Tier::Explicit,Target{
            origin:external("@foo/bar/baz"),declaration:decl.into(),kind
        }).unwrap();
        assert_eq!(s.resolve_export("forged",&g).unwrap_err().code,code);
    }
    let mut s=Scope::new();
    s.bind_mixed(&g,&mixed("import class [C as Alias] from pkg '@foo/bar/baz';")).unwrap();
    assert_eq!(s.resolve_export("Alias",&g).unwrap(),g.lookup("C").unwrap());
    let mut changed=ExportView::new(external("@foo/bar/baz"));
    changed.add("C","C",Kind::Class,false).unwrap();
    assert_eq!(s.resolve_export("Alias",&changed).unwrap_err().code,"E_PRIVATE");
}

#[test]
fn nominal_identity_preserves_aliases_and_distinguishes_authenticated_locks() {
    let a=id("@foo/bar/baz");
    let b=PackageId::new("@foo/bar/baz","1.0.0",&"b".repeat(64)).unwrap();
    let c=PackageId::new("@other/bar/baz","1.0.0",&"a".repeat(64)).unwrap();
    let mut scope=Scope::new();
    let mut identities=Vec::new();
    for (alias,pkg) in [("a",a),("b",b),("c",c)] {
        let mut view=ExportView::new(Origin::External(pkg.clone()));
        for (name,kind) in [("n",Kind::Namespace),("n.Item",Kind::Class),
            ("n.State",Kind::Enum),("n.Worker",Kind::Actor),
            ("n.Alias",Kind::Type),("n.f",Kind::Fnc)] {
            view.add(name,name,kind,true).unwrap();
        }
        scope.package(pkg,Some(alias)).unwrap();
        let item=scope.resolve_nominal(&format!("{alias}.n.Item"),&view).unwrap();
        scope.bind_verified(&format!("{alias}_item"),Tier::Explicit,
            view.lookup("n.Item").unwrap()).unwrap();
        assert_eq!(item,scope.resolve_nominal(&format!("{alias}_item"),&view).unwrap());
        assert_ne!(item,scope.resolve_nominal(&format!("{alias}.n.State"),&view).unwrap());
        assert_ne!(item,scope.resolve_nominal(&format!("{alias}.n.Worker"),&view).unwrap());
        for name in ["n.Alias","n.f","n"] {
            assert_eq!(scope.resolve_nominal(&format!("{alias}.{name}"),&view).unwrap_err().code,"E_IMPORT_KIND");
        }
        identities.push(item);
    }
    assert_ne!(identities[0],identities[1]);
    assert_ne!(identities[0],identities[2]);
}

#[test]
fn incremental_decl_id_from_resolved_nominal_alias_and_exact_lock() {
    use atto_compiler::incremental_declaration_id::DeclId;
    let mut scope=Scope::new();
    let mut identities=Vec::new();
    for (i,(name,version,digest)) in [
        ("@foo/bar/baz","1.0.0","a"),("@foo/bar/baz","1.0.0","b"),
        ("@foo/bar/baz","2.0.0","a"),("@other/bar/baz","1.0.0","a")
    ].into_iter().enumerate() {
        let digest=digest.repeat(64);
        let package=PackageId::new(name,version,&digest).unwrap();
        let mut view=ExportView::new(Origin::External(package.clone()));
        for (path,kind) in [("n",Kind::Namespace),("n.inner",Kind::Namespace),
            ("n.inner.Item",Kind::Class),("n.inner.Worker",Kind::Actor)] {
            view.add(path,path,kind,true).unwrap();
        }
        let root=format!("p{i}");let alias=format!("item{i}");
        scope.package(package,Some(&root)).unwrap();
        scope.bind_verified(&alias,Tier::Explicit,view.lookup("n.inner.Item").unwrap()).unwrap();
        let actual=scope.resolve_incremental_nominal_decl_id(&format!("{root}.n.inner.Item"),&view).unwrap();
        assert_eq!(actual,scope.resolve_incremental_nominal_decl_id(&alias,&view).unwrap());
        let instance=format!("package:{name}@{version}#{digest}");
        let expected=DeclId{package_instance:&instance,scope_kind:"namespace",scope:"n.inner",
            enclosing:&[],kind:"type",name:"Item",overload:&[]}.canonical().unwrap();
        assert_eq!(actual,expected);
        assert_ne!(actual,scope.resolve_incremental_nominal_decl_id(&format!("{root}.n.inner.Worker"),&view).unwrap());
        identities.push(actual);
    }
    assert_eq!(identities.iter().collect::<std::collections::HashSet<_>>().len(),4);
}

#[test]
fn incremental_decl_id_requires_canonical_named_namespace_facts() {
    let pkg=id("@foo/bar/baz");
    let mut scope=Scope::new();
    scope.package(pkg.clone(),Some("p")).unwrap();
    let mut view=ExportView::new(Origin::External(pkg));
    for (export,decl,kind,public) in [
        ("n","n",Kind::Namespace,true),("n.Item","n.Item",Kind::Class,true),
        ("n.Hidden","n.Hidden",Kind::Class,false),("n.fn","n.fn",Kind::Fnc,true),
        ("Root","Root",Kind::Class,true),("modx","modx",Kind::Module,true),
        ("modx.Item","modx.Item",Kind::Class,true),("n.Other","n.Missing",Kind::Class,true),
        ("remap","n",Kind::Namespace,true),("remap.Item","remap.Item",Kind::Class,true)
    ] { view.add(export,decl,kind,public).unwrap(); }
    assert!(scope.resolve_incremental_nominal_decl_id("p.n.Item",&view).is_ok());
    for name in ["p.n.Hidden","p.n.fn","p.Root","p.modx.Item","p.n.Other","p.remap.Item"] {
        assert!(scope.resolve_incremental_nominal_decl_id(name,&view).is_err(),"{name}");
    }
    let wrong=ExportView::new(Origin::External(id("@other/bar/baz")));
    assert!(scope.resolve_incremental_nominal_decl_id("p.n.Item",&wrong).is_err());
}

#[test]
fn incremental_decl_id_rechecks_canonical_alias_after_view_revision() {
    let pkg=id("@foo/bar/baz");
    let mut scope=Scope::new();
    scope.package(pkg.clone(),Some("p")).unwrap();
    let make_view=|public: bool, prefix: Kind, canonical: Kind| {
        let mut v=ExportView::new(Origin::External(pkg.clone()));
        v.add("n","n",prefix,true).unwrap();
        v.add("n.Item","n.Item",canonical,public).unwrap();
        v.add("n.Alias","n.Item",Kind::Class,true).unwrap();
        v
    };
    let good=make_view(true,Kind::Namespace,Kind::Class);
    let canonical=scope.resolve_incremental_nominal_decl_id("p.n.Item",&good).unwrap();
    assert_eq!(canonical,scope.resolve_incremental_nominal_decl_id("p.n.Alias",&good).unwrap());
    scope.bind_verified("item",Tier::Explicit,good.lookup("n.Item").unwrap()).unwrap();
    assert_eq!(canonical,scope.resolve_incremental_nominal_decl_id("item",&good).unwrap());
    for changed in [
        make_view(false,Kind::Namespace,Kind::Class),
        make_view(true,Kind::Module,Kind::Class),
        make_view(true,Kind::Namespace,Kind::Actor),
    ] {
        assert!(scope.resolve_incremental_nominal_decl_id("p.n.Alias",&changed).is_err());
        assert!(scope.resolve_incremental_nominal_decl_id("item",&changed).is_err());
    }
    assert_eq!(canonical,scope.resolve_incremental_nominal_decl_id("p.n.Item",&good).unwrap());
}

#[test]
fn flat_modules_and_wildcards_respect_exact_package_and_visibility() {
    let mut g = ExportView::new(external("org.baz.bar"));
    for (path, kind, visible) in [
        ("bar.foo", Kind::Module, true), ("bar.foo.open", Kind::Fnc, true),
        ("bar.foo.hidden", Kind::Fnc, false), ("bar.foo.other", Kind::Module, true),
        ("bar.foo.other.f", Kind::Fnc, true), ("secret", Kind::Module, false),
        ("secret.f", Kind::Fnc, true),
    ] {
        if kind == Kind::Module { g.add_flat_module(path, visible).unwrap(); }
        else { g.add(path, path, kind, visible).unwrap(); }
    }
    let mut scope = Scope::new();
    for src in [
        "import module bar.foo as direct from pkg org.baz.bar;",
        "import * as allpkg from pkg:zed 'org.baz.bar';",
        "import bar.foo.* as api from pkg org.baz.bar;",
    ] { scope.bind_mixed(&g, &mixed(src)).unwrap(); }
    let target = scope.resolve_export("direct.open", &g).unwrap();
    assert_eq!(scope.resolve_export("allpkg.bar.foo.open", &g).unwrap(), target);
    assert_eq!(scope.resolve_export("api.open", &g).unwrap(), target);
    assert_eq!(scope.resolve_export("api.hidden", &g).unwrap_err().code, "E_PRIVATE");
    assert_eq!(scope.resolve_export("allpkg.secret.f", &g).unwrap_err().code, "E_PRIVATE");
    assert!(scope.resolve_export("api.other.f", &g).is_err());
    assert!(scope.resolve("open").is_err());
    assert!(scope.bind_mixed(&g, &mixed("import * as spoof from pkg '@org.baz.bar';")).is_err());
}

#[test]
fn source_domains_are_distinct_and_never_fetched() {
    use atto_compiler::import_v2::{Source, is_mixed};
    for src in [
        "import networking.* as net from www 'https://xyz.z';",
        "import namespace db from path './libs/db';",
        "import db from pkg org.foo.bar;",
    ] { assert!(is_mixed(&lex(src).unwrap(), 1)); }
    assert!(matches!(mixed("import db from path './libs/db';").source, Source::PackageRoot(_)));
    assert!(matches!(mixed("import networking.* as net from www 'https://xyz.z';").source, Source::Web(_)));
    for src in [
        "import * from pkg org.foo.bar;", "import * as x from './foo.atto';",
        "import impl A.* as x from pkg org.foo.bar;",
        "import db from pkg 'org..bad';", "import db from pkg 'org.foo/bar';",
        "import db from path './a/../b';", "import db from www 'http://xyz.z';",
        "import db from www 'https://user@xyz.z';", "import db from pkg:unknown org.foo.bar;",
    ] { assert!(parse_mixed(&lex(src).unwrap(), 1).is_err(), "{src}"); }
}

mod named {
    use super::*;
    use atto_compiler::named_impl::*;

    fn exports(pkg: &str, names: &[(&str, Kind)]) -> ExportView {
        let mut view = ExportView::new(external(pkg));
        for &(name, kind) in names { view.add(name, name, kind, true).unwrap(); }
        view
    }

    fn contract() -> Contract {
        Contract { signature: [1;32], effects: [2;32], ownership: [3;32],
            invocation: [4;32], capabilities: [5;32], isolation: [6;32] }
    }

    fn candidate(view: &ExportView, name: &str) -> Candidate {
        Candidate { implementation: view.lookup(name).unwrap(), contract: contract(),
            code: Specialization { abi: [1;32], artifact: [2;32], proof: [3;32], symbol: name.into() } }
    }

    fn activate(s: &LexicalScope, name: &str) -> LexicalScope {
        let t = lex(&format!("use impl {name};")).unwrap();
        s.activate(&t[..t.len()-1]).unwrap()
    }

    #[test]
    fn sibling_blocks_inheritance_ambiguity_and_exact_specialization() {
        let model = exports("org.foo.model", &[("Serialize", Kind::Trait), ("Customer", Kind::Struct), ("DefaultSerializer", Kind::Impl)]);
        let json = exports("org.foo.json", &[("JsonSerializer", Kind::Impl)]);
        let xml = exports("org.foo.xml", &[("XmlSerializer", Kind::Impl)]);
        let views = [&model, &json, &xml];
        let goal = Obligation { trait_id: model.lookup("Serialize").unwrap(), receiver: model.lookup("Customer").unwrap(), arguments: vec![] };
        let j = candidate(&json, "JsonSerializer");
        let x = candidate(&xml, "XmlSerializer");
        let default = candidate(&model, "DefaultSerializer");
        let policy = Policy::Extensible(vec![j.implementation.clone(), x.implementation.clone()]);
        let mut reg = Registry::new(goal.clone(), contract(), policy.clone(), &views).unwrap();
        reg.register_checked(&goal, default.clone(), true, &views).unwrap();
        assert_eq!(reg.register_checked(&goal, default.clone(), true, &views).unwrap_err().code, "E_IMPL_COHERENCE");
        reg.register_checked(&goal, j.clone(), false, &views).unwrap();
        reg.register_checked(&goal, x.clone(), false, &views).unwrap();
        let mut scope = LexicalScope::default();
        scope.import(&mixed("import * as pkgjson from pkg org.foo.json;"), &json).unwrap();
        assert!(scope.select(&reg, Some("JsonSerializer")).is_err());
        scope.import(&mixed("import impl JsonSerializer as J from pkg org.foo.json;"), &json).unwrap();
        scope.import(&mixed("import (impls XmlSerializer) from pkg org.foo.xml;"), &xml).unwrap();
        assert_eq!(scope.select(&reg, None).unwrap().selected(), &default.implementation);
        let a = activate(&scope, "J");
        let src = "block { use impl J; let json = customer.serialize();
                        block { let inherited = customer.serialize(); } }
                   block { use impl XmlSerializer; let xml = customer.serialize(); }
                   init { use impl J; let override_result = customer.serialize() using impl XmlSerializer; }
                   let plain = customer.serialize();";
        let plan = scope.plan_calls(&lex(src).unwrap(), |_, receiver, method| {
            assert_eq!((receiver, method), ("customer", "serialize"));
            Ok(&reg)
        }).unwrap();
        assert_eq!(plan.iter().map(|s| s.evidence.selected().declaration.as_str()).collect::<Vec<_>>(),
                   ["JsonSerializer", "JsonSerializer", "XmlSerializer", "XmlSerializer", "DefaultSerializer"]);
        for bad in [
            "block { use impl J; block { use impl XmlSerializer; let v = customer.serialize(); } }",
            "block { use impl J; let v = customer.serialize() using impl Missing; }",
            "block { use impl J;", "block { init {} }", "{ use impl J; }", "use impl J; }",
        ] {
            assert!(scope.plan_calls(&lex(bad).unwrap(), |_,_,_| Ok(&reg)).is_err(), "{bad}");
        }
        let b = activate(&scope, "XmlSerializer");
        let first = a.select(&reg, None).unwrap();
        assert_eq!(first.direct_symbol(&j.code).unwrap(), "JsonSerializer");
        assert_eq!(b.select(&reg, None).unwrap().selected(), &x.implementation);
        assert_eq!(scope.select(&reg, None).unwrap().selected(), &default.implementation);
        let ab = activate(&a, "XmlSerializer");
        let ba = activate(&b, "J");
        for nested in [&ab, &ba] {
            assert_eq!(nested.select(&reg, None).unwrap_err().code, "E_AMBIGUOUS");
            assert!(nested.select(&reg, Some("missing")).is_err());
        }
        let explicit = ab.select(&reg, Some("J")).unwrap();
        assert_eq!(explicit, ba.select(&reg, Some("J")).unwrap());
        assert!(explicit.same_instance(&first));
        assert_ne!(explicit, first); // candidate-set invalidation
        let mut stale = j.code.clone();
        stale.abi[0] ^= 1;
        assert_eq!(first.direct_symbol(&stale).unwrap_err().code, "E_IMPL_ABI");
        let mut generic = goal.clone();
        generic.arguments.push(goal.receiver.clone());
        assert_eq!(reg.register_checked(&generic, j.clone(), false, &views).unwrap_err().code, "E_IMPL_ID");
        for (p, code) in [(Policy::CanonicalOnly, "E_IMPL_PROTECTED"), (Policy::Extensible(vec![]), "E_IMPL_AUTHORITY")] {
            let mut r = Registry::new(goal.clone(), contract(), p, &views).unwrap();
            assert_eq!(r.register_checked(&goal, j.clone(), false, &views).unwrap_err().code, code);
        }
        for i in 0..6 {
            let mut bad = j.clone();
            let c = &mut bad.contract;
            [&mut c.signature, &mut c.effects, &mut c.ownership, &mut c.invocation, &mut c.capabilities, &mut c.isolation][i][0] ^= 1;
            let mut r = Registry::new(goal.clone(), contract(), policy.clone(), &views).unwrap();
            r.register_checked(&goal, default.clone(), true, &views).unwrap();
            r.register_checked(&goal, bad, false, &views).unwrap();
            assert_eq!(a.select(&r, None).unwrap_err().code, "E_IMPL_CONTRACT");
        }
    }

    #[test]
    fn private_impl_import_is_atomic_and_malformed_activation_is_rejected() {
        let mut view = exports("org.foo.json", &[("JsonSerializer", Kind::Impl)]);
        view.add("Hidden", "Hidden", Kind::Impl, false).unwrap();
        let mut s = LexicalScope::default();
        let m = mixed("import impls JsonSerializer, Hidden from pkg org.foo.json;");
        assert_eq!(s.import(&m, &view).unwrap_err().code, "E_PRIVATE");
        for src in ["use impl JsonSerializer;", "use impl Hidden;", "use impl;", "use impl J; use impl X;"] {
            let t = lex(src).unwrap();
            assert!(s.activate(&t[..t.len()-1]).is_err());
        }
    }
}

#[test]
fn dotted_declarations_lower_only_exact_visible_calls() {
    use atto_compiler::module_lower::lower_with_manifest;
    for (open, close) in [("{", "}"), ("as", "end")] {
        let decl = format!("define module com.example.database {open} pub fnc read(): int {{ return 42; }} fnc hidden(): int {{ return 0; }} {close}");
        let program = |call: &str| lex(&format!("{decl} pub fnc main(): int {{ return {call}(); }}")).unwrap();
        let lowered = lower_with_manifest(program("com.example.database.read")).unwrap();
        assert_eq!(lowered.modules[0].name, "com.example.database");
        assert_eq!(lowered.modules.len(), 1);
        assert_eq!(lowered.tokens.iter().filter(|t| matches!(&t.tok, atto_compiler::lexer::Tok::Ident(n) if n.contains("com.example.database") && n.ends_with("_read"))).count(), 2);
        assert_eq!(lower_with_manifest(program("com.example.database.hidden")).err().unwrap().code, "E_PRIVATE");
        assert!(lower_with_manifest(program("com.example.read")).is_err());
        assert!(lower_with_manifest(lex(&format!("{decl} {decl}")).unwrap()).is_err());
    }
    for bad in ["define module a..b {}", "define module a.b { define module c {} }", "define module a.b { end", "define module a.b.c.d.e.f.g.h.i {}"] {
        assert!(lower_with_manifest(lex(bad).unwrap()).is_err(), "{bad}");
    }
}

#[test]
fn hierarchical_modules_cannot_bypass_private_parent_or_change_file_linker() {
    let mut g = ExportView::new(external("org.foo.bar"));
    g.add("internal", "internal", Kind::Namespace, false).unwrap();
    g.add("internal.modx", "internal.modx", Kind::Module, true).unwrap();
    g.add("internal.modx.f", "internal.modx.f", Kind::Fnc, true).unwrap();
    assert_eq!(g.lookup("internal.modx").unwrap_err().code, "E_PRIVATE");
    assert_eq!(g.lookup("internal.modx.f").unwrap_err().code, "E_PRIVATE");
    let file = lex("import * as helpers from './helpers.atto';").unwrap();
    assert!(!atto_compiler::import_v2::is_mixed(&file, 1));
}

#[test]
fn import_kind_grammar_is_shared_by_groups_trees_and_singletons() {
    for (one, many) in [
        ("class", "classes"), ("struct", "structs"), ("trait", "traits"),
        ("interface", "interfaces"), ("actor", "actors"), ("impl", "impls"),
        ("fnc", "fncs"), ("module", "modules"), ("const", "consts"),
        ("namespace", "namespaces"), ("type", "types"), ("enum", "enums"),
    ] {
        let a = mixed(&format!("import ({many} Example) from pkg '@foo.bar.baz';"));
        let b = mixed(&format!("import {one} Example from pkg:zed '@foo.bar.baz';"));
        assert_eq!(a, b);
        let tree = lex(&format!("import alpha.{{{many} Example}};")).unwrap();
        assert_eq!(atto_compiler::import_tree::parse(&tree, 1).unwrap().0[0].kind, Some(a.selectors[0].kind));
    }
    let parsed = mixed("import (interface parser), (traits f, a, z), (impl f as f_impl), (actor x) from pkg org.foo.bar;");
    assert_eq!(parsed.selectors.len(), 6);
    let clash = lex("import (trait f), (impl f) from pkg org.foo.bar;").unwrap();
    assert_eq!(parse_mixed(&clash, 1).unwrap_err().code, "E_DUPLICATE");
}

#[test]
fn malformed_package_names_and_lookalike_hosts_do_not_enter_resolution() {
    for value in ["@", "@foo", "@.foo", "@foo.", "@foo..bar", "@foo.b%ar", "@foo.-bar",
                  "org.foo../bar", "@foo.bar/baz", "org.foo.$ENV", "org.foo@bar", "org..bar"] {
        let src = format!("import module parser from pkg '{value}';");
        assert!(parse_mixed(&lex(&src).unwrap(), 1).is_err(), "{src}");
    }
    for host in ["user@xyz.z", "xyz.z%40example.org", ".example.org", "a..z", "xyz.z#other", "xyz.z:bad"] {
        let src = format!("import networking.* as net from www 'https://{host}';");
        assert!(parse_mixed(&lex(&src).unwrap(), 1).is_err(), "{src}");
    }
}
