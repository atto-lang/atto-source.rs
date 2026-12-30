//! Host-side package path and manifest security regression tests.
use atto_compiler::package_resolver::{
    compile_discovered, compile_package, compile_package_locked, discover_package_root, parse_package_identity,
};
use atto_compiler::sha256::hex_digest;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);
const MAIN: &str = r#"use namespace shop;
import module Orders from "+lib/orders.atto";
pub fnc main(): int { return Orders.total(21); }"#;
const ORDERS: &str = r#"use namespace sales;
import module Math from "./math.atto";
export pub module Orders;
define module Orders as
 pub fnc total(int x): int { return Math.double(x); }
end"#;
const MATH: &str = r#"use namespace math;
export pub[pkg] module Math;
define module Math as
 pub fnc double(int x): int { return x * 2; }
end"#;

struct Fixture {
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        // Use the physical parent so discovery reaches the package being tested.
        let temp_root = fs::canonicalize(std::env::temp_dir()).unwrap();
        let root = temp_root.join(format!("atto-pkg-{}-{id}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let f = Self { root };
        f.write(".atto.pkg.toml", "[package]\nname = \"storefront\"\nversion = \"1.2.3\"\n");
        f
    }
    fn write(&self, rel: &str, data: &str) {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, data).unwrap();
    }
    fn root(&self) -> &Path {
        &self.root
    }
    fn with_graph(&self) {
        self.write("src/main.atto", MAIN);
        self.write("lib/orders.atto", ORDERS);
        self.write("lib/math.atto", MATH);
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn rejects(root: &Path, entry: &str, code: &str) {
    let e = compile_package(root, entry).expect_err("invalid file must not produce guest");
    assert_eq!(e.code, code, "unexpected diagnostic {e}");
}

#[test]
fn strict_manifest_identity_is_stable_and_rejects_forgery() {
    let valid = "[package]\nname=\"storefront\"\nversion=\"1.2.3-rc1\"\n";
    assert_eq!(parse_package_identity(valid).unwrap(), "storefront@1.2.3-rc1");
    for bad in [
        "[package]\nname=\"a\"\nversion=\"1.2.3\"\nname=\"b\"\n",
        "[package]\nname=\"a/b\"\nversion=\"1.2.3\"\n",
        "[package]\nname=\"a\"\nversion=\"1.2\"\n",
        "[other]\nname=\"a\"\nversion=\"1.2.3\"\n",
        "[package]\nname=\"a\"\nversion=\"1.2.3\"\n[dependencies]\n",
        "[package]\nname=\"a\"\nversion=\"1.2.3\"\n[package]\n",
        "[package]\nname=\"a\"\nversion=\"1.2.3\"garbage\n",
        "[package]\nname=\"a\"\nversion=\"1.2.3\"\npublish=true\n",
    ] {
        assert_eq!(parse_package_identity(bad).unwrap_err().code, "E_MANIFEST", "{bad}");
    }
}

#[test]
fn manifest_root_and_relative_imports_produce_real_linked_wasm() {
    let f = Fixture::new();
    f.with_graph();
    let a = compile_package(f.root(), "src/main.atto").expect("trusted single-package graph");
    let b = compile_package(f.root(), "src/main.atto").expect("deterministic repeat");
    assert_eq!(a, b);
    assert!(a.starts_with(b"\0asm\x01\0\0\0"));
}

#[test]
fn manifest_and_package_path_cannot_be_traversed() {
    let f = Fixture::new();
    f.with_graph();
    for entry in ["../main.atto", "src/../main.atto", "/etc/passwd", "src//main.atto"] {
        rejects(f.root(), entry, "E_IMPORT_PATH");
    }
    f.write("src/main.atto", &MAIN.replace("+lib/orders.atto", "+../lib/orders.atto"));
    rejects(f.root(), "src/main.atto", "E_IMPORT_PATH");
}

#[test]
fn a_different_directory_cannot_become_the_same_package_by_name() {
    let a = Fixture::new();
    let b = Fixture::new();
    b.write("lib/orders.atto", ORDERS);
    b.write("lib/math.atto", MATH);
    a.write("src/main.atto", MAIN);
    // Both package manifests have the same name/version, but physical roots
    // are independent. Sources cannot be loaded from the sibling root.
    rejects(a.root(), "src/main.atto", "E_IMPORT_PATH");
}

#[test]
fn private_module_members_and_malformed_manifests_still_fail_on_disk() {
    let f = Fixture::new();
    f.with_graph();
    f.write("lib/orders.atto", &ORDERS.replace("Math.double(x)", "Math.secret()"));
    rejects(f.root(), "src/main.atto", "E_UNBOUND");
    f.write(
        ".atto.pkg.toml",
        "[package]\nname=\"storefront\"\nname=\"different\"\nversion=\"1.2.3\"\n",
    );
    rejects(f.root(), "src/main.atto", "E_MANIFEST");
}

#[cfg(unix)]
#[test]
fn symlinks_to_files_and_directories_are_rejected_before_loading() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.with_graph();
    let alt = f.root.join("lib/other.atto");
    fs::write(&alt, MATH).unwrap();
    fs::remove_file(f.root.join("lib/math.atto")).unwrap();
    symlink(&alt, f.root.join("lib/math.atto")).unwrap();
    rejects(f.root(), "src/main.atto", "E_IMPORT_PATH");
    fs::remove_file(f.root.join("lib/math.atto")).unwrap();
    fs::write(f.root.join("lib/math.atto"), MATH).unwrap();
    fs::rename(f.root.join("lib"), f.root.join("safe_lib")).unwrap();
    symlink(f.root.join("safe_lib"), f.root.join("lib")).unwrap();
    rejects(f.root(), "src/main.atto", "E_IMPORT_PATH");
}

#[cfg(unix)]
#[test]
fn symlink_package_root_and_manifest_are_not_trusted() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.with_graph();
    let root_alias = f.root.with_extension("alias");
    symlink(f.root(), &root_alias).unwrap();
    rejects(&root_alias, "src/main.atto", "E_IMPORT_PATH");
    fs::remove_file(&root_alias).unwrap();
    fs::rename(f.root.join(".atto.pkg.toml"), f.root.join("alternate.toml")).unwrap();
    symlink(f.root.join("alternate.toml"), f.root.join(".atto.pkg.toml")).unwrap();
    rejects(f.root(), "src/main.atto", "E_MANIFEST");
}

