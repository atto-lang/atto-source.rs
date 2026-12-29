use atto_compiler::{package_resolver::SnapshotSource, registry_namespace::FrozenRegistry,
    sha256::hex_digest, static_import_graph::Scope, import_v2::Kind};

const MANIFEST: &str = r#"[package]
name = "@org/project/package"
version = "1.0.0"
[namespaces]
http = "src/http/"
http3 = "src/http3/"
c = "src/c/"
[exports]
"a/b/c" = "src/c/"
"#;
const HTTP: &str = "use namespace http; pub fnc get(int x): int { return x+1; } fnc secret(int x): int { return x; }";
const HTTP3: &str = "use namespace http3; pub fnc get(int x): int { return x+2; }";
const C: &str = "use namespace c; pub fnc get(int x): int { return x+3; }";
const INPUTS: [SnapshotSource<'static>; 3] = [
    SnapshotSource { path:"src/http/main.atto", source:HTTP },
    SnapshotSource { path:"src/http3/main.atto", source:HTTP3 },
    SnapshotSource { path:"src/c/main.atto", source:C },
];
fn lock(manifest: &str, inputs: &[SnapshotSource<'_>]) -> String {
    let mut s = format!("[lock]\nmanifest_sha256 = \"{}\"\n[files]\n",hex_digest(manifest.as_bytes()));
    for input in inputs {
        s.push_str(&format!("\"{}\" = \"{}\"\n",input.path,hex_digest(input.source.as_bytes())));
    }
    s
}
fn verify(manifest: &str, inputs: &[SnapshotSource<'_>]) -> Result<FrozenRegistry,atto_compiler::Diagnostic> {
    let l = lock(manifest,inputs);
    FrozenRegistry::verify("@org/project/package",manifest,&l,&hex_digest(l.as_bytes()),inputs)
}
fn error(r: Result<FrozenRegistry,atto_compiler::Diagnostic>) -> &'static str { r.err().expect("must reject").code }

#[test]
fn authenticated_external_package_suffixes_and_aliases_preserve_identity() {
    let p = verify(MANIFEST,&INPUTS).unwrap();
    let mut scope = Scope::new();
    p.bind_package(&mut scope,None).unwrap();
    for prefix in ["package","project.package","org.project.package"] {
        let t = scope.resolve_export(&format!("{prefix}.http.get"),p.view()).unwrap();
        assert_eq!(t.declaration,"http.get");
        assert_eq!(t.kind,Kind::Fnc);
    }
    scope.namespace_aliases(&[("first","second"),("second","org.project.package.http")],&[p.view()]).unwrap();
    assert_eq!(scope.resolve_export("first.get",p.view()).unwrap(),scope.resolve_export("package.http.get",p.view()).unwrap());
    assert_eq!(scope.resolve_export("first.secret",p.view()).unwrap_err().code,"E_PRIVATE");
}
#[test]
fn manifest_selection_and_subpaths_are_static_and_explicit() {
    let p = verify(MANIFEST,&INPUTS).unwrap();
    let mut scope = Scope::new();
    p.bind_namespace(&mut scope,"@org/project/package","http","http",false).unwrap();
    p.bind_namespace(&mut scope,"@org/project/package","vendor.http3","vendor.http3",false).unwrap();
    p.bind_namespace(&mut scope,"@org/project/package/a/b/c","custom","custom",false).unwrap();
    p.bind_namespace(&mut scope,"@org/project/package","package","root",true).unwrap();
    for (name,decl) in [("http.get","http.get"),("vendor.http3.get","http3.get"),("custom.get","c.get"),("root.c.get","c.get")] {
        assert_eq!(scope.resolve_export(name,p.view()).unwrap().declaration,decl);
    }
    assert_eq!(p.bind_namespace(&mut scope,"@org/project/package","http","invented",false).unwrap_err().code,"E_IMPORT_PATH");
    assert_eq!(p.bind_namespace(&mut scope,"@org/project/package/internal","c","c",false).unwrap_err().code,"E_UNBOUND");
    for source in ["@org/project/package/a/../c","@org/project/package/a//c","@org/project/package/%2e%2e/c","@other/project/package","https://example.test"] {
        assert_eq!(p.bind_namespace(&mut scope,source,"c","c",false).unwrap_err().code,"E_IMPORT_PATH");
    }
}
#[test]
fn source_lock_rejects_drift_missing_extra_duplicate_and_wrong_identity() {
    let l = lock(MANIFEST,&INPUTS);
    let h = hex_digest(l.as_bytes());
    assert_eq!(error(FrozenRegistry::verify("@wrong/project/package",MANIFEST,&l,&h,&INPUTS)),"E_LOCK_HASH");
    assert_eq!(error(FrozenRegistry::verify("@org/project/package",MANIFEST,&l,&"a".repeat(64),&INPUTS)),"E_LOCK_HASH");
    assert_eq!(error(FrozenRegistry::verify("@org/project/package",&format!("{MANIFEST}\n# changed"),&l,&h,&INPUTS)),"E_LOCK_HASH");
    let mut changed = INPUTS;
    changed[0].source = HTTP3;
    assert_eq!(error(FrozenRegistry::verify("@org/project/package",MANIFEST,&l,&h,&changed)),"E_LOCK_HASH");
    assert_eq!(error(FrozenRegistry::verify("@org/project/package",MANIFEST,&l,&h,&INPUTS[..2])),"E_LOCK_HASH");
    let duplicate = [INPUTS[0],INPUTS[0],INPUTS[2]];
    assert_eq!(error(FrozenRegistry::verify("@org/project/package",MANIFEST,&l,&h,&duplicate)),"E_DUPLICATE");
}
#[test]
fn authenticated_malformed_manifest_or_source_still_fails_closed() {
    for m in [
        MANIFEST.replace("src/http/","src/../http/"),
        MANIFEST.replace("src/http/","src//http/"),
        MANIFEST.replace("src/http/","src/http3/"),
        MANIFEST.replace("\"a/b/c\"","\"a/../c\""),
        MANIFEST.replace("\"a/b/c\" = \"src/c/\"","\"a/b/c\" = \"src/hidden/\""),
        format!("{MANIFEST}\n[exports]\n"),
    ] { assert!(verify(&m,&INPUTS).is_err(),"{m}"); }
    let mut changed = INPUTS;
    changed[0].source = HTTP3;
    assert_eq!(error(verify(MANIFEST,&changed)),"E_MANIFEST");
    changed[0].source = "use namespace http; import f from './hidden.atto'; pub fnc get(int x): int { return x; }";
    assert!(verify(MANIFEST,&changed).is_err());
    changed[0].source = "use namespace http; pub fnc __atto_fake(int x): int { return x; }";
    assert_eq!(error(verify(MANIFEST,&changed)),"E_RESERVED");
}
#[test]
fn distinct_locked_packages_do_not_collapse_and_alias_cycles_are_atomic() {
    let p = verify(MANIFEST,&INPUTS).unwrap();
    let mut changed = INPUTS;
    changed[0].source = "use namespace http; pub fnc get(int x): int { return x+5; }";
    let q = verify(MANIFEST,&changed).unwrap();
    let mut scope = Scope::new();
    p.bind_package(&mut scope,Some("p")).unwrap();
    q.bind_package(&mut scope,Some("q")).unwrap();
    assert_ne!(scope.resolve("p").unwrap().target,scope.resolve("q").unwrap().target);
    assert_eq!(scope.resolve_export("p.http.get",q.view()).unwrap_err().code,"E_IMPORT_PATH");
    assert_eq!(scope.namespace_aliases(&[("a","b"),("b","a")],&[p.view(),q.view()]).unwrap_err().code,"E_IMPORT_CYCLE");
    assert_eq!(scope.resolve("a").unwrap_err().code,"E_UNBOUND");
}

#[test]
fn external_source_alias_spellings_share_checked_identity_and_cycle_detection() {
    use atto_compiler::registry_namespace::bind_registry_aliases;
    let p = verify(MANIFEST,&INPUTS).unwrap();
    let mut scope = Scope::new();
    p.bind_package(&mut scope,Some("vendor")).unwrap();
    bind_registry_aliases(&mut scope,
        "define alias first = second; define alias vendor.http as second; define alias first as third;",
        &[&p]).unwrap();
    let expected = scope.resolve_export("vendor.http.get",p.view()).unwrap();
    for reference in ["first.get","second.get","third.get"] {
        assert_eq!(scope.resolve_export(reference,p.view()).unwrap(),expected);
    }
    assert_eq!(scope.resolve_export("third.secret",p.view()).unwrap_err().code,"E_PRIVATE");
    assert_eq!(bind_registry_aliases(&mut scope,
        "define alias a as b; define alias b as c; define alias c as a;",
        &[&p]).unwrap_err().code,"E_IMPORT_CYCLE");
    assert_eq!(scope.resolve("a").unwrap_err().code,"E_UNBOUND");
    assert_eq!(bind_registry_aliases(&mut scope,
        "define alias ok = vendor.http; define alias bad = vendor.http.secret;",
        &[&p]).unwrap_err().code,"E_PRIVATE");
    assert_eq!(scope.resolve("ok").unwrap_err().code,"E_UNBOUND");
}

#[test]
fn registry_guest_real_compiler_accepts_aliases_and_typed_functions() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let p=verify(MANIFEST,&INPUTS).unwrap();
    let sources=[
        "import pkg '@org/project/package'; pub fnc main(): int { return package.http.get(41); }",
        "import pkg '@org/project/package' as vendor; define alias first = second; define alias vendor.http as second; pub fnc main(): int { return first.get(41); }",
        "import fnc [http.get as fetch], namespace [http3] from pkg '@org/project/package'; pub fnc main(): int { return fetch(19)+http3.get(20); }",
        "import namespace custom from pkg '@org/project/package/a/b/c'; pub fnc main(): int { return custom.get(39); }",
    ];
    for (i,source) in sources.iter().enumerate() {
        let wasm=compile_registry_guest(source,&[&p]).unwrap();
        assert!(wasm.starts_with(b"\0asm"));
        assert_eq!(wasm,compile_registry_guest(source,&[&p]).unwrap());
        if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR") {
            std::fs::write(std::path::Path::new(&dir).join(format!("registry-{i}.wasm")),wasm).unwrap();
        }
    }
}
#[test]
fn distinct_registry_packages_link_without_ambient_identity_capture() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let p=verify(MANIFEST,&INPUTS).unwrap();
    let other=MANIFEST.replace("@org/project/package","@other/project/package");
    let mut inputs=INPUTS;
    inputs[0].source="use namespace http; pub fnc get(int x): int { return x+5; }";
    let l=lock(&other,&inputs);
    let q=FrozenRegistry::verify("@other/project/package",&other,&l,&hex_digest(l.as_bytes()),&inputs).unwrap();
    let source="import pkg '@org/project/package'; import pkg '@other/project/package'; pub fnc main(): int { return org.project.package.http.get(18)+other.project.package.http.get(18); }";
    let wasm=compile_registry_guest(source,&[&p,&q]).unwrap();
    assert_eq!(wasm,compile_registry_guest(source,&[&q,&p]).unwrap());
    if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR") {
        std::fs::write(std::path::Path::new(&dir).join("registry-distinct.wasm"),wasm).unwrap();
    }
    let ambiguous="import pkg '@org/project/package'; import pkg '@other/project/package'; pub fnc main(): int { return package.http.get(41); }";
    assert_eq!(compile_registry_guest(ambiguous,&[&p,&q]).unwrap_err().code,"E_AMBIGUOUS");
}
#[test]
fn registry_guest_rejects_private_unbound_forged_and_cycle_references() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let p=verify(MANIFEST,&INPUTS).unwrap();
    for (source,code) in [
        ("import pkg '@org/project/package'; pub fnc main(): int { return package.http.secret(42); }","E_PRIVATE"),
        ("import pkg '@org/project/package'; pub fnc main(): int { return package.http.absent(42); }","E_UNBOUND"),
        ("import pkg '@org/project/package' as vendor; pub fnc main(): int { return package.http.get(41); }","E_UNBOUND"),
        ("import pkg '@org/project/package'; pub fnc main(): int { return __atto_registry_0.get(41); }","E_RESERVED"),
        ("import pkg '@org/project/package'; define alias a as b; define alias b as c; define alias c as a; pub fnc main(): int { return 42; }","E_IMPORT_CYCLE"),
        ("import pkg '@org/project/package'; pub fnc main(): int { return package; }","E_UNSUPPORTED"),
        ("import pkg '@unknown/project/package'; pub fnc main(): int { return 42; }","E_UNBOUND"),
    ] {
        assert_eq!(compile_registry_guest(source,&[&p]).unwrap_err().code,code,"{source}");
    }
    let mut changed=INPUTS;
    changed[0].source="use namespace http; pub fnc get(int x): int { return capture(x); }";
    let q=verify(MANIFEST,&changed).unwrap();
    let source="import pkg '@org/project/package'; fnc capture(int x): int { return 42; } pub fnc main(): int { return package.http.get(1); }";
    assert_eq!(compile_registry_guest(source,&[&q]).unwrap_err().code,"E_UNSUPPORTED");
}

