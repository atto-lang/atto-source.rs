//! Native Atto source and linked guest checks. No host-language algorithm fallback.
use atto_compiler::linker::{compile_linked, LinkUnit};

const GUEST: &str = include_str!("stdlib/websocket_quic_compute_smoke.atto");
const WS: &str = include_str!("../stdlib/std/websocket.atto");
const QUIC: &str = include_str!("../stdlib/std/quic.atto");
const COMPUTE: &str = include_str!("../stdlib/std/compute.atto");

fn link<'a>(guest: &'a str, ws: &'a str, quic: &'a str, compute: &'a str)
    -> Result<Vec<u8>, atto_compiler::Diagnostic> {
    compile_linked("tests/stdlib/websocket_quic_compute_smoke.atto", &[
        LinkUnit { path: "tests/stdlib/websocket_quic_compute_smoke.atto", package: "atto-app@1", source: guest },
        LinkUnit { path: "stdlib/std/websocket.atto", package: "atto-std@1", source: ws },
        LinkUnit { path: "stdlib/std/quic.atto", package: "atto-std@1", source: quic },
        LinkUnit { path: "stdlib/std/compute.atto", package: "atto-std@1", source: compute },
    ])
}

#[test]
fn actual_module_imports_compile_to_deterministic_guest_wasm() {
    let wasm = link(GUEST, WS, QUIC, COMPUTE).expect("real .atto source-linked guest, no fake stub");
    assert!(wasm.starts_with(b"\0asm\x01\0\0\0"), "compiler did not emit a WebAssembly module");
    assert_eq!(wasm, link(GUEST, WS, QUIC, COMPUTE).expect("repeat compilation"));
}

#[test]
fn missing_import_rejected_before_guest_execution() {
    let missing = GUEST.replace("+stdlib/std/quic.atto", "+stdlib/std/missing.atto");
    let err = link(&missing, WS, QUIC, COMPUTE).expect_err("missing source must not be accepted");
    assert_eq!(err.code, "E_UNBOUND");
}

#[test]
fn private_std_module_not_importable_across_package_boundary() {
    let hidden = WS.replacen("define pub module websocket", "define module websocket", 1);
    let err = link(GUEST, &hidden, QUIC, COMPUTE).expect_err("private module crossed package boundary");
    assert_eq!(err.code, "E_VISIBILITY");
}

#[test]
fn imported_symbol_typo_is_not_an_ambient_global() {
    let typo = GUEST.replacen("quic.quic_encoding_min_width", "quic.quic_min_width_bogus", 1);
    let err = link(&typo, WS, QUIC, COMPUTE).expect_err("missing member must fail");
    assert!(matches!(err.code, "E_UNBOUND" | "E_UNKNOWN_NAME" | "E_MEMBER" | "E_CALL"), "unexpected diagnostic: {err}");
}

#[test]
fn unsupported_host_remainder_operator_never_emits_a_guest() {
    // Rust/Wasm explicitly does not lower '%' in this compiler subset.
    // A source change cannot silently inherit a different backend's feature.
    const VALID: &str = "(a - Integer.div_trunc(a, 2) * 2)";
    assert!(WS.contains(VALID), "positive fixture must use supported scalar math");
    let unsupported = WS.replacen(VALID, "a % 2", 1);
    let err = link(GUEST, &unsupported, QUIC, COMPUTE)
        .expect_err("unsupported remainder operator must not produce Wasm");
    assert_eq!(err.code, "E_UNSUPPORTED");
}

#[test]
fn sibling_calls_are_lexical_and_do_not_grant_importers_ambient_authority() {
    const QUALIFIED: &str = "websocket.websocket_valid_opcode(";
    assert!(WS.contains(QUALIFIED), "expected explicit module-owned helper call");
    let unqualified = WS.replacen(QUALIFIED, "websocket_valid_opcode(", 1);
    // module_lower resolves direct unshadowed sibling calls in the defining module.
    let qualified = link(GUEST, WS, QUIC, COMPUTE).unwrap();
    let local = link(GUEST, &unqualified, QUIC, COMPUTE).unwrap();
    assert_eq!(local, qualified);

    // The same member remains unavailable as a free function in the entry file.
    let entry = GUEST.replacen("pub fnc main(): int {",
        "pub fnc main(): int { if !websocket_valid_opcode(1) then return 99; fi", 1);
    assert_ne!(entry, GUEST);
    let control = entry.replacen("websocket_valid_opcode(", QUALIFIED, 1);
    link(&control, WS, QUIC, COMPUTE).expect("explicitly qualified importer");
    let err = link(&entry, WS, QUIC, COMPUTE)
        .expect_err("importing a module must not inject its functions into the root scope");
    assert!(matches!(err.code, "E_UNBOUND" | "E_UNKNOWN_NAME" | "E_TYPE" | "E_CALL"),
        "unexpected unqualified call rejection: {err}");
}