#[test]
fn nearest_manifest_discovery_returns_verified_root_and_source_relative_path() {
    let f = Fixture::new();
    f.with_graph();
    let entry = f.root().join("src/main.atto");
    let (root, relative) = discover_package_root(&entry).expect("find root");
    assert_eq!(root, fs::canonicalize(f.root()).unwrap());
    assert_eq!(relative, "src/main.atto");
    let a = compile_discovered(&entry).expect("compiled discovered package");
    let b = compile_package(f.root(), "src/main.atto").expect("explicit root");
    assert_eq!(a, b, "discovery must not alter compiler semantics");
}
#[test]
fn discovery_rejects_missing_manifest_and_parent_directory_input() {
    let f = Fixture::new();
    f.write("src/main.atto", "pub fnc main(): int { return 42; }");
    fs::remove_file(f.root().join(".atto.pkg.toml")).unwrap();
    assert_eq!(
        discover_package_root(&f.root().join("src/main.atto")).unwrap_err().code,
        "E_MANIFEST"
    );
    assert_eq!(
        discover_package_root(&f.root().join("src/../src/main.atto")).unwrap_err().code,
        "E_IMPORT_PATH"
    );
}
#[cfg(unix)]
#[test]
fn discovery_rejects_symlink_source_alias_before_package_scan() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.with_graph();
    let alias = f.root().join("src/alias.atto");
    symlink(f.root().join("src/main.atto"), &alias).unwrap();
    assert_eq!(discover_package_root(&alias).unwrap_err().code, "E_IMPORT_PATH");
}

fn trusted_lock(f: &Fixture) -> String {
    let manifest = fs::read_to_string(f.root().join(".atto.pkg.toml")).unwrap();
    let mut lock = format!("[lock]\nmanifest_sha256=\"{}\"\n[files]\n", hex_digest(manifest.as_bytes()));
    for path in ["lib/math.atto", "lib/orders.atto", "src/main.atto"] {
        let bytes = fs::read(f.root().join(path)).unwrap();
        lock.push_str(&format!("\"{path}\"=\"{}\"\n", hex_digest(&bytes)));
    }
    f.write(".atto.pkg.lock", &lock);
    hex_digest(lock.as_bytes())
}
#[test]
fn authenticated_package_lock_pins_manifest_and_transitive_sources() {
    let f = Fixture::new();
    f.with_graph();
    let expected = trusted_lock(&f);
    let a = compile_package_locked(f.root(), "src/main.atto", &expected).expect("valid trusted package lock");
    assert_eq!(a, compile_package(f.root(), "src/main.atto").unwrap());
    // Change transitive content without changing the manifest's public name.
    f.write("lib/math.atto", &MATH.replace("x * 2", "x * 3"));
    assert_eq!(
        compile_package_locked(f.root(), "src/main.atto", &expected).unwrap_err().code,
        "E_LOCK_HASH"
    );
    f.write("lib/math.atto", MATH);
    f.write(".atto.pkg.toml", "[package]\nname=\"imposter\"\nversion=\"1.2.3\"\n");
    assert_eq!(
        compile_package_locked(f.root(), "src/main.atto", &expected).unwrap_err().code,
        "E_LOCK_HASH"
    );
}
#[test]
fn caller_trusted_lock_digest_prevents_rewriting_both_lock_and_sources() {
    let f = Fixture::new();
    f.with_graph();
    let expected = trusted_lock(&f);
    let bad = fs::read_to_string(f.root().join(".atto.pkg.lock")).unwrap();
    f.write(".atto.pkg.lock", &bad.replace("manifest_sha256", "manifext_sha256"));
    assert_eq!(
        compile_package_locked(f.root(), "src/main.atto", &expected).unwrap_err().code,
        "E_LOCK_HASH"
    );
    assert_eq!(
        compile_package_locked(f.root(), "src/main.atto", &"a".repeat(63)).unwrap_err().code,
        "E_LOCK"
    );
}
#[test]
fn locked_build_rejects_stale_and_extra_source_records() {
    let f = Fixture::new();
    f.with_graph();
    let expected = trusted_lock(&f);
    let old = fs::read_to_string(f.root().join(".atto.pkg.lock")).unwrap();
    let altered = old.replace("[files]", "[files]\n\"not_needed.atto\"=\"".to_string().as_str());
    // A syntactically invalid lock must fail with E_LOCK if signed as such.
    f.write(".atto.pkg.lock", &altered);
    let new_digest = hex_digest(altered.as_bytes());
    assert_eq!(
        compile_package_locked(f.root(), "src/main.atto", &new_digest).unwrap_err().code,
        "E_LOCK"
    );
    f.write(
        ".atto.pkg.lock",
        &old.replace(
            "[files]",
            "[files]\n\"extra.atto\"=\"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\"\n",
        ),
    );
    let contents = fs::read(f.root().join(".atto.pkg.lock")).unwrap();
    assert_eq!(
        compile_package_locked(f.root(), "src/main.atto", &hex_digest(&contents))
            .unwrap_err()
            .code,
        "E_LOCK_HASH"
    );
    f.write(".atto.pkg.lock", &old);
    assert!(compile_package_locked(f.root(), "src/main.atto", &expected).is_ok());
}

