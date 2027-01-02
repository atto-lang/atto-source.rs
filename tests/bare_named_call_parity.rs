//! Exercise the production parser, checked binder and Wasm emitter together.
use atto_compiler::compile;

fn equivalent(src: &str, bare: &str, standard: &str) {
    let build = |call: &str| {
        let text = src.replace("CALL", call);
        compile(&text).unwrap_or_else(|e| panic!("{text}: {e}"))
    };
    assert_eq!(build(bare), build(standard), "{bare}");
}

const PREFIX: &str = "fnc four(): int {return 4;}
    fnc f(int a, int b): int { return a*10+b; }
    pub fnc main(): int {val a=4; val b=2; return CALL
    }";

#[test]
fn positional_prefix_and_grouped_named_calls() {
    for (bare, standard) in [
        ("f a :b", "f(a,b);"),
        ("f four() b: 2", "f(four(),2);"),
        ("f a+1-1 b=2", "f(a+1-1,2);"),
        ("f a: (f a=0 b: 4) :b", "f(f(0,4),b);"),
        ("f a=(f a=0 b=4) b: (f a=0 b=2)", "f(f(0,4),f(0,2));"),
    ] {
        equivalent(PREFIX, bare, standard);
    }
}

#[test]
fn labels_follow_receiver_and_constructor_declarations() {
    let src = "define class Sample as final int total;
        constructor(int seed) {self.total=seed;}
        pub add(int delta):int {return self.total+delta;} end
        pub fnc main(): int {val seed=40; val c=CALL
            return c.add delta=2
        }";
    equivalent(src, "new Sample :seed", "new Sample(seed);");
    equivalent(src, "Sample::new seed: 40", "new Sample(40);");
    equivalent(src, "new Sample\n                seed=40", "new Sample(40);");
    let ordinary = src.replace("CALL", "new Sample(seed);").replace("c.add delta=2", "CALL");
    equivalent(&ordinary, "c.add delta=2", "c.add(2);");
    for invalid in ["new Sample total=40", "new Sample seed=1 seed=2", "new Sample\n    seed=40"] {
        assert!(compile(&src.replace("CALL", invalid)).is_err(), "{invalid}");
    }
}

#[test]
fn generic_single_argument_forms_preserve_runtime_read() {
    let src = "fnc id<T>(T item): T {return item;}
        pub fnc main(): int {val item=42;return CALL
        }";
    equivalent(src, "id :item", "id(:item);");
    equivalent(src, "id item: 42", "id(item: 42);");
    equivalent(src, "id item=42", "id(item=42);");
    for invalid in ["id :missing", "id unknown=42", "id item=42 item: 1"] {
        assert!(compile(&src.replace("CALL", invalid)).is_err(), "{invalid}");
    }
}

#[test]
fn omitted_parameters_use_declaration_defaults() {
    for params in ["int a? = 4, int b", "bool ok? = true, int b", "string host? = \"api.com\", int b"] {
        let src = format!("fnc f({params}): int {{return b;}} pub fnc main(): int {{ val b=42; return CALL\n}}");
        equivalent(&src, "f :b", "f(b: b);");
    }
    let src = "fnc f(int a, int b? = 2): int {return a*10+b;} pub fnc main(): int {return CALL
    }";
    equivalent(src, "f a=4", "f(4);");
}

#[test]
fn specific_label_diagnostics() {
    for (call, code) in [
        ("f a=4 :a", "E_NAMED_DUPLICATE"),
        ("f a: 4 unknown=2", "E_NAMED_UNKNOWN"),
        ("f a=4", "E_NAMED_MISSING"),
        ("f a: 4 2", "E_NAMED_ORDER"),
    ] {
        assert_eq!(compile(&PREFIX.replace("CALL", call)).unwrap_err().code, code, "{call}");
    }
}

#[test]
fn multi_generic_inference_binds_witnesses_by_parameter_name() {
    let src = "fnc pick<T,U>(T first, U second): U {return second;}
        pub fnc main(): int {val first=\"api.com\"; val second=443; return CALL
        }";
    for (bare, control) in [
        ("pick second: 443 first=\"api.com\"", "pick(second:443,first=\"api.com\");"),
        ("pick first=\"api.com\" second: 443", "pick(\"api.com\",443);"),
        ("pick :second :first", "pick(:second,:first);"),
        ("pick :second first=true", "pick(second=second,first:true);"),
    ] {
        equivalent(src, bare, control);
    }
    for invalid in [
        "pick first=42 first=true",
        "pick :first",
        "pick second=443 other=true",
        "pick first=443 second=\"wrong\"",
        "pick second=443first=true",
    ] {
        assert!(compile(&src.replace("CALL", invalid)).is_err(), "{invalid}");
    }
}