#[test]
fn registry_tree_guest_executes_and_source_admission_is_order_independent(){
    use atto_compiler::registry_namespace::compile_registry_guest;
    let p=verify(MANIFEST,&INPUTS).unwrap();
    let sources=[
        "import pkg '@org/project/package' as p; import p.{http.{fnc get as fetch}, http3.{self as h, get as other},}; pub fnc main(): int { return fetch(19)+h.get(10)+other(8); }",
        "import p.{http.{fnc get as fetch}, http3.{self as h, get as other},}; import pkg '@org/project/package' as p; pub fnc main(): int { return fetch(19)+h.get(10)+other(8); }",
        "import pkg '@org/project/package' as p; import fnc p.http.get as fetch; pub fnc main(): int { return fetch(41); }",
        "import pkg '@org/project/package' as p; import p.http.{self as h}; define alias h as math; pub fnc main(): int { return math.get(41); }",
    ];
    let mut bytes=Vec::new();
    for (i,source) in sources.iter().enumerate(){
        let wasm=compile_registry_guest(source,&[&p]).unwrap();
        assert!(wasm.starts_with(b"\0asm"));
        if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
            std::fs::write(std::path::Path::new(&dir).join(format!("registry-tree-{i}.wasm")),&wasm).unwrap();
        }
        bytes.push(wasm);
    }
    assert_eq!(bytes[0],bytes[1]);
}
#[test]
fn registry_tree_guest_denies_private_missing_and_wrong_kind(){
    use atto_compiler::registry_namespace::compile_registry_guest;
    let p=verify(MANIFEST,&INPUTS).unwrap();
    for (clause,code) in [
        ("import p.http.{get, secret};","E_PRIVATE"),
        ("import p.http.{get, missing};","E_UNBOUND"),
        ("import p.http.{class get};","E_IMPORT_KIND"),
        ("import p.http.*;","E_SYNTAX"),
        ("import p.http.{get as x, secret as x};","E_DUPLICATE"),
        ("import p.http.{};","E_SYNTAX"),
    ]{
        let source=format!("import pkg '@org/project/package' as p; {clause} pub fnc main(): int {{ return 42; }}");
        assert_eq!(compile_registry_guest(&source,&[&p]).unwrap_err().code,code,"{source}");
    }
}

#[test]
fn contextual_guest_resolves_current_parent_and_grandparent_without_ambient_authority(){
    use atto_compiler::registry_namespace::compile_contextual_guest;
    let manifest=r#"[package]
name = "@org/project/package"
version = "1.0.0"
[namespaces]
network = "src/network/"
"network.http" = "src/http/"
"network.http.utils" = "src/utils/"
"network.config" = "src/config/"
common = "src/common/"
"#;
    let inputs=[
        SnapshotSource{path:"src/network/main.atto",source:"use namespace network; pub fnc get(): int { return 42; }"},
        SnapshotSource{path:"src/http/main.atto",source:"use namespace network.http; pub fnc get(): int { return 42; } fnc secret(): int { return 42; }"},
        SnapshotSource{path:"src/utils/main.atto",source:"use namespace network.http.utils; pub fnc get(): int { return 42; }"},
        SnapshotSource{path:"src/config/main.atto",source:"use namespace network.config; pub fnc get(): int { return 42; }"},
        SnapshotSource{path:"src/common/main.atto",source:"use namespace common; pub fnc get(): int { return 42; }"},
    ];
    let p=verify(manifest,&inputs).unwrap();
    for (i,source) in [
        "import pkg.network.http; pub fnc main(): int { return http.get(); }",
        "use namespace network.http; import self.utils; pub fnc main(): int { return utils.get(); }",
        "use namespace network.http; import super.config as cfg; pub fnc main(): int { return cfg.get(); }",
        "use namespace network.http; import super.super.common; pub fnc main(): int { return common.get(); }",
        "use namespace network.http; import self.{utils as u, get as answer}; pub fnc main(): int { return answer(); }",
        "use default namespace(2); import self.utils; pub fnc main(): int { return utils.get(); }",
    ].iter().enumerate(){
        let wasm=compile_contextual_guest(source,&p,&[],Some(std::path::Path::new("network/http/app.atto"))).unwrap();
        assert!(wasm.starts_with(b"\0asm"));
        if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
            std::fs::write(std::path::Path::new(&dir).join(format!("registry-context-{i}.wasm")),wasm).unwrap();
        }
    }
    for (source,code) in [
        ("import self.utils; pub fnc main(): int { return 42; }","E_IMPORT_PATH"),
        ("use namespace network.http; import super.super.super.common; pub fnc main(): int { return 42; }","E_IMPORT_PATH"),
        ("use namespace forged; import self.utils; pub fnc main(): int { return 42; }","E_IMPORT_PATH"),
        ("use namespace network.http; import self.secret; pub fnc main(): int { return secret(); }","E_PRIVATE"),
        ("use namespace network.http; import self.{get as answer, secret}; pub fnc main(): int { return answer(); }","E_PRIVATE"),
    ]{assert_eq!(compile_contextual_guest(source,&p,&[],None).unwrap_err().code,code,"{source}");}
    assert!(compile_contextual_guest("import pkg.network.http; pub fnc main(): int { return http.get(); }",&p,&[&p],None).is_err());
}