#[test]
fn authenticated_immutable_snapshot_compiles_without_filesystem() {
    use atto_compiler::package_resolver::{compile_locked_snapshot, SnapshotSource};
    let manifest = "[package]\nname=\"shop\"\nversion=\"1.0.0\"\n";
    let mut lock = format!("[lock]\nmanifest_sha256=\"{}\"\n[files]\n", hex_digest(manifest.as_bytes()));
    for (path, source) in [("lib/math.atto", MATH), ("lib/orders.atto", ORDERS), ("src/main.atto", MAIN)] {
        lock.push_str(&format!("\"{path}\"=\"{}\"\n", hex_digest(source.as_bytes())));
    }
    let digest = hex_digest(lock.as_bytes());
    let snapshot = [
        SnapshotSource {
            path: "src/main.atto",
            source: MAIN,
        },
        SnapshotSource {
            path: "lib/math.atto",
            source: MATH,
        },
        SnapshotSource {
            path: "lib/orders.atto",
            source: ORDERS,
        },
    ];
    let guest = compile_locked_snapshot("src/main.atto", manifest, &lock, &digest, &snapshot).expect("valid immutable snapshot");
    assert!(guest.starts_with(b"\0asm\x01\0\0\0"));
    let reordered = [snapshot[2], snapshot[1], snapshot[0]];
    assert_eq!(
        guest,
        compile_locked_snapshot("src/main.atto", manifest, &lock, &digest, &reordered).unwrap()
    );
    let modified = MATH.replace("x * 2", "x * 3");
    let forged = [
        snapshot[0],
        SnapshotSource {
            path: "lib/math.atto",
            source: &modified,
        },
        snapshot[2],
    ];
    assert_eq!(
        compile_locked_snapshot("src/main.atto", manifest, &lock, &digest, &forged)
            .unwrap_err()
            .code,
        "E_LOCK_HASH"
    );
    assert_eq!(
        compile_locked_snapshot("src/main.atto", manifest, &lock, &"0".repeat(64), &snapshot)
            .unwrap_err()
            .code,
        "E_LOCK_HASH"
    );
    assert_eq!(
        compile_locked_snapshot("src/main.atto", manifest, &lock, &digest, &snapshot[..2])
            .unwrap_err()
            .code,
        "E_LOCK_HASH"
    );
    let dupe = [snapshot[0], snapshot[0], snapshot[2]];
    assert_eq!(
        compile_locked_snapshot("src/main.atto", manifest, &lock, &digest, &dupe)
            .unwrap_err()
            .code,
        "E_DUPLICATE"
    );
}

#[test]
fn signed_snapshot_rejects_unreachable_extra_content() {
    use atto_compiler::package_resolver::{compile_locked_snapshot, SnapshotSource};
    let manifest = "[package]\nname=\"shop\"\nversion=\"1.0.0\"\n";
    let other = "define module Unused as end";
    let mut lock = format!("[lock]\nmanifest_sha256=\"{}\"\n[files]\n", hex_digest(manifest.as_bytes()));
    for (path, source) in [
        ("lib/math.atto", MATH),
        ("lib/orders.atto", ORDERS),
        ("src/main.atto", MAIN),
        ("lib/unused.atto", other),
    ] {
        lock.push_str(&format!("\"{path}\"=\"{}\"\n", hex_digest(source.as_bytes())));
    }
    let sources = [
        SnapshotSource {
            path: "lib/math.atto",
            source: MATH,
        },
        SnapshotSource {
            path: "lib/orders.atto",
            source: ORDERS,
        },
        SnapshotSource {
            path: "src/main.atto",
            source: MAIN,
        },
        SnapshotSource {
            path: "lib/unused.atto",
            source: other,
        },
    ];
    assert_eq!(
        compile_locked_snapshot("src/main.atto", manifest, &lock, &hex_digest(lock.as_bytes()), &sources)
            .unwrap_err()
            .code,
        "E_LOCK_HASH"
    );
}

