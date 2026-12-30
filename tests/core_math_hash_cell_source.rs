//! Source-owned Atto core modules and SOURCE-FREE reference oracle.
//! This does not call attoc, link a guest, or certify import parity.
const MATH: &str = include_str!("../library/atto.core/math.atto");
const HASH: &str = include_str!("../library/atto.core/hash.atto");
const CELL: &str = include_str!("../library/atto.core/cell.atto");
const MOD: i64 = 1_000_000_007;
fn step(s: i64, byte: i64) -> i64 {
    if !(0..MOD).contains(&s) || !(0..=255).contains(&byte) { return -1; }
    let mut v = s * 31 + byte;
    for _ in 0..31 {
        if v >= MOD { v -= MOD; }
    }
    v
}
#[test]
fn source_tree_has_three_native_atto_modules_without_host_fallback() {
    for (name, contents) in [("math", MATH), ("hash", HASH), ("cell", CELL)] {
        assert!(contents.starts_with("//"));
        assert!(contents.contains(&format!("define module {name} as")));
        assert!(!contents.contains("java:"));
        assert!(!contents.contains("dotnet:"));
        assert!(!contents.contains("import module std"));
        assert!(contents.len() <= 1_048_576);
    }
    assert!(MATH.contains("contains_closed_int"));
    assert!(HASH.contains("step_byte"));
    // Check the exported surface independently of comment wording.
    let exports: Vec<_> = CELL.lines().map(str::trim_start)
        .filter(|line| line.starts_with("pub ")).collect();
    assert!(!exports.is_empty());
    for export in exports {
        assert!(export.starts_with("pub fnc ") &&
            (export.ends_with("): bool {") || export.ends_with("): int {")),
            "unexpected cell capability or storage export: {export}");
    }
}
#[test]
fn checked_byte_fold_reference_vectors() {
    for s in [0,1,17,569,MOD-2,MOD-1] {
        for byte in 0..=255 {
            assert_eq!(step(s,byte),(s*31+byte)%MOD);
        }
    }
    assert_eq!(step(step(17,42),7),17_646);
    assert_eq!(step(-1,1),-1);
    assert_eq!(step(17,256),-1);
}
#[test]
fn borrowing_admission_is_policy_not_a_granted_loan() {
    let read=|readers:i64,writer:bool|(0..65_535).contains(&readers)&&!writer;
    let write=|readers:i64,writer:bool|readers==0&&!writer;
    assert!(read(65_534,false));
    assert!(!read(65_535,false), "full shared reader count must reject admission");
    let owner_read=|readers:i64,writer:bool|(0..=65_535).contains(&readers)&&!writer;
    assert!(owner_read(65_535,false), "existing owner read remains permitted");
    assert!(!read(65_536,false));
    assert!(!read(3,true));
    assert!(write(0,false));
    assert!(!write(1,false));
    assert!(!write(0,true));
    for name in ["can_borrow_read", "can_borrow_write"] {
        let signature = format!("pub fnc {name}(int readers, bool writer_active): bool {{");
        assert!(CELL.lines().any(|line| line.trim() == signature),
            "{name} must return a boolean admission decision");
    }
}


#[test]
fn core_cell_owner_admission_is_bounded_policy_not_a_live_loan() {
    for name in ["valid_loan_state", "can_owner_read", "can_owner_write",
                 "can_move_owner", "can_suspend_unpinned"] {
        assert!(CELL.contains(&format!("pub fnc {name}(")),
                "missing compiler-owned Atto predicate: {name}");
    }
    for (readers, writer, valid, writable) in [
        (0_i64, false, true, true), (1, false, true, false),
        (65_535, false, true, false), (65_536, false, false, false),
        (-1, false, false, false), (0, true, true, false),
        (1, true, false, false)
    ] {
        assert_eq!((0..=65_535).contains(&readers) &&
                   (!writer || readers == 0), valid);
        assert_eq!(readers == 0 && !writer, writable);
    }
    assert!(!CELL.contains("pub fnc issue_loan("));
    // A host-only Rust reference cannot certify an Atto compiler guest.
}
