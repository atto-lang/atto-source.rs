//! Opt-in native serial receive tests. No source parser or expected values in
//! the object host. All expected values are supplied to each process here.
use oreslang_source_rs::frontend::actor_recovery::compile;
use std::{fs, process::Command};

const SOURCE: &str = include_str!("fixtures/recover-serial.atto");

#[test]
fn rejects_unsupported_calls_effects_leases_and_bindings() {
    for (from, to) in [
        ("serial ", ""),
        ("susp receive", "receive"),
        ("return k;", "return k + 1;"),
        ("self.immediate(", "self.other("),
        ("val int amount", "val int code"),
        ("+ amount", "+ missing"),
        ("+ amount", "+ v.units"),
        ("state.read, state.write", "state.read"),
        ("critical-write", "critical-read"),
        ("set v.units", "set other.units"),
        ("set v.units", "set v.other"),
        ("set v.units", "await process.sleep_async(1); set v.units"),
        ("<-", "< -"),
        ("throw!", "throw !"),
        ("\"lost\"", "\"too long here\""),
        ("sleep_async(15)", "sleep_async(0)"),
        ("sleep_async(15)", "sleep_async(86400001)"),
        ("sleep_async(15)", "sleep(15)"),
        ("worker.send(4)", "other.send(4)"),
        ("spawn Meter", "spawn Other"),
        ("+ 5;", "+ 9223372036854775808;"),
        ("worker.send(4);", &"worker.send(4);".repeat(62)),
    ] {
        let mutated = SOURCE.replace(from, to);
        assert_ne!(SOURCE, mutated);
        assert!(compile(&mutated).is_err(), "{from} became {to}");
    }
    assert!(compile(&format!("{SOURCE} garbage")).is_err());
    assert!(compile(&SOURCE.replace("worker.send(4);", &"worker.send(4);".repeat(61))).is_ok());
    assert!(oreslang_source_rs::compile(SOURCE).is_err());
    assert!(oreslang_source_rs::compile_with_effect_ir(SOURCE).is_err());
}

#[test]
fn compiled_queue_preserves_commit_boundaries_order_and_checked_arithmetic() {
    let dir = std::env::temp_dir().join(format!("atto-recovery-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let source = dir.join("input.atto");
    let object = dir.join("input.o");
    let host = dir.join("host");
    let driver = env!("CARGO_BIN_EXE_oresc");
    for (guest, expected) in [
        (SOURCE.to_owned(), "mail 8 await 0 commit 12 restart lost mail 4 print 12 await 15 commit 15 restart timeout mail 9 print 15 return 21 mail 5 print 21 return 21 final 21 incarnation 3 time 15"),
        (SOURCE.replace("worker.send(8);\n    worker.send(4);", "worker.send(4);\n    worker.send(8);")
            .replace("throw! new Error(\"timeout\");", "return;"),
            "mail 4 print 7 await 15 commit 10 return 17 mail 8 await 0 commit 22 restart lost mail 9 print 22 return 28 mail 5 print 28 return 28 final 28 incarnation 2 time 15"),
        (SOURCE.replace("immediate(90)", "immediate(9223372036854775807)")
            .replace("worker.send(4);", "").replace("worker.send(9);", ""),
            "mail 8 await 0 commit 12 restart overflow mail 5 print 12 return 12 final 12 incarnation 2 time 0"),
        (SOURCE.replace("await process.sleep_async(15);", "await process.sleep_async(2); await process.sleep_async(5);")
            .replace("worker.send(8);", "").replace("worker.send(9);", ""),
            "mail 4 print 7 await 2 commit 10 await 5 commit 10 restart timeout mail 5 print 10 return 10 final 10 incarnation 2 time 7"),
    ] {
        fs::write(&source, guest).unwrap();
        assert!(Command::new(driver).arg("--actor-recovery-v1").arg(&source).arg(&object).status().unwrap().success());
        fs::remove_file(&source).unwrap();
        assert!(Command::new("rustc").args(["--edition=2021", "-Dwarnings", "tests/actor_receive/recovery.rs", "-C"])
            .arg(format!("link-arg={}", object.display())).arg("-o").arg(&host).status().unwrap().success());
        fs::remove_file(&object).unwrap();
        assert!(Command::new(&host).arg(expected).status().unwrap().success());
    }
    fs::write(&source, SOURCE.replace("return k;", "return 6;")).unwrap();
    let rejected = Command::new(driver)
        .arg("--actor-recovery-v1")
        .arg(&source)
        .arg(&object)
        .output()
        .unwrap();
    assert!(!rejected.status.success() && !object.exists());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("E_ACTOR_RECOVERY"));
    fs::remove_dir_all(&dir).unwrap();
}