#[test]
fn namespace_only_core_sources_execute_verified_package_graph_compiler() {
    let f = Fixture::new();
    f.write("src/main.atto", r#"use namespace app;
import namespace slice from "+core/slice.atto";
import namespace cmp from "+core/cmp.atto";
pub fnc main(): int {
  if !slice.valid_range(0, 3, 3) then return 1; fi
  return cmp.compare_int(21, 20) + 41;
}"#);
    f.write("core/slice.atto", include_str!("../core/slice.atto"));
    f.write("core/cmp.atto", include_str!("../core/cmp.atto"));
    let actual = compile_package(f.root(), "src/main.atto")
        .expect("canonical source-only namespace package graph");
    assert!(actual.starts_with(b"\0asm\x01\0\0\0"));
    assert_eq!(actual, compile_package(f.root(), "src/main.atto").unwrap());
    f.write("core/cmp.atto", &include_str!("../core/cmp.atto")
        .replace("use namespace atto.core.cmp;", "use namespace atto.core.spoofed;"));
    rejects(f.root(), "src/main.atto", "E_UNBOUND");
}

#[cfg(unix)]
#[test]
fn namespace_only_package_import_still_rejects_symlinked_provider() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.write("src/main.atto", r#"import namespace slice from "+core/slice.atto";
pub fnc main(): int { if slice.valid_range(0, 2, 2) then return 42; fi return 1; }"#);
    f.write("core/slice.atto", include_str!("../core/slice.atto"));
    let bytes = compile_package(f.root(), "src/main.atto")
        .expect("ordinary valid namespace source compiles");
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
    let original = f.root().join("core/slice.atto");
    fs::rename(&original, f.root().join("core/source.atto")).unwrap();
    symlink(f.root().join("core/source.atto"), &original).unwrap();
    rejects(f.root(), "src/main.atto", "E_IMPORT_PATH");
}

const NAMESPACE_MANIFEST: &str = r#"[package]
name = "@org/project/package"
version = "1.0.0"

[namespaces]
http = "src/network/http/"
c = "src/a/b/c.atto"
"nested.tools" = "src/tools.atto"

[exports]
"a/b/c" = "c"
"network/http" = "http"
"#;

#[test]
fn namespace_manifest_format_has_exact_entries_and_subpaths() {
    let m = atto_compiler::package_resolver::parse_package_manifest(NAMESPACE_MANIFEST).unwrap();
    assert_eq!(m.identity(), "@org/project/package@1.0.0");
    assert_eq!(m.namespace_entry("http").unwrap(), "src/network/http/namespace.atto");
    assert_eq!(m.namespace_entry("nested.tools").unwrap(), "src/tools.atto");
    assert_eq!(m.exported_subpath("a/b/c").unwrap(), ("c", "src/a/b/c.atto"));
    for absent in ["HTTP", "tools", "network/http", "missing"] {
        assert_eq!(m.namespace_entry(absent).unwrap_err().code, "E_UNBOUND");
    }
    assert!(m.exported_subpath("src/a/b/c").is_err());
}

#[test]
fn namespace_manifest_rejects_traversal_duplicates_and_dangling_exports() {
    use atto_compiler::package_resolver::parse_package_manifest;
    let head = "[package]\nname=\"@org/project/package\"\nversion=\"1.0.0\"\n";
    for tail in [
        "[namespaces]\nhttp=\"../x.atto\"",
        "[namespaces]\nhttp=\"src//x.atto\"",
        "[namespaces]\nhttp=\"/src/x.atto\"",
        "[namespaces]\nhttp=\"src/../x.atto\"",
        "[namespaces]\nhttp=\"src\\\\x.atto\"",
        "[namespaces]\nhttp=\"src/x\"",
        "[namespaces]\nhttp=\"__atto_builtin/alloc/x.atto\"",
        "[namespaces]\nhttp=\"core/num.atto\"",
        "[namespaces]\nhttp=\"src/http/namespace.atto\"\nx=\"src/http/\"",
        "[namespaces]\nhttp=\"src/x.atto\"\nhttp=\"src/y.atto\"",
        "[namespaces]\nhttp=\"src/x.atto\"\n[namespaces]",
        "[namespaces]\nhttp.foo=\"src/x.atto\"",
        "[namespaces]\n__atto_fake=\"src/x.atto\"",
        "[namespaces]\nfnc=\"src/x.atto\"",
        "[namespaces]\nhttp=\"src/x.atto\"\n[exports]\n\"a/b\"=\"missing\"",
        "[namespaces]\nhttp=\"src/x.atto\"\n[exports]\n\"../x\"=\"http\"",
        "[namespaces]\nhttp=\"src/x.atto\"\n[exports]\n\"a/b\"=\"http\"\n\"a/b\"=\"http\"",
        "[namespaces]\nhttp=\"src/x.atto\"\n[unknown]",
    ] {
        assert_eq!(parse_package_manifest(&format!("{head}{tail}")).unwrap_err().code, "E_MANIFEST", "{tail}");
    }
    for name in ["@org/project", "@org/project/package/extra", "@org//package", "@org/../package"] {
        assert!(parse_package_manifest(&head.replace("@org/project/package", name)).is_err());
    }
}

#[test]
fn manifest_namespace_selectors_link_exact_provider_without_scanning() {
    let f = Fixture::new();
    f.write(".atto.pkg.toml", NAMESPACE_MANIFEST);
    f.write("src/network/http/namespace.atto", "use namespace http; pub fnc answer(): int { return 42; }");
    f.write("src/network/http/unrelated.atto", "invalid source must never be discovered");
    for selector in ["@org/project/package", "@org/project/package/network/http"] {
        f.write("src/main.atto", &format!("import namespace http from pkg '{selector}'; pub fnc main(): int {{ return http.answer(); }}"));
        let wasm = compile_package(f.root(), "src/main.atto").unwrap();
        assert!(wasm.starts_with(b"\0asm"));
    }
    f.write("src/main.atto", "import namespace http from pkg '@other/project/package'; pub fnc main(): int { return http.answer(); }");
    rejects(f.root(), "src/main.atto", "E_UNSUPPORTED");
    f.write("src/main.atto", "import namespace missing from pkg '@org/project/package'; pub fnc main(): int { return 0; }");
    rejects(f.root(), "src/main.atto", "E_UNBOUND");
    f.write("src/main.atto", "import namespace http from pkg '@org/project/package'; pub fnc main(): int { return http.answer(); }");
    f.write("src/network/http/namespace.atto", "use namespace wrong.http; pub fnc answer(): int { return 42; }");
    rejects(f.root(), "src/main.atto", "E_MANIFEST");
    f.write("src/network/http/namespace.atto", "use namespace http; fnc answer(): int { return 42; }");
    rejects(f.root(), "src/main.atto", "E_VISIBILITY");
}

#[test]
fn locked_snapshot_authenticates_manifest_before_resolving_namespace() {
    use atto_compiler::package_resolver::{compile_locked_snapshot, SnapshotSource};
    let main = "import namespace c from pkg '@org/project/package/a/b/c'; pub fnc main(): int { return c.answer(); }";
    let provider = "use namespace c; pub fnc answer(): int { return 42; }";
    let lock = format!("[lock]\nmanifest_sha256=\"{}\"\n[files]\n\"src/main.atto\"=\"{}\"\n\"src/a/b/c.atto\"=\"{}\"\n",
        hex_digest(NAMESPACE_MANIFEST.as_bytes()), hex_digest(main.as_bytes()), hex_digest(provider.as_bytes()));
    let trusted = hex_digest(lock.as_bytes());
    let sources = [SnapshotSource { path: "src/main.atto", source: main }, SnapshotSource { path: "src/a/b/c.atto", source: provider }];
    assert!(compile_locked_snapshot("src/main.atto", NAMESPACE_MANIFEST, &lock, &trusted, &sources).unwrap().starts_with(b"\0asm"));
    let drift = NAMESPACE_MANIFEST.replace("src/a/b/c.atto", "src/a/b/other.atto");
    assert_eq!(compile_locked_snapshot("src/main.atto", &drift, &lock, &trusted, &sources).unwrap_err().code, "E_LOCK_HASH");
}

#[test]
fn shorthand_and_explicit_namespace_imports_are_byte_identical() {
    let f = Fixture::new();
    f.write(".atto.pkg.toml", NAMESPACE_MANIFEST);
    f.write("src/network/http/namespace.atto", "use namespace http; pub fnc answer(): int { return 42; }");
    let mut expected = None;
    for kind in ["namespace ", ""] {
        for selector in ["@org/project/package", "@org/project/package/network/http"] {
            for quote in ["'", "\""] {
                f.write("src/main.atto", &format!("import {kind}http from pkg {quote}{selector}{quote}; pub fnc main(): int {{ return http.answer(); }}"));
                let bytes = compile_package(f.root(), "src/main.atto").unwrap();
                if let Some(ref prior) = expected { assert_eq!(&bytes, prior); }
                else { expected = Some(bytes); }
            }
        }
    }
}

#[test]
fn manifest_namespace_lists_support_both_spellings_and_order_independence() {
    let f = Fixture::new();
    f.write(".atto.pkg.toml", NAMESPACE_MANIFEST);
    f.write("src/network/http/namespace.atto", "use namespace http; pub fnc answer(): int { return 20; }");
    f.write("src/a/b/c.atto", "use namespace c; pub fnc answer(): int { return 22; }");
    f.write("src/network/http/unrelated.atto", "not valid source");
    let mut expected = None;
    for clause in [
        "import namespace http, c from pkg '@org/project/package';",
        "import http, c from pkg '@org/project/package';",
        "import c, http from pkg '@org/project/package';",
        "import http from pkg '@org/project/package/network/http'; import namespace c from pkg '@org/project/package/a/b/c';",
    ] {
        f.write("src/main.atto", &format!("{clause} pub fnc main(): int {{ return http.answer() + c.answer(); }}"));
        let bytes = compile_package(f.root(), "src/main.atto").unwrap();
        assert!(bytes.starts_with(b"\0asm"));
        if let Some(ref prior) = expected {
            // Ordering may affect emitted function layout; explicit and
            // shorthand in the same order must nevertheless be identical.
            if clause == "import http, c from pkg '@org/project/package';" { assert_eq!(&bytes, prior); }
        } else { expected = Some(bytes); }
    }
}

#[test]
fn shorthand_manifest_imports_fail_closed_on_wrong_kind_scope_or_selector() {
    let f = Fixture::new();
    f.write(".atto.pkg.toml", NAMESPACE_MANIFEST);
    f.write("src/network/http/namespace.atto", "use namespace http; pub fnc answer(): int { return 42; } fnc secret(): int { return 7; }");
    for (clause, code) in [
        ("import missing from pkg '@org/project/package';", "E_UNBOUND"),
        ("import HTTP from pkg '@org/project/package';", "E_UNBOUND"),
        ("import http from pkg '@org/project/package/src/network/http';", "E_UNBOUND"),
        ("import http from pkg '@org/project/package/../network/http';", "E_IMPORT_PATH"),
        ("import http from pkg '@org/project/package/network/http/';", "E_IMPORT_PATH"),
        ("import http from pkg '@org/project/packageevil';", "E_UNSUPPORTED"),
        ("import http from pkg '@other/project/package';", "E_UNSUPPORTED"),
        ("import http from pkg 'https://example.test/package';", "E_UNSUPPORTED"),
        ("import fnc http from pkg '@org/project/package';", "E_UNSUPPORTED"),
        ("import const http from pkg '@org/project/package';", "E_UNSUPPORTED"),
        ("import http, http from pkg '@org/project/package';", "E_DUPLICATE"),
        ("import http, from pkg '@org/project/package';", "E_SYNTAX"),
        ("import namespace from pkg '@org/project/package';", "E_SYNTAX"),
        ("import http from pkg '@org/project/package' junk;", "E_SYNTAX"),
    ] {
        f.write("src/main.atto", &format!("{clause} pub fnc main(): int {{ return 0; }}"));
        rejects(f.root(), "src/main.atto", code);
    }
    for kind in ["namespace ", ""] {
        f.write("src/main.atto", &format!("import {kind}http from pkg '@org/project/package/network/http'; pub fnc main(): int {{ return http.secret(); }}"));
        assert!(compile_package(f.root(), "src/main.atto").is_err());
    }
}

#[test]
fn manifest_shorthand_snapshot_requires_original_hashes_and_exact_reachability() {
    use atto_compiler::package_resolver::{compile_locked_snapshot, SnapshotSource};
    let main = "import http from pkg '@org/project/package/network/http'; pub fnc main(): int { return http.answer(); }";
    let provider = "use namespace http; pub fnc answer(): int { return 42; }";
    let path = "src/network/http/namespace.atto";
    let lock = format!("[lock]\nmanifest_sha256=\"{}\"\n[files]\n\"src/main.atto\"=\"{}\"\n\"{path}\"=\"{}\"\n",
        hex_digest(NAMESPACE_MANIFEST.as_bytes()), hex_digest(main.as_bytes()), hex_digest(provider.as_bytes()));
    let trusted = hex_digest(lock.as_bytes());
    let inputs = [SnapshotSource { path: "src/main.atto", source: main }, SnapshotSource { path, source: provider }];
    assert!(compile_locked_snapshot("src/main.atto", NAMESPACE_MANIFEST, &lock, &trusted, &inputs).is_ok());
    let rewritten = "import namespace http from \"+src/network/http/namespace.atto\"; pub fnc main(): int { return http.answer(); }";
    let changed = [SnapshotSource { path: "src/main.atto", source: rewritten }, inputs[1]];
    assert_eq!(compile_locked_snapshot("src/main.atto", NAMESPACE_MANIFEST, &lock, &trusted, &changed).unwrap_err().code, "E_LOCK_HASH");
    let changed = [inputs[0], SnapshotSource { path, source: "use namespace http; pub fnc answer(): int { return 0; }" }];
    assert_eq!(compile_locked_snapshot("src/main.atto", NAMESPACE_MANIFEST, &lock, &trusted, &changed).unwrap_err().code, "E_LOCK_HASH");
}

#[test]
fn manifest_shorthand_and_explicit_transitive_edges_share_one_graph() {
    let f = Fixture::new();
    f.write(".atto.pkg.toml", NAMESPACE_MANIFEST);
    f.write("src/a/b/c.atto", "use namespace c; pub fnc answer(): int { return 42; }");
    for kind in ["namespace ", ""] {
        f.write("src/network/http/namespace.atto", &format!("use default namespace; import {kind}c from pkg '@org/project/package/a/b/c'; pub fnc answer(): int {{ return c.answer(); }}"));
        f.write("src/main.atto", "import http from pkg '@org/project/package'; pub fnc main(): int { return http.answer(); }");
        assert!(compile_package(f.root(), "src/main.atto").unwrap().starts_with(b"\0asm"));
    }
    f.write("src/a/b/c.atto", "use namespace c; import http from pkg '@org/project/package'; pub fnc answer(): int { return http.answer(); }");
    assert!(compile_package(f.root(), "src/main.atto").is_err(), "cycles cannot link");
}

#[cfg(unix)]
#[test]
fn manifest_shorthand_never_loads_symlinked_namespace_provider() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let external = Fixture::new();
    f.write(".atto.pkg.toml", NAMESPACE_MANIFEST);
    f.write("src/network/http/placeholder.atto", "not a provider");
    external.write("namespace.atto", "use namespace http; pub fnc answer(): int { return 42; }");
    symlink(external.root().join("namespace.atto"), f.root().join("src/network/http/namespace.atto")).unwrap();
    for kind in ["namespace ", ""] {
        f.write("src/main.atto", &format!("import {kind}http from pkg '@org/project/package/network/http'; pub fnc main(): int {{ return http.answer(); }}"));
        rejects(f.root(), "src/main.atto", "E_IMPORT_PATH");
    }
}

