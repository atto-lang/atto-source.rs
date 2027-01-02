//! Typed cross-file linking (atto-spec typed-linked-ir-v1, stdlib parity
//! roadmap v2 §4): importer bodies are checked against imported signatures,
//! every import form resolves, and edits re-check only what they affect.
use atto_compiler::linker::{compile_linked, plan_recheck, unit_interfaces, LinkUnit};

const LIB: &str = "export pub module Lib;
define module Lib as
  pub define class Point as
    pub int x: 42;
  end
  pub fnc origin(): Point { return new Point(); }
  pub fnc twice(int x): int { return x * 2; }
  pub fnc find(int x): Option<int> { if x > 0 then return Some(x); fi return None; }
end
";

const ROOT_LIB: &str = "pub fnc twice(int x): int { return x * 2; }\n";

fn link(lib: &str, main: &str) -> Result<Vec<u8>, String> {
    let units = [
        LinkUnit { path: "src/main.atto", package: "app", source: main },
        LinkUnit { path: "src/lib.atto", package: "app", source: lib },
    ];
    compile_linked("src/main.atto", &units).map_err(|d| format!("{} {}", d.code, d.message))
}

fn accepts(lib: &str, main: &str) {
    if let Err(e) = link(lib, main) {
        panic!("expected to link:\n{main}\nerror: {e}");
    }
}

fn rejects(lib: &str, main: &str, expected: &str) {
    match link(lib, main) {
        Ok(_) => panic!("expected rejection:\n{main}"),
        Err(e) => assert!(e.contains(expected), "expected '{expected}' in: {e}"),
    }
}

#[test]
fn scalar_and_option_signatures_are_checked_across_files() {
    accepts(LIB, "import module Lib from \"./lib.atto\";\npub fnc main(): int { return Lib.twice(21); }\n");
    accepts(LIB, "import module Lib from \"./lib.atto\";\npub fnc main(): int { return match Lib.find(42) over on Some(v) -> v, on None -> 0, end; }\n");
    rejects(LIB, "import module Lib from \"./lib.atto\";\npub fnc main(): int { return Lib.twice(true); }\n",
        "argument 1 of 'Lib.twice' has type bool");
    rejects(LIB, "import module Lib from \"./lib.atto\";\npub fnc main(): int { return Lib.twice(1, 2); }\n",
        "'Lib.twice' takes 1 argument(s), found 2");
    rejects(LIB, "import module Lib from \"./lib.atto\";\npub fnc main(): int { let bool b = Lib.twice(1); return 0; }\n",
        "binding 'b' has type bool");
}

#[test]
fn module_classes_are_linked_as_module_qualified_types() {
    accepts(LIB, "import module Lib from \"./lib.atto\";\npub fnc main(): int { let Lib.Point p = Lib.origin(); return p.x; }\n");
    accepts(LIB, "import module Lib from \"./lib.atto\";\npub fnc main(): int { let p = new Lib.Point(); return p.x; }\n");
    rejects(LIB, "import module Lib from \"./lib.atto\";\npub fnc main(): int { let int p = Lib.origin(); return p; }\n",
        "initializer has type Lib.Point");
    let private_class = LIB.replace("pub define class Point", "define class Point")
        .replace("pub fnc origin(): Point { return new Point(); }\n", "");
    rejects(&private_class, "import module Lib from \"./lib.atto\";\npub fnc main(): int { let p = new Lib.Point(); return p.x; }\n",
        "E_PRIVATE");
}

