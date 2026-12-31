use atto_compiler::{compile, compile_js};

fn reject(source: &str, code: &str) {
    for err in [
        compile(source).unwrap_err(),
        compile_js(source).unwrap_err(),
    ] {
        assert_eq!(err.code, code, "{source}: {}", err.message);
    }
}

#[test]
fn nested_owner_and_independent_method_variables() {
    let source = "define struct Box<T>{T x;}
        define struct Pair<U>{Box<U> item;} with {
            mtd pick<X,Y>(X x,Y y):Y{return y;}
        }
        fnc main():int{
            const Pair<bool> p=Pair<bool>::make{Box<bool>::make{false}};
            return p.pick(true,42);
        }";
    assert_eq!(compile(source).unwrap(), compile(source).unwrap());
    compile_js(source).unwrap();
    reject(
        &source.replace("Box<bool>::make{false}", "Box<int>::make{0}"),
        "E_TYPE",
    );
}

#[test]
fn reject_collisions_in_either_order_and_unused_specializations() {
    let left = "mtd pick<T>(T x,int y):int{return y;}";
    let right = "mtd pick<T>(bool x,T y):int{return 1;}";
    for (a, b) in [(left, right), (right, left)] {
        reject(
            &format!("define struct A {{int n;}} with {{{a}{b}}} fnc main():int{{return 0;}}"),
            "E_DUPLICATE",
        );
    }
    reject(
        "define struct A<T>{int n;} with {
        constructor(T x){self.n=1;} constructor(bool y){self.n=2;}
    } fnc main():int{const A<int> x=A<int>::make(0);return x.n;}",
        "E_DUPLICATE",
    );
}

#[test]
fn reject_invalid_parameters_and_bound_expansion() {
    for (params, code) in [
        ("T,T", "E_TYPE"),
        ("T,U", "E_TYPE"),
        ("T,U,V", "E_SOURCE_LIMIT"),
    ] {
        reject(&format!("define struct A {{int n;}} with {{mtd f<{params}>(T x):T{{return x;}}}} fnc main():int{{return 0;}}"), code);
    }
    let owners = (0..9)
        .map(|n| format!("define struct A{n}<T>{{T n;}}"))
        .collect::<Vec<_>>()
        .join("");
    reject(&(owners + "fnc main():int{return 0;}"), "E_SOURCE_LIMIT");
}

#[test]
fn scalar_box_requires_an_explicit_generic_value_declaration() {
    for declaration in [
        "define struct A { Box<int> value; }",
        "define struct Box { int value; }",
        "define struct Arc<T> { T value; }",
        "define struct Mutex<T> { T value; }",
    ] {
        reject(&format!("{declaration} fnc main():int {{ return 0; }}"), "E_UNSUPPORTED_TYPE");
    }
}
