#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use oreslang_source_rs::{compile_checked_i64, compile_checked_i64_elide_wrappers};
use std::{
    fs,
    os::unix::process::ExitStatusExt,
    path::PathBuf,
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

struct Work(PathBuf);
impl Work {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "oresc-checked-call-boundary-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&path).expect("create isolated native build directory");
        Self(path)
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn actual_native_output(source: &str, optimized: bool, count: usize) -> Output {
    let work = Work::new();
    let obj = work.0.join("guest.o");
    let observed_obj = work.0.join("observed.o");
    let observer = work.0.join("observer.c");
    let binary = work.0.join("guest");
    let bytes = if optimized {
        let (bytes, actual) = compile_checked_i64_elide_wrappers(source).unwrap();
        assert_eq!(actual, count, "{source}");
        bytes
    } else {
        compile_checked_i64(source).unwrap()
    };
    assert!(bytes.starts_with(b"\x7fELF"), "required real ELF object");
    fs::write(&obj, bytes).expect("write native object");
    // Native codegen exports main with an i64 return ABI. Rename only the
    // ELF symbol and use an independent C entry point to observe all 64 bits.
    let renamed = Command::new("objcopy")
        .arg("--redefine-sym")
        .arg("main=atto_xo_guest_main")
        .arg(&obj)
        .arg(&observed_obj)
        .output()
        .expect("GNU objcopy required for Linux native i64 observation");
    assert!(
        renamed.status.success(),
        "ELF symbol rename failed: {}",
        String::from_utf8_lossy(&renamed.stderr)
    );
    fs::write(&observer, include_str!("fixtures/checked_i64_observer.c"))
        .expect("write independent full-width observer");
    let linked = Command::new("cc")
        .args(["-O2", "-Wall", "-Wextra", "-Werror"])
        .arg(&observer)
        .arg(&observed_obj)
        .arg("-o")
        .arg(&binary)
        .output()
        .expect("run system C linker");
    assert!(
        linked.status.success(),
        "link failed: {}",
        String::from_utf8_lossy(&linked.stderr)
    );
    Command::new(binary)
        .current_dir(&work.0)
        .output()
        .expect("execute linked native guest")
}

fn assert_native_value(result: &Output, expected: i64, label: &str) {
    assert!(result.status.success(), "{label}: {:?}", result.status);
    assert!(result.stderr.is_empty(), "{label}: unexpected stderr");
    assert_eq!(result.stdout, format!("{expected}\n").as_bytes(), "{label}");
}

fn assert_native_overflow(result: &Output, label: &str) {
    assert_eq!(
        result.status.signal(),
        Some(4),
        "{label}: {:?}",
        result.status
    );
    assert!(result.stdout.is_empty(), "{label}: partial value on trap");
    assert!(result.stderr.is_empty(), "{label}: unexpected stderr");
}

#[test]
fn identity_wrapper_real_guest_differential() {
    let prefix =
        "fnc add(int a,int b):int{return a+b;} fnc wrap(int a,int b):int{return add(a,b);}";
    for (body, expected) in [
        ("return wrap(40,2);", Some(42)),
        ("return wrap(9223372036854775807,0);", Some(i64::MAX)),
        ("return wrap(9223372036854775807,1);", None),
        ("return wrap(0,add(9223372036854775807,1));", None),
        (
            "const unused:int=wrap(9223372036854775807,1);return 42;",
            None,
        ),
    ] {
        let source = format!("{prefix} pub fnc main():int{{{body}}}");
        for optimized in [false, true] {
            let output = actual_native_output(&source, optimized, 1);
            match expected {
                Some(value) => assert_native_value(&output, value, &source),
                None => assert_native_overflow(&output, &source),
            }
        }
    }
}

#[test]
fn noncommutative_eager_and_nested_wrapper_guests() {
    let prefix = "fnc sub(int a,int b,int c):int{return a-b;} fnc wrap(int a,int b,int c):int{return sub(a,b,c);}";
    for (body, expected, count) in [
        ("return wrap(44,2,99);", Some(42), 1),
        ("return wrap(2,44,99);", Some(-42), 1),
        ("return wrap(-9223372036854775808,0,0);", Some(i64::MIN), 1),
        ("return wrap(9223372036854775807,-1,0);", None, 1),
        ("return wrap(-9223372036854775808,1,0);", None, 1),
        ("return wrap(44,2,9223372036854775807+1);", None, 1),
        ("return wrap(wrap(45,2,0),1,0);", Some(42), 2),
        (
            "return wrap(wrap(44,2,9223372036854775807+1),1,0);",
            None,
            2,
        ),
        (
            "const unused:int=wrap(44,2,9223372036854775807+1);return 42;",
            None,
            1,
        ),
    ] {
        let source = format!("{prefix} pub fnc main():int{{{body}}}");
        for optimized in [false, true] {
            let output = actual_native_output(&source, optimized, count);
            match expected {
                Some(value) => assert_native_value(&output, value, &source),
                None => assert_native_overflow(&output, &source),
            }
        }
    }
}

#[test]
fn transitive_wrapper_chain_real_guest_differential() {
    let prefix = "fnc leaf(int a,int b):int{return a-b;} fnc w1(int a,int b):int{return leaf(a,b);} fnc w2(int a,int b):int{return w1(a,b);} fnc w3(int a,int b):int{return w2(a,b);}";
    for (body, expected) in [
        ("return w3(44,2);", Some(42)),
        ("return w3(2,44);", Some(-42)),
        ("return w3(9223372036854775807,-1);", None),
        ("return w3(44,9223372036854775807+1);", None),
    ] {
        let source = format!("{prefix} pub fnc main():int{{{body}}}");
        for optimized in [false, true] {
            let output = actual_native_output(&source, optimized, 3);
            match expected {
                Some(value) => assert_native_value(&output, value, &source),
                None => assert_native_overflow(&output, &source),
            }
        }
    }
}