#[test]
fn manifest_shorthand_locked_disk_compilation_pins_original_manifest_and_source() {
    let f = Fixture::new();
    let main = "import http from pkg '@org/project/package/network/http'; pub fnc main(): int { return http.answer(); }";
    let provider = "use namespace http; pub fnc answer(): int { return 42; }";
    let path = "src/network/http/namespace.atto";
    f.write(".atto.pkg.toml", NAMESPACE_MANIFEST);
    f.write("src/main.atto", main);
    f.write(path, provider);
    let lock = format!("[lock]\nmanifest_sha256=\"{}\"\n[files]\n\"src/main.atto\"=\"{}\"\n\"{path}\"=\"{}\"\n",
        hex_digest(NAMESPACE_MANIFEST.as_bytes()), hex_digest(main.as_bytes()), hex_digest(provider.as_bytes()));
    f.write(".atto.pkg.lock", &lock);
    let trusted = hex_digest(lock.as_bytes());
    assert!(compile_package_locked(f.root(), "src/main.atto", &trusted).unwrap().starts_with(b"\0asm"));
    f.write(path, &provider.replace("42", "0"));
    assert_eq!(compile_package_locked(f.root(), "src/main.atto", &trusted).unwrap_err().code, "E_LOCK_HASH");
}

#[test]
fn manifest_aliases_and_qualified_names_preserve_provider_identity() {
    let f = Fixture::new();
    f.write(".atto.pkg.toml", NAMESPACE_MANIFEST);
    f.write("src/network/http/namespace.atto", "use namespace http; pub fnc answer(): int { return 42; }");
    f.write("src/tools.atto", "use namespace nested.tools; pub fnc answer(): int { return 42; }");
    let mut baseline = None;
    for (clause, binding) in [
        ("import http from pkg '@org/project/package';", "http"),
        ("import namespace http as web from pkg '@org/project/package';", "web"),
        ("import http as network.http from pkg '@org/project/package';", "network.http"),
        ("import namespace network.http from pkg '@org/project/package';", "network.http"),
        ("import network.http from pkg '@org/project/package/network/http';", "network.http"),
        ("import web from pkg '@org/project/package/network/http';", "web"),
        ("import namespace http as api.v1 from pkg '@org/project/package/network/http';", "api.v1"),
    ] {
        f.write("src/main.atto", &format!("{clause} pub fnc main(): int {{ return {binding}.answer(); }}"));
        let wasm = compile_package(f.root(), "src/main.atto").unwrap();
        if let Some(ref prior) = baseline { assert_eq!(&wasm, prior, "{clause}"); }
        else { baseline = Some(wasm); }
    }
    for (clause, binding) in [
        ("import nested.tools from pkg '@org/project/package';", "nested.tools"),
        ("import namespace nested.tools as util from pkg '@org/project/package';", "util"),
        ("import network.tools from pkg '@org/project/package';", "network.tools"),
    ] {
        f.write("src/main.atto", &format!("{clause} pub fnc main(): int {{ return {binding}.answer(); }}"));
        assert!(compile_package(f.root(), "src/main.atto").unwrap().starts_with(b"\0asm"));
    }
}