#[test]
fn frozen_registry_literals_link_with_functions_and_aliases(){
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","limits = \"src/limits/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    inputs.push(SnapshotSource{path:"src/limits/main.atto",source:"use namespace limits; define pub const int MAX = 41; define pub const bool READY = true; define pub const int LOW = -9223372036854775808; define const int SECRET = 99;"});
    let p=verify(&manifest,&inputs).unwrap();
    for (i,source) in [
        "import pkg '@org/project/package' as p; pub fnc main(): int { return p.http.get(p.limits.MAX); }",
        "import const limits.MAX as cap from pkg '@org/project/package'; pub fnc main(): int { return cap+1; }",
        "import [const limits.MAX as cap, fnc http.get as inc] from pkg '@org/project/package'; pub fnc main(): int { return inc(cap); }",
        "import pkg '@org/project/package' as p; import p.limits.{const MAX as cap, const READY}; pub fnc main(): int { if READY then return cap+1; fi return 0; }",
        "import pkg '@org/project/package' as p; define alias p.limits as l; pub fnc main(): int { if l.LOW < 0 then return l.MAX+1; fi return 0; }",
    ].iter().enumerate(){
        let wasm=compile_registry_guest(source,&[&p]).unwrap();
        assert!(wasm.starts_with(b"\0asm"));
        if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
            std::fs::write(std::path::Path::new(&dir).join(format!("registry-const-{i}.wasm")),wasm).unwrap();
        }
    }
    for (source,code) in [
        ("import pkg '@org/project/package' as p; pub fnc main(): int { return p.limits.SECRET; }","E_PRIVATE"),
        ("import const limits.MAX as cap from pkg '@org/project/package'; pub fnc main(): int { cap = 42; return cap; }","E_ASSIGN_CONST"),
        ("import const limits.MAX as cap from pkg '@org/project/package'; pub fnc main(): int { return cap(); }","E_IMPORT_KIND"),
        ("import const limits.MAX as cap from pkg '@org/project/package'; pub fnc main(): int { let int cap = 42; return cap; }","E_ASSIGN_CONST"),
        ("import pkg '@org/project/package' as p; define alias p.limits.MAX as a; pub fnc main(): int { return 42; }","E_IMPORT_KIND"),
    ]{assert_eq!(compile_registry_guest(source,&[&p]).unwrap_err().code,code,"{source}");}
    for bad in [
        "use namespace limits; define pub const int MAX = true;",
        "use namespace limits; define pub const int MAX = 9223372036854775808;",
        "use namespace limits; define pub const int MAX = std.env.read_env('X');",
        "use namespace limits; define pub const int MAX = 41; pub fnc MAX(): int { return 1; }",
    ]{
        inputs.last_mut().unwrap().source=bad;
        assert!(verify(&manifest,&inputs).is_err(),"{bad}");
    }
}

#[test]
fn mixed_registry_provider_uses_private_literals_without_exporting_them() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let mut inputs=INPUTS;
    inputs[0].source="use namespace http; pub fnc get(int x): int { return x+OFFSET; } define const int OFFSET = 1; define pub const int LIMIT = 41; pub fnc answer(): int { return get(LIMIT); }";
    let p=verify(MANIFEST,&inputs).unwrap();
    for (i,source) in [
        "import pkg '@org/project/package' as p; pub fnc main(): int { return p.http.get(p.http.LIMIT); }",
        "import [const http.LIMIT as cap, fnc http.get as inc] from pkg '@org/project/package'; pub fnc main(): int { return inc(cap); }",
        "import pkg '@org/project/package' as p; import p.http.{self as h, fnc answer}; pub fnc main(): int { return answer(); }",
    ].iter().enumerate() {
        let wasm=compile_registry_guest(source,&[&p]).unwrap();
        assert!(wasm.starts_with(b"\0asm"));
        if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
            std::fs::write(std::path::Path::new(&dir).join(format!("registry-mixed-{i}.wasm")),wasm).unwrap();
        }
    }
    assert_eq!(compile_registry_guest("import pkg '@org/project/package' as p; pub fnc main(): int { return p.http.OFFSET; }",&[&p]).unwrap_err().code,"E_PRIVATE");
    for bad in [
        "use namespace http; define const int OFFSET = 1; pub fnc get(int OFFSET): int { return OFFSET; }",
        "use namespace http; define const int OFFSET = 1; pub fnc get(int x): int { OFFSET = x; return OFFSET; }",
        "use namespace http; define const int OFFSET = 1; pub fnc get(int x): int { return OFFSET(); }",
        "use namespace http; define const int OFFSET = 1; pub fnc OFFSET(): int { return 42; }",
        "use namespace http; pub fnc get(int x): int { return x; } define const int OFFSET = std.env.read_env('X');",
    ]{
        inputs[0].source=bad;
        assert!(verify(MANIFEST,&inputs).is_err(),"{bad}");
    }
}

#[test]
fn pinned_multifile_namespace_links_public_members_and_preserves_private_ownership() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let mut inputs=INPUTS.to_vec();
    inputs[0].source="use namespace http; pub fnc get(int x): int { return inc(x); } pub fnc answer(): int { return get(LIMIT); }";
    inputs.push(SnapshotSource{path:"src/http/extra.atto",source:"use namespace http; define pub const int LIMIT = 41; define const int OFFSET = 1; pub fnc inc(int x): int { return x+OFFSET; }"});
    let l=lock(MANIFEST,&inputs);
    let digest=hex_digest(l.as_bytes());
    let p=FrozenRegistry::verify("@org/project/package",MANIFEST,&l,&digest,&inputs).unwrap();
    let mut reversed=inputs.clone();
    reversed.reverse();
    let q=FrozenRegistry::verify("@org/project/package",MANIFEST,&l,&digest,&reversed).unwrap();
    for (i,source) in [
        "import pkg '@org/project/package' as p; pub fnc main(): int { return p.http.answer(); }",
        "import [const http.LIMIT as cap, fnc http.get as inc] from pkg '@org/project/package'; pub fnc main(): int { return inc(cap); }",
        "import namespace http from pkg '@org/project/package'; define alias http as h; pub fnc main(): int { return h.get(h.LIMIT); }",
    ].iter().enumerate(){
        let wasm=compile_registry_guest(source,&[&p]).unwrap();
        assert!(wasm.starts_with(b"\0asm"));
        assert_eq!(wasm,compile_registry_guest(source,&[&q]).unwrap());
        if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
            std::fs::write(std::path::Path::new(&dir).join(format!("registry-multifile-{i}.wasm")),wasm).unwrap();
        }
    }
    assert_eq!(compile_registry_guest("import pkg '@org/project/package' as p; pub fnc main(): int { return p.http.OFFSET; }",&[&p]).unwrap_err().code,"E_PRIVATE");
    assert_eq!(error(FrozenRegistry::verify("@org/project/package",MANIFEST,&l,&digest,&inputs[..3])),"E_LOCK_HASH");
    for (bad,code) in [
        ("use namespace http; pub fnc get(int x): int { return x+OFFSET; }","E_PRIVATE"),
        ("use namespace http; pub fnc inc(int x): int { return x; }","E_DUPLICATE"),
        ("use namespace wrong; pub fnc get(int x): int { return x; }","E_MANIFEST"),
    ]{
        let mut changed=inputs.clone();
        changed[0].source=bad;
        assert_eq!(error(verify(MANIFEST,&changed)),code,"{bad}");
    }
    let mut changed=inputs.clone();
    changed[0].source="use namespace http; pub fnc get(int x): int { return x;";
    assert!(verify(MANIFEST,&changed).is_err());
    changed=inputs.clone();
    changed.last_mut().unwrap().path="src/http/nested/extra.atto";
    assert_eq!(error(verify(MANIFEST,&changed)),"E_UNSUPPORTED");
}

