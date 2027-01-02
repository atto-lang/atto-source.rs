use atto_compiler::{compile, compile_with_imports};
use std::{io::Write, path::Path, process::{Command, Stdio}};

#[test]
fn freestanding_guests() {
    for source in [
        include_str!("fixtures/core-alloc-std-v2/01-core-size-boundaries.atto"),
        include_str!("fixtures/core-alloc-std-v2/02-core-overflow-guards.atto"),
        include_str!("fixtures/core-alloc-std-v2/11-core-byte-bounds.atto"),
    ] {
        let wasm = compile(source).unwrap_or_else(|e| panic!("{source}: {e}"));
        let mut child = Command::new("node").args(["-e", r#"
            const assert=require('node:assert/strict');
            const mod=new WebAssembly.Module(require('node:fs').readFileSync(0));
            assert.deepEqual(WebAssembly.Module.imports(mod),[]);
            const x=new WebAssembly.Instance(mod,{}).exports;
            assert.equal(x.main(),1n);
            assert.equal(x.panic_code.value,0);
        "#]).stdin(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(&wasm).unwrap();
        assert!(child.wait().unwrap().success());
    }
}

#[test]
fn reserved_units_never_fall_back_to_files() {
    // The compiler ships this file, so the import needs no other.
    for header in [
        "import module size_math from core.size_math;",
        "import namespace size_math as sizes from core.size_math; import module size_math from core.size_math;",
    ] {
        let source = format!("{header} pub fnc main(): int {{ return 1; }}");
        compile_with_imports(&source, Path::new("main.atto"), |_| panic!("unexpected file lookup"))
            .unwrap_or_else(|err| panic!("{source}: {err}"));
    }
    for header in [
        "import namespace size_math from pkg 'core.size_math';",
        "import namespace byte_region from alloc.byte_region;",
        "import namespace byte_ops from std.byte_ops;",
    ] {
        let source = format!("{header} pub fnc main(): int {{ return 1; }}");
        let err = compile_with_imports(&source, Path::new("main.atto"), |_| panic!("unexpected file lookup")).expect_err(header);
        if header.starts_with("import namespace byte_") {
            assert_eq!(err.code, "E_IMPORT", "{source}: {err}");
        }
    }
}

#[test]
fn byte_runtime_required_before_guest_admission() {
    // Unsupported profile checks only. These are NOT receipts for the
    // expected runtime, permission, or effect outcomes of CAS-003..010.
    for source in [
        include_str!("fixtures/core-alloc-std-v2/03-alloc-zeroed-write.atto"),
        include_str!("fixtures/core-alloc-std-v2/04-alloc-immutable-negative.atto"),
        include_str!("fixtures/core-alloc-std-v2/05-alloc-bounds-negative.atto"),
        include_str!("fixtures/core-alloc-std-v2/06-std-bytes-equal.atto"),
        include_str!("fixtures/core-alloc-std-v2/07-std-bytes-not-equal.atto"),
        include_str!("fixtures/core-alloc-std-v2/08-direct-ownedbytes-negative.atto"),
        include_str!("fixtures/core-alloc-std-v2/09-alloc-hidden-effect.atto"),
        include_str!("fixtures/core-alloc-std-v2/10-std-hidden-effect.atto"),
    ] {
        compile_with_imports(source, Path::new("main.atto"), |_| panic!("unexpected guest fallback")).expect_err(source);
    }
}