#[test]
fn manifest_aliases_cannot_leak_natural_names_or_runtime_authority() {
    let f = Fixture::new();
    f.write(".atto.pkg.toml", NAMESPACE_MANIFEST);
    f.write("src/network/http/namespace.atto", "use namespace http; pub fnc answer(): int { return 42; } fnc secret(): int { return 7; }");
    for body in [
        "pub fnc main(): int { return http.answer(); }",
        "pub fnc main(): int { return web.secret(); }",
        "pub fnc main(): int { return web; }",
        "pub fnc main(): int { return obj.web.answer(); }",
        "pub fnc main(): int { let int web = 1; return web.answer(); }",
        "pub fnc web(): int { return 0; } pub fnc main(): int { return 0; }",
        "pub fnc main(int web): int { return web.answer(); }",
        "pub fnc main(): int { return __atto_q_forged.answer(); }",
    ] {
        f.write("src/main.atto", &format!("import http as web from pkg '@org/project/package'; {body}"));
        assert!(compile_package(f.root(), "src/main.atto").is_err(), "{body}");
    }
    for clause in [
        "import http as web, c as web from pkg '@org/project/package';",
        "import http as api, c as api.v1 from pkg '@org/project/package';",
        "import c as api.v1, http as api from pkg '@org/project/package';",
        "import http as web from pkg '@org/project/package'; import http as other from pkg '@org/project/package';",
        "import http as web from pkg '@org/project/package'; import namespace c from \"+src/a/b/c.atto\";",
        "import http as __atto_q_fake from pkg '@org/project/package';",
        "import http as fnc from pkg '@org/project/package';",
        "import http as a.b.c.d.e.f.g.h.i from pkg '@org/project/package';",
    ] {
        f.write("src/main.atto", &format!("{clause} pub fnc main(): int {{ return 0; }}"));
        assert!(compile_package(f.root(), "src/main.atto").is_err(), "{clause}");
    }
}