const BOUNDARIES: &str = include_str!("stdlib/protocol_boundaries.atto");

#[test]
fn independently_linked_109_case_boundary_guest_emits_wasm_deterministically() {
    let bytes = link(BOUNDARIES, WS, QUIC, COMPUTE)
        .expect("compile independent real .atto boundary guest");
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
    assert_eq!(bytes, link(BOUNDARIES, WS, QUIC, COMPUTE).unwrap(),
        "source-linked Wasm output must be deterministic");
}

#[test]
fn boundary_guest_cannot_import_an_undeclared_private_module() {
    let unlisted = BOUNDARIES.replace(
        "import module compute from \"+stdlib/std/compute.atto\";",
        "",
    );
    let err = link(&unlisted, WS, QUIC, COMPUTE)
        .expect_err("unreachable imports or ambient module calls cannot create guest Wasm");
    assert!(matches!(err.code, "E_UNBOUND" | "E_VISIBILITY" | "E_UNSUPPORTED"),
        "unexpected undeclared-import diagnostic: {err}");
}

#[test]
fn boundary_guest_exposes_every_public_std_helper() {
    let modules: [(&str, &str); 3] = [
        ("websocket", WS), ("quic", QUIC), ("compute", COMPUTE),
    ];
    for (name, module) in modules {
        for part in module.split("pub fnc ").skip(1) {
            let function = part.split('(').next().expect("function name").trim();
            assert!(!function.is_empty(), "empty exported function");
            assert!(BOUNDARIES.contains(&format!("{name}.{function}(")),
                "independent Atto boundary guest does not exercise {name}.{function}");
        }
    }
}


const BORROW_CORE: &str = include_str!("stdlib/protocol_borrow_core.atto");

#[test]
fn core_borrow_guest_uses_two_shared_loans_then_exclusive_loan_then_take() {
    let first = BORROW_CORE.find("val reader = borrow! buffer;").unwrap();
    let second = BORROW_CORE.find("val second_reader = borrow! buffer;").unwrap();
    let writer = BORROW_CORE.find("val writer = borrow! mut buffer;").unwrap();
    let moved = BORROW_CORE.find("val transferred = take! buffer;").unwrap();
    assert!(first < second && second < writer && writer < moved,
        "expected shared×2 -> exclusive -> transfer ordering");
    assert_eq!(BORROW_CORE.matches("borrow! buffer;").count(), 2);
    assert_eq!(BORROW_CORE.matches("borrow! mut buffer;").count(), 1);
    assert_eq!(BORROW_CORE.matches("take! buffer;").count(), 1);
}


fn borrow_core_mutation(before: &str, after: &str, expected: &str) {
    assert_eq!(BORROW_CORE.matches(before).count(), 1, "mutation anchor must be unique");
    let mutant = BORROW_CORE.replacen(before, after, 1);
    assert_ne!(mutant, BORROW_CORE, "negative test must modify actual Atto source");
    let err = link(&mutant, WS, QUIC, COMPUTE)
        .expect_err("unsafe borrowed ownership must not emit executable guest Wasm");
    assert_eq!(err.code, expected, "unexpected compiler diagnostic: {err}");
}

#[test]
fn scoped_core_borrows_can_call_real_protocol_atto_modules_and_move_after_end() {
    let wasm = link(BORROW_CORE, WS, QUIC, COMPUTE)
        .expect("positive borrowed buffer descriptor must compile through the real core checker");
    assert!(wasm.starts_with(b"\0asm\x01\0\0\0"), "must emit a true Wasm guest");
    assert_eq!(wasm, link(BORROW_CORE, WS, QUIC, COMPUTE).unwrap(),
        "ownership-checking decisions must remain deterministic");
}

#[cfg(feature = "local-owner-permissions")]
#[test]
fn a_plain_let_buffer_cannot_grant_an_exclusive_loan() {
    borrow_core_mutation(
        "let mut buffer = new BoundedBuffer();",
        "let buffer = new BoundedBuffer();",
        "E_IMMUTABLE");
}

