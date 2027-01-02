use atto_compiler::{check_hosted_ir, ast::Type};

#[test]
fn ordinary_array_ir_and_library_calls_keep_their_types() {
    let p = check_hosted_ir(r#"
        import module fp64_storage from core.fp64_storage;
        fnc first(Array<float> x): float { return x[0]; }
        pub fnc main(): int {
          val a = [1.25];
          if fp64_storage.fp64_storage_fits(a.size, 8) && first(a) eq 1.25 do return 42; fi
          return 0;
        }"#).unwrap();
    assert!(p.heap && p.imports.is_empty());
    assert_eq!(p.funcs[p.main as usize].ret, Type::Int);
    assert!(p.funcs.iter().any(|f| f.ret == Type::Float && f.name == "first"));
}

#[test]
fn no_specialized_backend_or_ownership_bypass() {
    for (code, input) in [
        ("E_MOVED", "pub fnc main(): int { let a = [1.0]; let b = a; return a.size + b.size; }"),
        ("E_BORROW", "fnc f(mut Array<float> a, Array<float> b): void { a[0] = b[0]; } pub fnc main(): int { val a = [1.0]; f(borrow! a, a); return 0; }"),
        ("E_CHECKED_IR_PROFILE", "pub fnc main(): int { stdio.println(123); return 42; }"),
        ("E_CHECKED_IR_PROFILE", "pub fnc main(): int { val Array<float> a = [1.0]; a[0] = 2.0; return 42; }"),
    ] {
        assert_eq!(check_hosted_ir(input).err().expect("must reject").code, code);
    }
}