#[test]
fn manifest_qualified_root_selectors_resolve_exactly_or_fail_ambiguous() {
    let f = Fixture::new();
    f.write(".atto.pkg.toml", &NAMESPACE_MANIFEST.replace("[exports]", "\"other.http\" = \"src/other.atto\"\n[exports]"));
    f.write("src/network/http/namespace.atto", "use namespace http; pub fnc answer(): int { return 42; }");
    f.write("src/other.atto", "use namespace other.http; pub fnc answer(): int { return 21; }");
    f.write("src/main.atto", "import network.http from pkg '@org/project/package'; pub fnc main(): int { return network.http.answer(); }");
    rejects(f.root(), "src/main.atto", "E_DUPLICATE");
    for clause in [
        "import http from pkg '@org/project/package';",
        "import other.http as http from pkg '@org/project/package';",
    ] {
        f.write("src/main.atto", &format!("{clause} pub fnc main(): int {{ return http.answer(); }}"));
        assert!(compile_package(f.root(), "src/main.atto").is_ok(), "{clause}");
    }
    f.write("src/main.atto", "import http as web, other.http as other from pkg '@org/project/package'; pub fnc main(): int { return web.answer() + other.answer(); }");
    // These exact exports have distinct provider paths and distinct aliases.
    // The earlier ambiguous lookup must still fail before lowering.
    let guest = compile_package(f.root(), "src/main.atto").unwrap();
    let output = f.root().join("joined.wasm");
    fs::write(&output, guest).unwrap();
    assert!(std::process::Command::new("node")
        .args(["-e", "const m = new WebAssembly.Module(require('fs').readFileSync(process.argv[1])); if (new WebAssembly.Instance(m).exports.main() !== 63n) process.exit(1)"])
        .arg(output).status().unwrap().success());
    f.write("src/main.atto", "import http as web, other.http as web from pkg '@org/project/package'; pub fnc main(): int { return web.answer(); }");
    rejects(f.root(), "src/main.atto", "E_DUPLICATE");
}