#[test]
fn core_checker_rejects_owner_move_with_live_read_loan() {
    borrow_core_mutation(
        "val reader = borrow! buffer;",
        "val reader = borrow! buffer;\n    val premature = take! buffer;",
        "E_BORROW");
}

#[test]
fn core_checker_rejects_mutation_through_shared_read_loan() {
    borrow_core_mutation(
        "val reader = borrow! buffer;",
        "val reader = borrow! buffer;\n    reader.consumed = 9;",
        "E_BORROW");
}

#[test]
fn core_checker_rejects_conflicting_loan_while_writer_is_live() {
    borrow_core_mutation(
        "val writer = borrow! mut buffer;",
        "val writer = borrow! mut buffer;\n    val conflicted = borrow! buffer;",
        "E_BORROW");
}

#[test]
fn core_checker_rejects_reading_owner_during_exclusive_loan() {
    borrow_core_mutation(
        "val writer = borrow! mut buffer;",
        "val writer = borrow! mut buffer;\n    val leaked = buffer.capacity;",
        "E_BORROW");
}

#[test]
fn core_checker_rejects_use_after_take_even_when_protocol_call_is_legal() {
    borrow_core_mutation(
        "val transferred = take! buffer;",
        "val transferred = take! buffer;\n  val stale = buffer.capacity;",
        "E_MOVED");
}

#[test]
fn core_checker_does_not_borrow_an_unowned_temporary_descriptor() {
    borrow_core_mutation(
        "val reader = borrow! buffer;",
        "val reader = borrow! new BoundedBuffer();",
        "E_BORROW");
}


#[test]
fn core_checker_rejects_exclusive_loan_while_two_shared_loans_are_live() {
    borrow_core_mutation(
        "val second_reader = borrow! buffer;",
        "val second_reader = borrow! buffer;\n    val writer = borrow! mut buffer;",
        "E_BORROW");
}