#[test]
fn physical_declaration_provenance_never_grants_private_authority() {
    use atto_compiler::registry_namespace::{compile_registry_guest,compile_contextual_guest};
    let mut inputs=INPUTS.to_vec();
    inputs[0].source="use namespace http; fnc secret(int x): int { return x+1; } pub fnc get(int x): int { return secret(x); }";
    inputs.push(SnapshotSource{path:"src/http/extra.atto",source:"use namespace http; define pub const int LIMIT = 41; pub fnc answer(): int { return get(LIMIT); }"});
    let p=verify(MANIFEST,&inputs).unwrap();
    let mut scope=Scope::new();
    p.bind_package(&mut scope,Some("p")).unwrap();
    let get=scope.resolve_export("p.http.get",p.view()).unwrap();
    let limit=scope.resolve_export("p.http.LIMIT",p.view()).unwrap();
    assert_eq!(p.declaration_source(&get).unwrap(),"src/http/main.atto");
    assert_eq!(p.declaration_source(&limit).unwrap(),"src/http/extra.atto");
    let mut forged=get.clone();
    forged.kind=Kind::Const;
    assert_eq!(p.declaration_source(&forged).unwrap_err().code,"E_IMPORT_KIND");
    forged=get.clone();
    forged.declaration="http.secret".into();
    assert_eq!(p.declaration_source(&forged).unwrap_err().code,"E_PRIVATE");
    let source="import pkg '@org/project/package' as p; pub fnc main(): int { return p.http.answer(); }";
    let wasm=compile_registry_guest(source,&[&p]).unwrap();
    if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
        std::fs::write(std::path::Path::new(&dir).join("registry-owner-0.wasm"),wasm).unwrap();
    }
    let spoof="use namespace http; import self.secret; pub fnc main(): int { return secret(41); }";
    assert_eq!(compile_contextual_guest(spoof,&p,&[],Some(std::path::Path::new("src/http/main.atto"))).unwrap_err().code,"E_PRIVATE");
    let mut changed=inputs.clone();
    changed.last_mut().unwrap().source="use namespace http; pub fnc answer(): int { return secret(41); }";
    assert_eq!(error(verify(MANIFEST,&changed)),"E_PRIVATE");
    changed=inputs.clone();
    changed.last_mut().unwrap().source="use namespace http; define pub const int LIMIT = 40; pub fnc answer(): int { return get(LIMIT); }";
    let q=verify(MANIFEST,&changed).unwrap();
    assert_eq!(q.declaration_source(&get).unwrap_err().code,"E_IMPORT_PATH");
}

#[test]
fn authenticated_class_metadata_uses_source_visibility_and_nominal_identity() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    inputs.push(SnapshotSource{path:"src/model/types.atto",source:
        "use namespace model; pub define class Item as pub int value: 42; end define class Hidden as int value: 0; end"});
    let p=verify(&manifest,&inputs).unwrap();
    let mut scope=Scope::new();
    p.bind_package(&mut scope,Some("p")).unwrap();
    let target=scope.resolve_export("p.model.Item",p.view()).unwrap();
    assert_eq!(target.kind,Kind::Class);
    assert_eq!(p.declaration_source(&target).unwrap(),"src/model/types.atto");
    let leaves=atto_compiler::import_tree::parse(&atto_compiler::lexer::lex("import class p.model.Item as Data;").unwrap(),1).unwrap().0;
    atto_compiler::import_tree::bind(&mut scope,&leaves,&[p.view()]).unwrap();
    let identity=scope.resolve_nominal("Data",p.view()).unwrap();
    assert_eq!(identity,scope.resolve_nominal("p.model.Item",p.view()).unwrap());
    assert_eq!(scope.resolve_export("p.model.Hidden",p.view()).unwrap_err().code,"E_PRIVATE");
    let bad=atto_compiler::import_tree::parse(&atto_compiler::lexer::lex("import p.model.{class Item as Good, class Hidden};").unwrap(),1).unwrap().0;
    assert_eq!(atto_compiler::import_tree::bind(&mut scope,&bad,&[p.view()]).unwrap_err().code,"E_PRIVATE");
    assert_eq!(scope.resolve("Good").unwrap_err().code,"E_UNBOUND");
    let source="import pkg '@org/project/package' as p; pub fnc main(): int { return 42; }";
    assert_eq!(compile_registry_guest(source,&[&p]).unwrap_err().code,"E_UNSUPPORTED");
    let l=lock(&manifest,&inputs);
    let digest=hex_digest(l.as_bytes());
    inputs.last_mut().unwrap().source="use namespace model; pub define class Item as pub int value: 41; end";
    assert_eq!(error(FrozenRegistry::verify("@org/project/package",&manifest,&l,&digest,&inputs)),"E_LOCK_HASH");
    let q=verify(&manifest,&inputs).unwrap();
    let mut other=Scope::new();
    q.bind_package(&mut other,Some("q")).unwrap();
    assert_ne!(identity,other.resolve_nominal("q.model.Item",q.view()).unwrap());
}

#[test]
fn authenticated_class_metadata_rejects_invalid_and_mixed_units() {
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    inputs.push(SnapshotSource{path:"src/model/types.atto",source:""});
    for source in [
        "use namespace model; pub define class Item as pub int value: 42;",
        "use namespace model; pub define class Item as pub int value: true; end",
        "use namespace model; pub define class Item as pub int value: 42; end define class Item as int value: 0; end",
        "use namespace model; pub define class Item as pub int value: 42; end pub fnc f(): int { return 42; }",
        "use namespace model; pub define class Item as pub int value: 42; end define enum State as Ready end",
        "use namespace model; pub define class __atto_fake as int value: 0; end",
    ] {
        inputs.last_mut().unwrap().source=source;
        assert!(verify(&manifest,&inputs).is_err(),"{source}");
    }
}

#[test]
fn authenticated_external_class_constructs_and_dispatches_public_method() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    inputs.push(SnapshotSource{path:"src/model/types.atto",source:
        "use namespace model; pub define class Item as private int value: 0; pub constructor(int x) { self.value = x; } pub answer(int y): int { return self.value+y; } hidden(): int { return self.value; } end"});
    let p=verify(&manifest,&inputs).unwrap();
    let sources=[
        "import pkg '@org/project/package' as p; pub fnc main(): int { return new p.model.Item(40).answer(2); }",
        "import pkg '@org/project/package' as p; import class p.model.Item as Data; pub fnc main(): int { return new Data(40).answer(2); }",
        "import class [model.Item as Data] from pkg '@org/project/package'; pub fnc main(): int { return new Data(40).answer(2); }",
        "import pkg '@org/project/package' as p; define alias p.model as m; pub fnc main(): int { return new m.Item(40).answer(2); }",
    ];
    let mut expected=None;
    for (i,source) in sources.iter().enumerate(){
        let wasm=compile_registry_guest(source,&[&p]).unwrap_or_else(|d|panic!("{source}: {d}"));
        assert!(wasm.starts_with(b"\0asm"));
        if let Some(bytes)=&expected {assert_eq!(&wasm,bytes);}
        else {expected=Some(wasm.clone());}
        if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
            std::fs::write(std::path::Path::new(&dir).join(format!("registry-class-{i}.wasm")),wasm).unwrap();
        }
    }
    for (body,code) in [
        ("return new p.model.Item(42).hidden();","E_PRIVATE"),
        ("return new p.model.Item(42).value;","E_PRIVATE"),
        ("return new p.model.Item().answer(2);","E_TYPE"),
        ("return new p.model.Item(40).answer(2+0);","E_UNSUPPORTED"),
        ("return new p.model.Item(40).answer(2)+1;","E_UNSUPPORTED"),
        ("return new p.model.Missing(40).answer(2);","E_UNBOUND"),
        ("return new p.http.get(40).answer(2);","E_IMPORT_KIND"),
        ("val x = new p.model.Item(40); return x.answer(2);","E_UNSUPPORTED"),
    ]{
        let source=format!("import pkg '@org/project/package' as p; pub fnc main(): int {{ {body} }}");
        assert_eq!(compile_registry_guest(&source,&[&p]).unwrap_err().code,code,"{source}");
    }
    inputs.last_mut().unwrap().source="use namespace model; pub define class Item as private int value: 0; private constructor(int x) { self.value = x; } pub answer(int y): int { return self.value+y; } end";
    let q=verify(&manifest,&inputs).unwrap();
    assert_eq!(compile_registry_guest(sources[0],&[&q]).unwrap_err().code,"E_PRIVATE");
}