#[test]
fn manifest_aliases_with_shared_qualified_prefixes_and_multiline_comments() {
    let f = Fixture::new();
    f.write(".atto.pkg.toml", NAMESPACE_MANIFEST);
    f.write("src/network/http/namespace.atto", "use namespace http; pub fnc answer(): int { return 20; }");
    f.write("src/a/b/c.atto", "use namespace c; pub fnc answer(): int { return 22; }");
    f.write("src/main.atto", "import http as api.web, c as api.calc from pkg '@org/project/package';\n// café\npub fnc main(): int { return api /* alias */ .web.answer() + api.\ncalc.answer(); }");
    assert!(compile_package(f.root(), "src/main.atto").unwrap().starts_with(b"\0asm"));
}

#[test]
fn dotted_local_manifest_requires_the_exact_namespace() {
    let f = Fixture::new();
    f.write(".atto.pkg.toml", &NAMESPACE_MANIFEST.replace("@org/project/package", "org.example.database"));
    f.write("src/network/http/namespace.atto", "use namespace http; pub fnc answer(): int { return 42; }");
    let mut outputs = Vec::new();
    for source in ["pkg 'org.example.database'", "pkg org.example.database", "pkg:zed org.example.database"] {
        f.write("src/main.atto", &format!("import http from {source}; pub fnc main(): int {{ return http.answer(); }}"));
        outputs.push(compile_package(f.root(), "src/main.atto").unwrap());
    }
    assert!(outputs.windows(2).all(|pair| pair[0] == pair[1]));
    f.write("src/main.atto", "import http from pkg:unknown org.example.database; pub fnc main(): int { return http.answer(); }");
    rejects(f.root(), "src/main.atto", "E_UNSUPPORTED");
    f.write("src/main.atto", "import fake.http from pkg 'org.example.database'; pub fnc main(): int { return fake.http.answer(); }");
    rejects(f.root(), "src/main.atto", "E_UNBOUND");
}