/// An actor turn has no rule yet for an ordinary throw from a class, so no
/// import may bring one in. Each target works from `main`, which shows that
/// the refusal is about the actor.
#[test]
fn an_actor_cannot_reach_an_imported_throw() {
    const GATE: &str = "pub define class Gate as
    pub let int a = 1;
    pub pass(int n): int { if n < 0 then throw! new Error(\"negative\"); fi return n; }
  end
  pub fnc bad(int n): int { if n < 0 then throw! new Error(\"negative\"); fi return n; }
  pub fnc uses(int n): int { val g = new Gate(); return g.pass(n); }
";
    let module = format!("export pub module Lib;\ndefine module Lib as\n  {GATE}end\n");
    const MODULE: &str = "import module Lib from \"./lib.atto\";";
    for (lib, import, body, codes) in [
        (module.as_str(), MODULE, "val g = new Lib.Gate(); stdio.println(g.pass(n));", &["E_ISOLATION"][..]),
        // E_PRIVATE is about the name lookup. Should that start to work, the
        // isolation check has to refuse these.
        (module.as_str(), MODULE, "stdio.println(Lib.bad(n));", &["E_PRIVATE", "E_ISOLATION"][..]),
        (module.as_str(), MODULE, "stdio.println(Lib.uses(n));", &["E_PRIVATE", "E_ISOLATION"][..]),
        (GATE, "import class Gate from \"./lib.atto\";", "val g = new Gate(); stdio.println(g.pass(n));", &["E_ISOLATION"][..]),
        (GATE, "import fnc bad from \"./lib.atto\";", "stdio.println(bad(n));", &["E_ISOLATION"][..]),
        (GATE, "import * as lib from \"./lib.atto\";", "stdio.println(lib.uses(n));", &["E_ISOLATION"][..]),
    ] {
        accepts(lib, &format!("{import}\npub fnc main(): int {{ val int n = 1; {body} return 0; }}\n"));
        let actor = format!("{import}\ndefine actor Worker as\n  receive(ActorMail<int> mail): void {{ val int n = mail.value; {body} }}\nend\npub fnc main(): int {{ val w = spawn Worker(); w.send(1); return 0; }}\n");
        match link(lib, &actor) {
            Ok(_) => panic!("an actor reached a throw: {import} {body}"),
            Err(e) => assert!(codes.iter().any(|c| e.starts_with(c)), "{import} {body}: {e}"),
        }
    }
}

#[test]
fn every_import_form_resolves() {
    accepts(LIB, "import module Lib as L from \"./lib.atto\";\npub fnc main(): int { return L.twice(21); }\n");
    accepts(ROOT_LIB, "import * as l from \"./lib.atto\";\npub fnc main(): int { return l.twice(21); }\n");
    accepts(ROOT_LIB, "import fnc twice from \"./lib.atto\";\npub fnc main(): int { return twice(21); }\n");
    accepts(ROOT_LIB, "import fnc {twice} from \"./lib.atto\";\npub fnc main(): int { return twice(21); }\n");
    rejects(ROOT_LIB, "import fnc twice from \"./lib.atto\";\npub fnc main(): int { return twice(true); }\n",
        "has type bool");
    rejects(ROOT_LIB, "import fnc twice from \"./lib.atto\";\nfnc twice(int x): int { return x; }\npub fnc main(): int { return twice(1); }\n",
        "E_DUPLICATE");
    accepts(LIB, "import module Lib from \"../src/lib.atto\";\npub fnc main(): int { return Lib.twice(21); }\n");
    rejects(LIB, "import module Lib from \"../../lib.atto\";\npub fnc main(): int { return 0; }\n",
        "escapes the source root");
}

#[test]
fn folder_default_namespace_is_reported_for_headerless_files() {
    let units = [
        LinkUnit { path: "src/net/http/client.atto", package: "shop", source: ROOT_LIB },
        LinkUnit { path: "root.atto", package: "shop", source: ROOT_LIB },
        LinkUnit { path: "src/a.atto", package: "shop", source: "use namespace commerce.storefront;\npub fnc f(): int { return 1; }\n" },
    ];
    let interfaces = unit_interfaces(&units).unwrap();
    let ns = |path: &str| interfaces.iter().find(|u| u.path == path).unwrap().namespace.clone();
    assert_eq!(ns("src/net/http/client.atto"), "src.net.http");
    assert_eq!(ns("root.atto"), "root");
    assert_eq!(ns("src/a.atto"), "commerce.storefront");
}

#[test]
fn edits_recheck_their_namespace_and_only_affected_importers() {
    let main = "use namespace app;\nimport module Lib from \"../lib/lib.atto\";\npub fnc main(): int { return Lib.twice(21); }\n";
    let other = "use namespace tools;\npub fnc helper(): int { return 7; }\n";
    let graph = |lib: &str| -> Vec<atto_compiler::linker::UnitInterface> {
        unit_interfaces(&[
            LinkUnit { path: "src/main.atto", package: "app", source: main },
            LinkUnit { path: "lib/lib.atto", package: "lib", source: lib },
            LinkUnit { path: "tools/other.atto", package: "app", source: other },
        ]).unwrap()
    };
    let before = graph(LIB);

    let body_edit = graph(&LIB.replace("return x * 2;", "return x + x;"));
    let plan = plan_recheck(&before, &body_edit);
    assert!(!plan.namespaces.is_empty() && plan.namespaces.iter().all(|k| k.starts_with("lib#")),
        "a body edit re-checks only its own namespace: {:?}", plan.namespaces);
    let first = plan_recheck(&[], &before);
    assert_eq!(first.package_interfaces, plan.package_interfaces,
        "other packages see unchanged package interfaces after a body edit");

    let interface_edit = graph(&LIB.replace(
        "pub fnc twice(int x): int { return x * 2; }",
        "pub fnc twice(int x): int { return x * 2; }\n  pub fnc thrice(int x): int { return x * 3; }"));
    let plan = plan_recheck(&before, &interface_edit);
    assert!(plan.namespaces.contains("app#app"), "importers re-check after an interface change");
    assert!(!plan.namespaces.contains("app#tools"), "unrelated namespaces are untouched");
    assert_ne!(first.package_interfaces.get("lib"), plan.package_interfaces.get("lib"));
}


#[test]
fn module_aliases_preserve_nominal_identity_independent_of_import_order() {
    let alpha = "export pub module Alpha; define module Alpha as pub define class Point as pub int x: 42; end pub fnc origin(): Point { return new Point(); } end";
    let beta = "export pub module Beta; define module Beta as pub define class Point as pub int x: 7; end pub fnc origin(): Point { return new Point(); } end";
    let link = |header: &str, body: &str| {
        let root = format!("{header} pub fnc main(): int {{ {body} }}");
        compile_linked("src/main.atto", &[
            LinkUnit { path: "src/main.atto", package: "app", source: &root },
            LinkUnit { path: "src/alpha.atto", package: "app", source: alpha },
            LinkUnit { path: "src/beta.atto", package: "app", source: beta },
        ])
    };
    for header in [
        "import module Alpha as Beta from './alpha.atto'; import module Beta as Gamma from './beta.atto';",
        "import module Beta as Gamma from './beta.atto'; import module Alpha as Beta from './alpha.atto';",
    ] {
        assert!(link(header, "let Beta.Point p = Beta.origin(); let Gamma.Point q = Gamma.origin(); return p.x+q.x;").unwrap().starts_with(b"\0asm"));
        assert!(link(header, "let Beta.Point p = Gamma.origin(); return p.x;").is_err());
    }
    assert!(link("import module Alpha as X from './alpha.atto'; import module Beta as X from './beta.atto';", "return 0;").is_err());
}