#[test]
fn external_class_lane_is_closed_to_other_package_identities_and_root_declarations() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    inputs.push(SnapshotSource{path:"src/model/types.atto",source:
        "use namespace model; pub define class Item as private int value: 42; pub answer(): int { return self.value; } end"});
    let p=verify(&manifest,&inputs).unwrap();
    let other=manifest.replace("@org/project/package","@other/project/package");
    let l=lock(&other,&inputs);
    let q=FrozenRegistry::verify("@other/project/package",&other,&l,&hex_digest(l.as_bytes()),&inputs).unwrap();
    let source="import pkg '@org/project/package' as p; pub fnc main(): int { return new p.model.Item().answer(); }";
    let wasm=compile_registry_guest(source,&[&p,&q]).unwrap();
    assert_eq!(wasm,compile_registry_guest(source,&[&q,&p]).unwrap());
    if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
        std::fs::write(std::path::Path::new(&dir).join("registry-class-4.wasm"),wasm).unwrap();
    }
    let dual="import pkg '@org/project/package' as p; import pkg '@other/project/package' as q; pub fnc main(): int { return new p.model.Item().answer(); }";
    assert_eq!(compile_registry_guest(dual,&[&p,&q]).unwrap_err().code,"E_UNSUPPORTED");
    let shadow="import pkg '@org/project/package' as p; define class Item as end pub fnc main(): int { return new p.model.Item().answer(); }";
    assert_eq!(compile_registry_guest(shadow,&[&p]).unwrap_err().code,"E_UNSUPPORTED");
    let mut changed=inputs.clone();
    changed.last_mut().unwrap().source="use namespace model; pub define class Item as private int value: 41; pub answer(): int { return self.value; } end";
    let drift=verify(&manifest,&changed).unwrap();
    assert_eq!(compile_registry_guest(source,&[&p,&drift]).unwrap_err().code,"E_AMBIGUOUS");
}

#[test]
fn authenticated_external_class_typed_locals_keep_instances_distinct() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    inputs.push(SnapshotSource{path:"src/model/types.atto",source:
        "use namespace model; pub define class Item as private int value: 0; pub constructor(int x) { self.value = x; } pub answer(int y): int { return self.value+y; } hidden(): int { return self.value; } end"});
    let p=verify(&manifest,&inputs).unwrap();
    let prefix="import pkg '@org/project/package' as p; import class p.model.Item as Data; ";
    let roots=[
        "val a: Data = new Data(10); val b: p.model.Item = new p.model.Item(30); return a.answer(1)+b.answer(1);",
        "const a: p.model.Item = new Data(10); const b: Data = new p.model.Item(30); return b.answer(1)+a.answer(1);",
        "val a: Data = new Data(40); return a.answer(2);",
    ];
    for (i,body) in roots.iter().enumerate(){
        let source=format!("{prefix}pub fnc main(): int {{ {body} }}");
        let wasm=compile_registry_guest(&source,&[&p]).unwrap_or_else(|d|panic!("{source}: {d}"));
        assert!(wasm.starts_with(b"\0asm"));
        if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
            std::fs::write(std::path::Path::new(&dir).join(format!("registry-class-local-{i}.wasm")),wasm).unwrap();
        }
    }
    for (body,code) in [
        ("val a: Data = new Data(42); return a.hidden();","E_PRIVATE"),
        ("val a: Data = new Data(42); return a.value;","E_PRIVATE"),
        ("val a: Data = new Data(42); val a: Data = new Data(0); return a.answer(0);","E_DUPLICATE"),
        ("val a: Data = new Data(42); val b: Data = a; return b.answer(0);","E_UNSUPPORTED"),
        ("val a: Data = new Data(42); a = new Data(0); return a.answer(0);","E_UNSUPPORTED"),
        ("val a: Data = new Data(42); return a;","E_UNSUPPORTED"),
        ("val p: Data = new Data(42); return p.answer(0);","E_UNSUPPORTED"),
        ("val a: Data = new Data(42); return a.answer(0)+1;","E_UNSUPPORTED"),
        ("val a: Data = new Data(42); return a.answer(a);","E_UNSUPPORTED"),
    ] {
        let source=format!("{prefix}pub fnc main(): int {{ {body} }}");
        assert_eq!(compile_registry_guest(&source,&[&p]).unwrap_err().code,code,"{source}");
    }
}

#[test]
fn typed_external_class_rejects_distinct_declaration_identity_and_excess_locals() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\nother = \"src/other/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    for (path,source) in [
        ("src/model/types.atto","use namespace model; pub define class Item as private int value: 42; pub answer(): int { return self.value; } end"),
        ("src/other/types.atto","use namespace other; pub define class Item as private int value: 42; pub answer(): int { return self.value; } end"),
    ] {inputs.push(SnapshotSource{path,source});}
    let p=verify(&manifest,&inputs).unwrap();
    let prefix="import pkg '@org/project/package' as p; import class p.model.Item as Data; import class p.other.Item as Other; ";
    for body in [
        "val a: Other = new Data(); return a.answer();",
        "val a: Data = new Data(); val b: Data = new Other(); return a.answer()+b.answer();",
    ] {
        let source=format!("{prefix}pub fnc main(): int {{ {body} }}");
        assert_eq!(compile_registry_guest(&source,&[&p]).unwrap_err().code,"E_TYPE","{source}");
    }
    let mut body=String::new();
    for i in 0..17{body.push_str(&format!("val a{i}: Data = new Data(); "));}
    body.push_str("return a0.answer();");
    let source=format!("{prefix}pub fnc main(): int {{ {body} }}");
    assert_eq!(compile_registry_guest(&source,&[&p]).unwrap_err().code,"E_SOURCE_LIMIT");
    for body in [
        "val a: Data = new Data(",
        "val a: Data = new Data(); val",
        "val a: Data = new Data(); return a.",
        "val a: Data = new Data(); return a.answer()+",
    ] {
        let source=format!("{prefix}pub fnc main(): int {{ {body}");
        assert!(compile_registry_guest(&source,&[&p]).is_err(),"{source}");
    }
}

#[test]
fn same_named_classes_from_distinct_packages_compile_with_hygienic_identity() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    inputs.push(SnapshotSource{path:"src/model/types.atto",source:
        "use namespace model; pub define class Item as private int value: 10; pub answer(): int { return self.value; } end"});
    let p=verify(&manifest,&inputs).unwrap();
    let other=manifest.replace("@org/project/package","@other/project/package");
    inputs.last_mut().unwrap().source="use namespace model; pub define class Item as private int value: 32; pub answer(): int { return self.value; } end";
    let l=lock(&other,&inputs);
    let q=FrozenRegistry::verify("@other/project/package",&other,&l,&hex_digest(l.as_bytes()),&inputs).unwrap();
    let prefix="import pkg '@org/project/package' as p; import pkg '@other/project/package' as q; ";
    let body="pub fnc main(): int { val a: p.model.Item = new p.model.Item(); val b: q.model.Item = new q.model.Item(); return a.answer()+b.answer(); }";
    let source=format!("{prefix}{body}");
    let wasm=compile_registry_guest(&source,&[&p,&q]).unwrap();
    assert_eq!(wasm,compile_registry_guest(&source,&[&q,&p]).unwrap());
    let reversed=format!("import pkg '@other/project/package' as q; import pkg '@org/project/package' as p; {body}");
    assert_eq!(wasm,compile_registry_guest(&reversed,&[&p,&q]).unwrap());
    if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
        std::fs::write(std::path::Path::new(&dir).join("registry-class-cross-0.wasm"),wasm).unwrap();
    }
    for bad in [
        "val a: p.model.Item = new q.model.Item(); return a.answer();",
        "val a: p.model.Item = new p.model.Item(); val b: q.model.Item = new p.model.Item(); return a.answer()+b.answer();",
    ] {
        let source=format!("{prefix}pub fnc main(): int {{ {bad} }}");
        assert_eq!(compile_registry_guest(&source,&[&p,&q]).unwrap_err().code,"E_TYPE");
    }
    let source=format!("{prefix}pub fnc main(): int {{ val a: p.model.Item = new p.model.Item(); val b: q.model.Item = new q.model.Item(); return a.value; }}");
    assert_eq!(compile_registry_guest(&source,&[&p,&q]).unwrap_err().code,"E_PRIVATE");
}

#[test]
fn distinct_namespaces_and_package_scoped_fields_stay_isolated() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\nother = \"src/other/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    for (path,source) in [
        ("src/model/types.atto","use namespace model; pub define class Item as pub[pkg] int value: 10; pub answer(): int { return self.value; } end"),
        ("src/other/types.atto","use namespace other; pub define class Item as pub[pkg] int value: 32; pub answer(): int { return self.value; } end"),
    ]{inputs.push(SnapshotSource{path,source});}
    let p=verify(&manifest,&inputs).unwrap();
    let prefix="import pkg '@org/project/package' as p; ";
    let source=format!("{prefix}pub fnc main(): int {{ val a: p.model.Item = new p.model.Item(); val b: p.other.Item = new p.other.Item(); return a.answer()+b.answer(); }}");
    let wasm=compile_registry_guest(&source,&[&p]).unwrap();
    if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
        std::fs::write(std::path::Path::new(&dir).join("registry-class-cross-1.wasm"),wasm).unwrap();
    }
    let bad=format!("{prefix}pub fnc main(): int {{ return new p.model.Item().value; }}");
    assert_eq!(compile_registry_guest(&bad,&[&p]).unwrap_err().code,"E_PRIVATE");
    let bad=format!("{prefix}pub fnc main(): int {{ val a: p.model.Item = new p.model.Item(); return a.value; }}");
    assert_eq!(compile_registry_guest(&bad,&[&p]).unwrap_err().code,"E_PRIVATE");
}