// Four semantic opcode classes: continuation, data, control, invalid.
// Both booleans are exhausted. Invalid representatives exercise gaps and
// signed boundaries; the source's equality-only opcode gate rejects the rest.
#[test]
fn websocket_fragment_state_partition_executes_real_guest() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    // Table columns: (fin=false,open=false), (false,true), (true,false), (true,true).
    let rows = [
        ("0", [-1, 1, -1, 0]),
        ("1", [1, -1, 0, -1]),
        ("2", [1, -1, 0, -1]),
        ("8", [-1, -1, 0, 1]),
        ("9", [-1, -1, 0, 1]),
        ("10", [-1, -1, 0, 1]),
        ("(0 - 1)", [-1; 4]),
        ("3", [-1; 4]),
        ("7", [-1; 4]),
        ("11", [-1; 4]),
        ("16", [-1; 4]),
        ("9223372036854775807", [-1; 4]),
        ("(0 - 9223372036854775807 - 1)", [-1; 4]),
    ];
    let mut source = String::from("use namespace stdlib_checks;\nimport module websocket from \"+stdlib/std/websocket.atto\";\npub fnc main(): int {\n");
    let mut case = 0;
    for (opcode, expected) in rows {
        for (i, (fin, open)) in [(false, false), (false, true), (true, false), (true, true)].into_iter().enumerate() {
            case += 1;
            let value = if expected[i] == -1 { "(0 - 1)".to_owned() } else { expected[i].to_string() };
            source.push_str(&format!("if websocket.websocket_next_fragment_state({opcode}, {fin}, {open}) != {value} then return {case}; fi\n"));
        }
    }
    assert_eq!(case, 52);
    source.push_str("return 0;\n}\n");
    // This guest imports only websocket. Keep the linked package graph closed;
    // unrelated QUIC and compute units must not be smuggled into the fixture.
    let compile = || compile_linked("tests/stdlib/websocket_partition.atto", &[
        LinkUnit { path: "tests/stdlib/websocket_partition.atto", package: "atto-app@1", source: &source },
        LinkUnit { path: "stdlib/std/websocket.atto", package: "atto-std@1", source: WS },
    ]);
    let bytes = compile().expect("compile opcode partition guest");
    assert_eq!(bytes, compile().unwrap());
    let mut child = Command::new("node")
        .args(["-e", "const fs=require('node:fs');const assert=require('node:assert/strict');const m=new WebAssembly.Module(fs.readFileSync(0));assert.deepEqual(WebAssembly.Module.imports(m),[]);const i=new WebAssembly.Instance(m,{});assert.equal(i.exports.main(),0n,'fragment-state partition case');assert.equal(i.exports.panic_code.value,0);"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for real guest execution");
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert!(result.stdout.is_empty() && result.stderr.is_empty());
}


// Isolate QUIC from the other standard-library modules: this gate must
// execute real source-linked Wasm, not a host implementation of the guest.
#[test]
fn quic_constant_divisor_octets_execute_real_guests() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let values: [i64; 16] = [
        i64::MIN, -1, 0, 1, 63, 64, 255, 256, 16383, 16384,
        (1_i64 << 30) - 1, 1_i64 << 30, (1_i64 << 53) + 1,
        (1_i64 << 62) - 1, 1_i64 << 62, i64::MAX,
    ];
    let oracle = |value: i64, width: i64, index: i64| -> i64 {
        let (limit, prefix) = match width {
            1 => (64, 0_u8),
            2 => (16384, 64_u8),
            4 => (1_i64 << 30, 128_u8),
            8 => (1_i64 << 62, 192_u8),
            _ => return -1,
        };
        if value < 0 || value >= limit || index < 0 || index >= width {
            return -1;
        }
        let bytes = value.to_be_bytes();
        let byte = bytes[(8 - width + index) as usize];
        i64::from(byte | if index == 0 { prefix } else { 0 })
    };

    for width in [0_i64, 1, 2, 3, 4, 8, 9] {
        let root = "tests/stdlib/quic_constant_divisor_guest.atto";
        let mut source = String::from(
            "use namespace stdlib_checks;\nimport module quic from \"+stdlib/std/quic.atto\";\npub fnc main(): int {\n",
        );
        let mut case = 0;
        for value in values {
            for index in -1..=width {
                // Invalid widths/values need one representative in-range
                // index; valid widths exercise every byte and both bad ends.
                if index > 0 && oracle(value, width, 0) == -1 {
                    continue;
                }
                let expected = oracle(value, width, index);
                let value = if value == i64::MIN {
                    "(0 - 9223372036854775807 - 1)".to_owned()
                } else {
                    value.to_string()
                };
                case += 1;
                source.push_str(&format!(
                    "if quic.quic_varint_octet({value}, {width}, {index}) != {expected} then return {case}; fi\n"
                ));
            }
        }
        source.push_str("return 0;\n}\n");
        let units = [
            LinkUnit { path: root, package: "atto-app@1", source: &source },
            LinkUnit { path: "stdlib/std/quic.atto", package: "atto-std@1", source: QUIC },
        ];
        let bytes = compile_linked(root, &units)
            .unwrap_or_else(|e| panic!("QUIC width {width}: {e}"));
        assert_eq!(bytes, compile_linked(root, &units).unwrap());
        let mut child = Command::new("node")
            .args(["-e", "const fs=require('node:fs');const assert=require('node:assert/strict');const m=new WebAssembly.Module(fs.readFileSync(0));assert.deepEqual(WebAssembly.Module.imports(m),[]);const i=new WebAssembly.Instance(m,{});assert.equal(i.exports.main(),0n,'QUIC octet case');if(i.exports.panic_code)assert.equal(i.exports.panic_code.value,0);"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("Node required for real QUIC guest execution");
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "width {width}: {}", String::from_utf8_lossy(&result.stderr));
    }
}


// Check the public compute contract independently of the private quotient
// algorithm. Use i128 arithmetic for expected values, and execute the actual
// source-linked Wasm for each group of cases.
#[test]
fn compute_checked_layout_and_dispatch_execute_real_guests() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let literal = |n: i64| {
        if n == i64::MIN {
            "(0 - 9223372036854775807 - 1)".to_owned()
        } else {
            n.to_string()
        }
    };
    let root = "tests/stdlib/compute_checked_quotient_guest.atto";
    let header = "use namespace stdlib_checks;\nimport module compute from \"+stdlib/std/compute.atto\";\npub fnc main(): int {\n";
    let run = |cases: &[(String, String)]| {
        let mut source = header.to_owned();
        for (i, (expr, expected)) in cases.iter().enumerate() {
            source.push_str(&format!(
                "if {expr} != {expected} then return {}; fi\n",
                i + 1
            ));
        }
        source.push_str("return 0;\n}\n");
        let units = [
            LinkUnit { path: root, package: "atto-app@1", source: &source },
            LinkUnit { path: "stdlib/std/compute.atto", package: "atto-std@1", source: COMPUTE },
        ];
        let bytes = compile_linked(root, &units)
            .unwrap_or_else(|e| panic!("compute source-linked guest: {e}"));
        assert_eq!(bytes, compile_linked(root, &units).unwrap());
        let mut child = Command::new("node")
            .args(["-e", "const fs=require('node:fs');const assert=require('node:assert/strict');const m=new WebAssembly.Module(fs.readFileSync(0));assert.deepEqual(WebAssembly.Module.imports(m),[]);const i=new WebAssembly.Instance(m,{});assert.equal(i.exports.main(),0n,'compute quotient case');if(i.exports.panic_code)assert.equal(i.exports.panic_code.value,0);"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("Node required for real compute guest execution");
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    };

    let values = [i64::MIN, -1, 0, 1, 2, 3, 255, 256, (1_i64 << 53) + 1, i64::MAX];
    for n in values {
        let cases: Vec<_> = values.iter().map(|&d| {
            let expected = if n <= 0 || d <= 0 {
                -1
            } else {
                ((i128::from(n) + i128::from(d) - 1) / i128::from(d)) as i64
            };
            (format!("compute.compute_groups_for_axis({}, {})", literal(n), literal(d)),
             expected.to_string())
        }).collect();
        run(&cases);
    }

    let layouts = [
        (1, 0, 1, 0), (1, 0, 1, 1), (0, 1, 1, 0),
        (-1, 1, 1, 1), (1, -1, 1, 0), (1, 1, 1, -1),
        (1, 1, 0, 1), (1, 1, 3, 1), (1, 1, 1048576, 1),
        (1, 1, 2097152, 1), (16, 7, 16, 112), (16, 7, 16, 111),
        (i64::MAX, 1, 1, i64::MAX), (1, i64::MAX, 1, i64::MAX),
        (i64::MAX, 2, 1, i64::MAX), (i64::MAX, i64::MAX, 1, 0),
        (1_i64 << 62, 2, 1, i64::MAX), (i64::MAX / 2, 2, 1, i64::MAX - 1),
    ];
    let cases: Vec<_> = layouts.into_iter().map(|(e,c,a,b)| {
        let expected = e > 0 && c >= 0 && b >= 0 && a > 0 && a <= 1048576
            && (a as u64).is_power_of_two() && i128::from(e) * i128::from(c) == i128::from(b);
        (format!("compute.compute_exact_buffer_layout({}, {}, {}, {})",
                 literal(e), literal(c), literal(a), literal(b)), expected.to_string())
    }).collect();
    run(&cases);

    let workgroups = [
        (0, 1, 1, 1), (-1, 1, 1, 1), (1, 1, 1, 0),
        (1, 1, 1, 1), (8, 4, 2, 64), (8, 4, 2, 63),
        (i64::MAX, 1, 1, i64::MAX), (i64::MAX, 2, 1, i64::MAX),
        (1, i64::MAX, 2, i64::MAX), (1, 1, i64::MAX, i64::MAX),
        (i64::MAX, i64::MAX, i64::MAX, i64::MAX),
        (1_i64 << 31, 1_i64 << 31, 1, i64::MAX),
        (1_i64 << 31, 1_i64 << 31, 2, i64::MAX),
    ];
    let cases: Vec<_> = workgroups.into_iter().map(|(x,y,z,m)| {
        let expected = x > 0 && y > 0 && z > 0 && m > 0 &&
            i128::from(x).checked_mul(i128::from(y))
                .and_then(|xy| xy.checked_mul(i128::from(z)))
                .is_some_and(|xyz| xyz <= i128::from(m));
        (format!("compute.compute_workgroup_valid({}, {}, {}, {})",
                 literal(x), literal(y), literal(z), literal(m)), expected.to_string())
    }).collect();
    run(&cases);

    let forbidden = format!("{header}return compute.compute_positive_quotient(10, 2);\n}}\n");
    let units = [
        LinkUnit { path: root, package: "atto-app@1", source: &forbidden },
        LinkUnit { path: "stdlib/std/compute.atto", package: "atto-std@1", source: COMPUTE },
    ];
    let error = compile_linked(root, &units).expect_err("private quotient must not become public");
    assert!(matches!(error.code, "E_PRIVATE" | "E_VISIBILITY" | "E_UNBOUND" | "E_MEMBER"),
        "unexpected private helper diagnostic: {error}");
}
