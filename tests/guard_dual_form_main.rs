use atto_compiler::compile;

#[test]
fn guard_dual_forms_and_lazy_comma() {
    for source in [
        "pub fnc main():int{guard true,true else return 1; end return 42;}",
        "pub fnc main():int{guard true,true {return 1;} return 42;}",
        "fnc boom(int x):bool{return x+1>0;} pub fnc main():int{guard false,boom(9223372036854775807) else return 42; end return 1;}",
        "pub fnc main():int{if true then guard true {return 1;} else return 2; fi return 42;}",
    ] { assert!(compile(source).is_ok(), "{source}"); }
}
#[test]
fn guard_fail_closed() {
    for source in [
        "pub fnc main():int{guard false,1 else return 1; end return 42;}",
        "pub fnc main():int{guard false else val int x=1; end return 42;}",
        "pub fnc main():int{guard false {throw Error(\"bad\");} return 42;}",
        "pub fnc main():int{loop {guard false {break; return 1;}} return 42;}",
    ] { assert!(compile(source).is_err(), "{source}"); }
}

/// atto-spec chapter 29: break and continue may end a guard inside a loop.
#[test]
fn guard_accepts_loop_exits_only_around_the_guard() {
    let code = |source: &str| compile(source).err().map(|e| e.code.to_string());
    for (open, close) in [("{", "}"), ("else", "end")] {
        for jump in ["break;", "continue;"] {
            let inside = format!("pub fnc main(): int {{ loop {{ guard true {open} {jump} {close} return 42; }} return 0; }}");
            assert_eq!(code(&inside), None, "{inside}");
            let mixed = format!("pub fnc main(): int {{ loop {{ guard true {open} if true {{ return 1; }} else {{ {jump} }} {close} return 42; }} return 0; }}");
            assert_eq!(code(&mixed), None, "{mixed}");
            let outside = format!("pub fnc main(): int {{ guard true {open} {jump} {close} return 42; }}");
            assert_eq!(code(&outside).as_deref(), Some("E_LOOP"), "{outside}");
            let inner = format!("pub fnc main(): int {{ loop {{ guard true {open} loop {{ {jump} }} {close} return 42; }} return 0; }}");
            assert_eq!(code(&inner).as_deref(), Some("E_GUARD"), "{inner}");
            let dead = format!("pub fnc main(): int {{ loop {{ guard true {open} {jump} return 1; {close} return 42; }} return 0; }}");
            assert_eq!(code(&dead).as_deref(), Some("E_GUARD"), "{dead}");
        }
    }
}