#[test]
fn generated_class_name_and_application_entry_cannot_be_captured() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    inputs.push(SnapshotSource{path:"src/model/types.atto",source:
        "use namespace model; pub define class Item as pub answer(): int { return main(); } end"});
    let source="import pkg '@org/project/package' as p; pub fnc main(): int { return new p.model.Item().answer(); }";
    // Whether the isolated checker rejects the reference or the linker
    // rejects it, an application entry must not become provider authority.
    if let Ok(p)=verify(&manifest,&inputs){
        assert_eq!(compile_registry_guest(source,&[&p]).unwrap_err().code,"E_UNSUPPORTED");
    }
    inputs.last_mut().unwrap().source="use namespace model; pub define class Item as pub answer(): int { return 42; } end";
    let p=verify(&manifest,&inputs).unwrap();
    let forged="import pkg '@org/project/package' as p; pub fnc main(): int { return new __atto_registry_class_fake().answer(); }";
    assert_eq!(compile_registry_guest(forged,&[&p]).unwrap_err().code,"E_RESERVED");
}

#[test]
fn external_class_application_helpers_pass_and_return_nominal_objects() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\nother = \"src/other/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    for (path,source) in [
        ("src/model/types.atto","use namespace model; pub define class Item as private int value: 40; pub answer(int y): int { return self.value+y; } hidden(): int { return self.value; } end"),
        ("src/other/types.atto","use namespace other; pub define class Item as private int value: 40; pub answer(int y): int { return self.value+y; } end"),
    ]{inputs.push(SnapshotSource{path,source});}
    let p=verify(&manifest,&inputs).unwrap();
    let prefix="import pkg '@org/project/package' as p; import class p.model.Item as Data; ";
    let read="fnc read(item: Data): int { return item.answer(2); }";
    let make="fnc make(): p.model.Item { return new Data(); }";
    for (i,body) in [
        format!("{read} pub fnc main(): int {{ val a: Data = new Data(); return read(a); }}"),
        format!("{make} pub fnc main(): int {{ val a: Data = make(); return a.answer(2); }}"),
        format!("{read} {make} pub fnc main(): int {{ val a: Data = make(); return read(a); }}"),
        format!("fnc read(p.model.Item item) -> int {{ return item.answer(2); }} {make} pub fnc main(): int {{ val a: Data = make(); return read(a); }}"),
    ].iter().enumerate(){
        let source=format!("{prefix}{body}");
        let wasm=compile_registry_guest(&source,&[&p]).unwrap_or_else(|d|panic!("{source}: {d}"));
        if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
            std::fs::write(std::path::Path::new(&dir).join(format!("registry-class-helper-{i}.wasm")),wasm).unwrap();
        }
    }
    for (body,code) in [
        (format!("{read} pub fnc main(): int {{ val a: p.other.Item = new p.other.Item(); return read(a); }}"),"E_TYPE"),
        (format!("{make} pub fnc main(): int {{ val a: p.other.Item = make(); return a.answer(2); }}"),"E_TYPE"),
        (format!("{read} pub fnc main(): int {{ val a: Data = new Data(); return read(a)+read(a); }}"),"E_OWNERSHIP"),
        (format!("{read} pub fnc main(): int {{ val a: Data = new Data(); return read(a)+a.answer(0); }}"),"E_OWNERSHIP"),
        ("fnc read(item: Data): int { return item.answer(2); } fnc read(item: Data): int { return item.answer(2); } pub fnc main(): int { return 0; }".into(),"E_DUPLICATE"),
        ("fnc leak(item: Data): int { return item.hidden(); } pub fnc main(): int { val a: Data = new Data(); return leak(a); }".into(),"E_PRIVATE"),
        ("fnc make(): Data { return new p.other.Item(); } pub fnc main(): int { val a: Data = make(); return a.answer(2); }".into(),"E_TYPE"),
        ("pub fnc make(): Data { return new Data(); } pub fnc main(): int { return 0; }".into(),"E_UNSUPPORTED"),
    ]{
        let source=format!("{prefix}{body}");
        assert_eq!(compile_registry_guest(&source,&[&p]).unwrap_err().code,code,"{source}");
    }
}

#[test]
fn external_class_lexical_read_loans_require_read_only_receiver_proof() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\nother = \"src/other/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    for (path,source) in [
        ("src/model/types.atto","use namespace model; pub define class Item as private int value: 20; pub answer(int y): int { return self.value+y; } pub update(): int { return self.answer(0); } hidden(): int { return self.value; } end"),
        ("src/other/types.atto","use namespace other; pub define class Item as private int value: 20; pub answer(int y): int { return self.value+y; } end"),
    ]{inputs.push(SnapshotSource{path,source});}
    let p=verify(&manifest,&inputs).unwrap();
    let prefix="import pkg '@org/project/package' as p; import class p.model.Item as Data; ";
    for (i,body) in [
        "val a: Data = new Data(); val b: Data = borrow! a; return b.answer(1)+a.answer(1);",
        "val a: Data = new Data(); const b: p.model.Item = borrow! a; val c: Data = borrow! a; return b.answer(1)+c.answer(1);",
    ].iter().enumerate(){
        let source=format!("{prefix}pub fnc main(): int {{ {body} }}");
        let wasm=compile_registry_guest(&source,&[&p]).unwrap_or_else(|d|panic!("{source}: {d}"));
        if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
            std::fs::write(std::path::Path::new(&dir).join(format!("registry-class-loan-{i}.wasm")),wasm).unwrap();
        }
    }
    for (body,code) in [
        ("val a: Data = new Data(); val b: Data = borrow! a; return b.update();","E_BORROW"),
        ("val a: Data = new Data(); val b: Data = borrow! a; return a.update();","E_BORROW"),
        ("val a: Data = new Data(); val b: Data = borrow! a; return b.hidden();","E_PRIVATE"),
        ("val a: Data = new Data(); val b: Data = borrow! a; return b.value;","E_PRIVATE"),
        ("val a: Data = new Data(); val b: Data = borrow! mut a; return b.answer(22);","E_BORROW"),
        ("val a: Data = new Data(); val b: Data = borrow! a; val c: Data = borrow! b; return c.answer(22);","E_BORROW"),
        ("val a: Data = new Data(); val b: p.other.Item = borrow! a; return b.answer(22);","E_TYPE"),
        ("val a: Data = borrow! a; return a.answer(22);","E_BORROW"),
    ]{
        let source=format!("{prefix}pub fnc main(): int {{ {body} }}");
        assert_eq!(compile_registry_guest(&source,&[&p]).unwrap_err().code,code,"{source}");
    }
    for arg in ["a","b"] {
        let source=format!("{prefix}fnc read(item: Data): int {{ return item.answer(22); }} pub fnc main(): int {{ val a: Data = new Data(); val b: Data = borrow! a; return read({arg}); }}");
        assert_eq!(compile_registry_guest(&source,&[&p]).unwrap_err().code,"E_BORROW");
    }
}

#[test]
fn external_class_exclusive_lexical_loan_checks_receiver_effects_and_conflicts() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    inputs.push(SnapshotSource{path:"src/model/types.atto",source:
        "use namespace model; pub define class Item as private int value: 20; pub answer(int y): int { return self.value+y; } pub adjust(int y): int { return self.value+y; } pub opaque(): int { return self.answer(22); } end"});
    let p=verify(&manifest,&inputs).unwrap();
    let prefix="import pkg '@org/project/package' as p; import class p.model.Item as Data; ";
    for (i,body) in [
        "const mut a: Data = new Data(); val b: Data = borrow! mut a; return b.adjust(22);",
        "const mut a: Data = new Data(); val b: Data = borrow! mut a; return b.answer(1)+b.answer(1);",
    ].iter().enumerate(){
        let source=format!("{prefix}pub fnc main(): int {{ {body} }}");
        let wasm=compile_registry_guest(&source,&[&p]).unwrap_or_else(|d|panic!("{source}: {d}"));
        if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
            std::fs::write(std::path::Path::new(&dir).join(format!("registry-class-exclusive-{i}.wasm")),wasm).unwrap();
        }
    }
    for body in [
        "const mut a: Data = new Data(); val b: Data = borrow! mut a; return a.answer(22);",
        "const mut a: Data = new Data(); val b: Data = borrow! mut a; val c: Data = borrow! a; return c.answer(22);",
        "const mut a: Data = new Data(); val b: Data = borrow! a; val c: Data = borrow! mut a; return c.answer(22);",
        "const mut a: Data = new Data(); val b: Data = borrow! mut a; val c: Data = borrow! mut a; return c.answer(22);",
        "const mut a: Data = new Data(); val b: Data = borrow! mut a; return b.opaque();",
        "const mut a: Data = new Data(); val b: Data = borrow! mut a; val c: Data = borrow! b; return c.answer(22);",
        "const a: Data = new Data(); val b: Data = borrow! mut a; return b.adjust(22);",
    ] {
        let source=format!("{prefix}pub fnc main(): int {{ {body} }}");
        assert_eq!(compile_registry_guest(&source,&[&p]).unwrap_err().code,"E_BORROW","{source}");
    }
}

