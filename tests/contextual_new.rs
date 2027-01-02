//! Typed-local contextual new must use the existing reference allocation path.
const EXPLICIT: &str = r#"
define class Point as
    pub final int x;
    pub final int y;
    constructor(int a, int b) {
        self.x = a;
        self.y = b;
    }
    pub sum(): int { return self.x + self.y; }
end
pub fnc main(): int {
    let p: Point = new Point(40, 2);
    return p.sum();
}
"#;
#[test]
fn contextual_new_reuses_existing_checked_constructor_and_emitter() {
    let explicit = atto_compiler::compile(EXPLICIT).expect("existing constructor");
    let contextual = EXPLICIT.replace("new Point(40, 2)", "new {x:40,y:2}");
    assert_eq!(atto_compiler::compile(&contextual).expect("contextual constructor"), explicit);
    let reordered = contextual.replace("x:40,y:2", "y:2,x:40");
    assert_eq!(atto_compiler::compile(&reordered).expect("inert reordered fields"), explicit);
    let type_first = contextual.replace("p: Point", "Point p");
    assert_eq!(atto_compiler::compile(&type_first).expect("type-first constructor"), explicit);
}
#[test]
fn contextual_new_rejects_unproved_categories_and_fields() {
    let good = EXPLICIT.replace("new Point(40, 2)", "new {x:40,y:2}");
    for bad in [
        good.replace("p: Point", "p"),
        good.replace("x:40,y:2", "x:40"),
        good.replace("x:40,y:2", "x:40,x:2"),
        good.replace("x:40,y:2", "x:40,z:2"),
        good.replace("x:40,y:2", "x:true,y:2"),
        good.replace("x:40,y:2", "x:40,y:2,z:3"),
        good.replace("pub final int x", "private final int x"),
        good.replace("self.x = a;", "self.x = a + 1;"),
        good.replace("new {x:40,y:2}", "new {x:40,y:2} with actor_heap"),
    ] {
        assert!(atto_compiler::compile(&bad).is_err(), "{bad}");
    }
}

#[test]
fn reordered_expressions_use_nonlexable_typed_temporaries_in_source_order() {
    use atto_compiler::{ast::{ExprKind, Stmt, Type}, lexer, parser::Parser};
    let source = EXPLICIT.replace("new Point(40, 2)", "new {y:1+1,x:39+1}");
    let parsed = Parser::new(lexer::lex(&source).unwrap()).parse_program().unwrap();
    let main = parsed.funcs.iter().find(|f| f.name == "main").unwrap();
    let Stmt::Bind { name: first, ty: Some(Type::Int), init: first_init, .. } = &main.body[0] else { panic!("first temp"); };
    let Stmt::Bind { name: second, ty: Some(Type::Int), init: second_init, .. } = &main.body[1] else { panic!("second temp"); };
    assert!(first.starts_with('\0') && second.starts_with('\0') && first != second);
    assert!(matches!(&first_init.kind, ExprKind::Binary(..)));
    assert!(matches!(&second_init.kind, ExprKind::Binary(..)));
    let Stmt::Bind { init, .. } = &main.body[2] else { panic!("final binding"); };
    let ExprKind::New(_, args) = &init.kind else { panic!("ordinary new"); };
    assert!(matches!(&args[0].kind, ExprKind::Var(n) if n == second));
    assert!(matches!(&args[1].kind, ExprKind::Var(n) if n == first));
    assert!(atto_compiler::compile(&source).is_ok());
    assert!(atto_compiler::compile(&source.replace("y:1+1", "y:true")).is_err());
}

/// atto-spec chapter 28, "Owner-approved constructor field lifecycle": a
/// constructor may give `let`, `val` and `final` fields their first value, and
/// a declaration initializer already is one.
#[test]
fn contextual_new_names_exactly_the_fields_that_the_constructor_takes() {
    let class = |x: &str, y: &str, extra: &str, construct: &str| format!("
define class Point as
    pub {x} x;
    pub {y} y;
    {extra}
    constructor(int a, int b) {{ self.x = a; self.y = b; }}
    pub sum(): int {{ return self.x + self.y; }}
end
pub fnc main(): int {{ val Point p = {construct}; return p.sum(); }}
");
    let same = |x: &str, y: &str, extra: &str| {
        let source = |construct| atto_compiler::compile(&class(x, y, extra, construct));
        let explicit = source("new Point(40, 2)").expect("ordinary constructor");
        for construct in ["new {x: 40, y: 2}", "new {y: 2, x: 40}"] {
            assert_eq!(source(construct).unwrap_or_else(|e| panic!("{x}, {y}, {extra}: {e}")), explicit);
        }
    };
    for (x, y) in [("let int", "let int"), ("val int", "val int"), ("let int", "final int"), ("int", "val int")] {
        same(x, y, "");
    }
    for extra in ["pub let int count = 7;", "pub val bool on = true;", "pub final int top = 9;",
        "pub final String name = \"p\";"] {
        same("final int", "let int", extra);
        for construct in ["new {x: 40, y: 2, count: 1}", "new {x: 40, y: 2, top: 1}", "new {x: 40}"] {
            assert!(atto_compiler::compile(&class("final int", "let int", extra, construct)).is_err(),
                "{extra} {construct}");
        }
    }
    let error = atto_compiler::compile(&class("let int", "let int", "pub let int count = 7;",
        "new {x: 40, count: 2}")).unwrap_err();
    assert_eq!(error.code, "E_CONTEXTUAL_NEW");
    assert!(error.to_string().contains("'count'"), "{error}");
}

/// What the spec leaves open stays refused: a field that the constructor sets
/// by itself, a declared value that it replaces, and a private field.
#[test]
fn contextual_new_still_needs_a_constructor_that_only_copies_its_parameters() {
    for (fields, constructor) in [
        ("pub final int x; pub final int y;", "constructor(int a) { self.x = a; self.y = 0; }"),
        ("pub final int x; pub let int y = 1;", "constructor(int a) { self.x = a; self.y = 2; }"),
        ("pub final int x; private let int y = 1;", "constructor(int a) { self.x = a; }"),
        ("pub let int y = 1;", "constructor() { }"),
    ] {
        let given = if fields.contains(" x;") { "x: 40" } else { "" };
        let source = format!("define class Point as {fields} {constructor} end\npub fnc main(): int {{ val Point p = new {{{given}}}; return 0; }}\n");
        assert_eq!(atto_compiler::compile(&source).unwrap_err().code, "E_CONTEXTUAL_NEW", "{source}");
    }
}