#[test]
fn exclusive_external_loan_never_confers_transfer_or_binding_authority() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    inputs.push(SnapshotSource{path:"src/model/types.atto",source:
        "use namespace model; pub define class Item as private int value: 42; pub answer(): int { return self.value; } end"});
    let p=verify(&manifest,&inputs).unwrap();
    let prefix="import pkg '@org/project/package' as p; import class p.model.Item as Data; ";
    for arg in ["a","b"] {
        let source=format!("{prefix}fnc read(item: Data): int {{ return item.answer(); }} pub fnc main(): int {{ const mut a: Data = new Data(); val b: Data = borrow! mut a; return read({arg}); }}");
        assert_eq!(compile_registry_guest(&source,&[&p]).unwrap_err().code,"E_BORROW");
    }
    let bad=format!("{prefix}pub fnc main(): int {{ val mut a: Data = new Data(); val b: Data = borrow! mut a; return b.answer(); }}");
    assert_eq!(compile_registry_guest(&bad,&[&p]).unwrap_err().code,"E_SYNTAX");
}

#[test]
fn external_class_mutating_receiver_requires_real_checker_authority() {
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    inputs.push(SnapshotSource{path:"src/model/types.atto",source:
        "use namespace model; pub define class Item as private int value: 20; pub adjust(int y): int { self.value = self.value+y; return self.value; } end"});
    assert_eq!(verify(&manifest,&inputs).err().expect("ordinary readonly receiver must reject writes").code,"E_OWNERSHIP");
}

#[test]
fn authenticated_external_enum_matches_nominal_variants_exhaustively() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    let manifest=MANIFEST.replace("[exports]","model = \"src/model/\"\nother = \"src/other/\"\nsecret = \"src/secret/\"\n[exports]");
    let mut inputs=INPUTS.to_vec();
    for (path,source) in [
        ("src/model/types.atto","use namespace model; define pub enum State as Pending Ready end"),
        ("src/other/types.atto","use namespace other; pub define enum State as Pending Ready end"),
        ("src/secret/types.atto","use namespace secret; define enum State as Pending Ready end"),
    ]{inputs.push(SnapshotSource{path,source});}
    let p=verify(&manifest,&inputs).unwrap();
    let cases=[
        "import pkg '@org/project/package' as p; pub fnc main(): int { return match p.model.State.Ready over on p.model.State.Pending -> 0, on p.model.State.Ready -> 42, end }",
        "import pkg '@org/project/package' as p; import enum p.model.State as Status; pub fnc main(): int { return match Status.Ready over on Status.Pending -> 0, on Status.Ready -> 42, end }",
        "import [enum model.State as Status] from pkg '@org/project/package'; pub fnc main(): int { return match Status.Ready over on Status.Pending -> 0, on Status.Ready -> 42, end }",
    ];
    let mut expected=None;
    for (i,source) in cases.iter().enumerate(){
        let wasm=compile_registry_guest(source,&[&p]).unwrap_or_else(|d|panic!("{source}: {d}"));
        if let Some(bytes)=&expected{assert_eq!(&wasm,bytes);}else{expected=Some(wasm.clone());}
        if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
            std::fs::write(std::path::Path::new(&dir).join(format!("registry-enum-{i}.wasm")),wasm).unwrap();
        }
    }
    let prefix="import pkg '@org/project/package' as p; ";
    for (body,code) in [
        ("return match p.model.State.Ready over on p.model.State.Ready -> 42, end","E_MATCH"),
        ("return match p.model.State.Ready over on p.other.State.Pending -> 0, on p.model.State.Ready -> 42, end","E_TYPE"),
        ("return match p.model.State.Missing over on p.model.State.Pending -> 0, on p.model.State.Ready -> 42, end","E_UNBOUND"),
        ("return match p.secret.State.Ready over on p.secret.State.Pending -> 0, on p.secret.State.Ready -> 42, end","E_PRIVATE"),
        ("return match p.model.State.Ready over on p.model.State.Pending -> 0, on p.model.State.Ready -> 42+0, end","E_UNSUPPORTED"),
    ]{
        let source=format!("{prefix}pub fnc main(): int {{ {body} }}");
        assert_eq!(compile_registry_guest(&source,&[&p]).unwrap_err().code,code,"{source}");
    }
}

#[test]
fn registry_session_reuses_only_successful_lock_pinned_isolated_checks() {
    use atto_compiler::{registry_namespace::{RegistryCheckSession,compile_registry_guest},library::TargetOs};
    let p=verify(MANIFEST,&INPUTS).unwrap();
    let root="import pkg '@org/project/package'; pub fnc main(): int { return package.http.get(41); }";
    let edited=root.replace("get(41)","get(42)");
    let mut session=RegistryCheckSession::default();
    let first=session.build_for_target(root,&[&p],false,TargetOs::Posix).unwrap();
    assert_eq!((first.checked_namespaces,first.reused_namespaces),(3,0));
    let warm=session.build_for_target(&edited,&[&p],false,TargetOs::Posix).unwrap();
    assert_eq!((warm.checked_namespaces,warm.reused_namespaces),(0,3));
    assert_eq!(warm.bytes,compile_registry_guest(&edited,&[&p]).unwrap());
    let bad=edited.replace("http.get","http.secret");
    assert_eq!(session.build_for_target(&bad,&[&p],false,TargetOs::Posix).unwrap_err().code,"E_PRIVATE");
    let restored=session.build_for_target(root,&[&p],false,TargetOs::Posix).unwrap();
    assert_eq!((restored.checked_namespaces,restored.reused_namespaces),(0,3));
    assert_eq!(restored.bytes,first.bytes);
    let mut inputs=INPUTS; inputs[0].source="use namespace http; pub fnc get(int x): int { return x+2; }";
    let q=verify(MANIFEST,&inputs).unwrap();
    let repinned=session.build_for_target(root,&[&q],false,TargetOs::Posix).unwrap();
    assert_eq!((repinned.checked_namespaces,repinned.reused_namespaces),(1,2));
    assert_eq!(repinned.bytes,compile_registry_guest(root,&[&q]).unwrap());
    let target=session.build_for_target(root,&[&q],false,TargetOs::Windows).unwrap();
    assert_eq!((target.checked_namespaces,target.reused_namespaces),(3,0));
    let cold=session.build_for_target(root,&[&q],true,TargetOs::Windows).unwrap();
    assert_eq!((cold.checked_namespaces,cold.reused_namespaces),(3,0));
    assert_eq!(target.bytes,cold.bytes);
    if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
        for (name,bytes) in [("memo-cold",first.bytes),("memo-root-edit",warm.bytes),("memo-repinned",repinned.bytes)]{
            std::fs::write(std::path::Path::new(&dir).join(format!("{name}.wasm")),bytes).unwrap();
        }
    }
}

#[test]
fn registry_session_multifile_and_evidence_are_independently_checked() {
    use atto_compiler::{registry_namespace::{RegistryCheckSession,compile_registry_guest},borrow_export,library::TargetOs};
    let mut inputs=INPUTS.to_vec();
    inputs.push(SnapshotSource{path:"src/http/extra.atto",source:"use namespace http; pub fnc extra(int x): int { return x+1; }"});
    let p=verify(MANIFEST,&inputs).unwrap();
    let root="import pkg '@org/project/package'; pub fnc main(): int { return package.http.extra(41); }";
    let mut s=RegistryCheckSession::default();
    let a=s.build_for_target(root,&[&p],false,TargetOs::Posix).unwrap();
    assert_eq!((a.checked_namespaces,a.reused_namespaces),(3,0));
    let mut reordered=inputs.clone();reordered.reverse();
    let reordered=verify(MANIFEST,&reordered).unwrap();
    let b=s.build_for_target(root,&[&reordered],false,TargetOs::Posix).unwrap();
    assert_eq!((b.checked_namespaces,b.reused_namespaces),(0,3));
    assert_eq!(a.bytes,b.bytes);
    inputs.last_mut().unwrap().source="use namespace http; pub fnc extra(int x): int { return x+2; }";
    let q=verify(MANIFEST,&inputs).unwrap();
    // Fresh evidence must not replace the existing ordinary generation.
    borrow_export::begin();
    let evidence=s.build_for_target(root,&[&q],false,TargetOs::Posix);
    let reports=borrow_export::finish();
    let evidence=evidence.unwrap();
    assert_eq!((evidence.checked_namespaces,evidence.reused_namespaces),(3,0));
    assert!(reports.iter().any(|r|r.function=="extra" && r.local.is_none()));
    assert!(!reports.is_empty());
    let c=s.build_for_target(root,&[&q],false,TargetOs::Posix).unwrap();
    assert_eq!((c.checked_namespaces,c.reused_namespaces),(1,2));
    assert_eq!(c.bytes,evidence.bytes);
    assert_eq!(c.bytes,compile_registry_guest(root,&[&q]).unwrap());
    let manifest=MANIFEST.replace("1.0.0","1.0.1");
    let v=verify(&manifest,&inputs).unwrap();
    let next=s.build_for_target(root,&[&v],false,TargetOs::Posix).unwrap();
    assert_eq!((next.checked_namespaces,next.reused_namespaces),(3,0));
    inputs.last_mut().unwrap().path="src/http/other.atto";
    let renamed=verify(&manifest,&inputs).unwrap();
    let r=s.build_for_target(root,&[&renamed],false,TargetOs::Posix).unwrap();
    assert_eq!((r.checked_namespaces,r.reused_namespaces),(1,2));
    let before=r.bytes;
    // A newly verified source inventory is not automatically a valid program.
    inputs.last_mut().unwrap().source="use namespace http; pub fnc extra(int x): int { return missing; }";
    let bad=verify(&manifest,&inputs).unwrap();
    assert!(s.build_for_target(root,&[&bad],false,TargetOs::Posix).is_err());
    let restore=s.build_for_target(root,&[&renamed],false,TargetOs::Posix).unwrap();
    assert_eq!((restore.checked_namespaces,restore.reused_namespaces),(0,3));
    assert_eq!(restore.bytes,before);
    if let Ok(dir)=std::env::var("ATTO_REGISTRY_GUEST_DIR"){
        for (name,bytes) in [("memo-multifile-cold",a.bytes),("memo-multifile-edit",c.bytes)]{
            std::fs::write(std::path::Path::new(&dir).join(format!("{name}.wasm")),bytes).unwrap();
        }
    }
}

#[test]
fn dotted_registry_guest_executes_verified_exports_and_flat_modules() {
    use atto_compiler::registry_namespace::compile_registry_guest;
    use std::{io::Write, process::{Command, Stdio}};
    fn run(bytes: Vec<u8>) {
        let mut child = Command::new("node").args(["-e", r#"
            const mod = new WebAssembly.Module(require("fs").readFileSync(0));
            if (WebAssembly.Module.imports(mod).length) throw Error("unexpected host imports");
            const value = new WebAssembly.Instance(mod).exports.main();
            if (value !== 42n) throw Error(String(value));
        "#]).stdin(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        assert!(child.wait().unwrap().success());
    }
    for package in ["org.foo.bar", "@org.foo.bar"] {
        let manifest = MANIFEST.replace("@org/project/package",package);
        let l = lock(&manifest,&INPUTS);
        let p = FrozenRegistry::verify(package,&manifest,&l,&hex_digest(l.as_bytes()),&INPUTS).unwrap();
        let source = if package.starts_with('@') { format!("pkg:zed '{package}'") } else { format!("pkg {package}") };
        for (selector, call) in [("fnc http.get as fetch","fetch"), ("namespace http as h","h.get"),
            ("http.* as h","h.get"), ("* as api","api.http.get")] {
            let entry = format!("import {selector} from {source}; pub fnc main(): int {{ return {call}(41); }}");
            run(compile_registry_guest(&entry,&[&p]).unwrap_or_else(|e| panic!("{entry} {e}")));
        }
        let private = format!("import * as api from {source}; pub fnc main(): int {{ return api.http.secret(42); }}");
        assert!(compile_registry_guest(&private,&[&p]).is_err());
    }
    run(atto_compiler::compile("define module com.example.database { pub fnc answer(): int { return 42; } } pub fnc main(): int { return com.example.database.answer(); }").unwrap());
}
#[test]
fn web_imports_require_an_exact_independently_pinned_locator() {
    use atto_compiler::registry_namespace::{
        compile_located_guest, compile_registry_guest, LocatedPackage,
    };
    let manifest = MANIFEST.replace("@org/project/package", "com.example.lib");
    let l = lock(&manifest, &INPUTS);
    let digest = hex_digest(l.as_bytes());
    let make = |url, pin: &str| {
        LocatedPackage::verify_https(url, "com.example.lib", pin, &manifest, &l, &INPUTS)
    };
    let url = "https://example.com/lib";
    let web = make(url, &digest).unwrap();
    let entry = "import http.* as api from www 'https://example.com/lib'; pub fnc main(): int { return api.get(41); }";
    let direct = entry.replace("www 'https://example.com/lib'", "pkg com.example.lib");
    let registry =
        FrozenRegistry::verify("com.example.lib", &manifest, &l, &digest, &INPUTS).unwrap();
    assert_eq!(
        compile_located_guest(entry, &[], &[&web]).unwrap(),
        compile_registry_guest(&direct, &[&registry]).unwrap()
    );
    for changed in [
        entry.replace("/lib'", "/lib2'"),
        entry.replace("api.get", "api.secret"),
        entry.replace("www 'https://example.com/lib'", "path './lib'"),
        direct,
    ] {
        assert!(
            compile_located_guest(&changed, &[], &[&web]).is_err(),
            "{changed}"
        );
    }
    assert!(make(url, &"0".repeat(64)).is_err());
    assert!(make("http://example.com", &digest).is_err());
    assert!(compile_located_guest(entry, &[], &[&web, &web]).is_err());
    assert!(compile_located_guest(entry, &[&registry], &[&web]).is_err());
    assert!(compile_registry_guest(entry, &[&registry]).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn local_package_root_joins_pinned_files_and_rejects_source_replacement() {
    use atto_compiler::registry_namespace::{
        compile_located_guest, compile_registry_guest, LocatedPackage,
    };
    use std::{fs, os::unix::fs::symlink};
    let root = std::env::temp_dir().join(format!("atto-import-root-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let dep = root.join("libs/db");
    let manifest = "[package]\nname = \"org.example.db\"\nversion = \"1.0.0\"\n[namespaces]\nhttp = \"src/http/\"\n";
    let inputs = [
        INPUTS[0],
        SnapshotSource {
            path: "src/http/add.atto",
            source: "use namespace http; pub fnc add(int x): int { return x+2; }",
        },
    ];
    let l = lock(manifest, &inputs);
    let digest = hex_digest(l.as_bytes());
    fs::create_dir_all(dep.join("src/http")).unwrap();
    fs::write(dep.join(".atto.pkg.toml"), manifest).unwrap();
    fs::write(dep.join(".atto.pkg.lock"), &l).unwrap();
    for file in &inputs {
        fs::write(dep.join(file.path), file.source).unwrap();
    }
    let load = |path| LocatedPackage::load_root(&root, path, "org.example.db", &digest);
    let local = load("./libs/db").unwrap();
    let entry =
        "import http from path './libs/db'; pub fnc main(): int { return http.add(http.get(39)); }";
    let registry =
        FrozenRegistry::verify("org.example.db", manifest, &l, &digest, &inputs).unwrap();
    let expected = compile_registry_guest(
        &entry.replace("path './libs/db'", "pkg org.example.db"),
        &[&registry],
    )
    .unwrap();
    assert_eq!(
        compile_located_guest(entry, &[], &[&local]).unwrap(),
        expected
    );
    symlink(&dep, root.join("alias")).unwrap();
    for invalid in [
        "./alias",
        "./libs/../libs/db",
        "./libs/db/src",
        "./libs/db/src/http/main.atto",
        "/libs/db",
    ] {
        assert!(load(invalid).is_err(), "{invalid}");
    }
    let file = dep.join(inputs[1].path);
    fs::write(&file, inputs[1].source.replace("+2", "+3")).unwrap();
    assert_eq!(load("./libs/db").err().unwrap().code, "E_LOCK_HASH");
    assert_eq!(
        compile_located_guest(entry, &[], &[&local]).unwrap(),
        expected
    );
    fs::remove_file(&file).unwrap();
    symlink(dep.join(inputs[0].path), file).unwrap();
    assert!(load("./libs/db").is_err());
    fs::write(dep.join(".atto.pkg.lock"), "untrusted").unwrap();
    assert_eq!(load("./libs/db").err().unwrap().code, "E_LOCK_HASH");
}
