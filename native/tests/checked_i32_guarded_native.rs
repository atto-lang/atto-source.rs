//! Exact shared guarded corpus: actual native runtime and static admission profiles.
use oreslang_source_rs::{compile_guarded_i32, compile_static_checked_i32};
#[test]
fn reject_outside_guarded_profile() {
    for s in [
        "pub fnc main(i32 x): i32 { do if x < 0 then return missing; fi return x; }",
        "pub fnc main(i32 x): i32 { do if x < 0 then return main(x); fi return x; }",
        "pub fnc main(i32 x): i32 { do if x < 0 then return x; fi return x; } fnc f(i32 x): i32 { return x; }",
        "pub fnc main(i32 x): i32 { do if x < 0 then return x; fi }",
        "pub fnc main(i32 x): i32 { do if x < 0 then return x; else return x; fi return 0; }",
        "pub fnc main(int x): i32 { return x; }",
    ] { assert!(compile_guarded_i32(s).is_err(), "{s}"); }
}
#[cfg(target_os = "linux")]
#[test]
fn shared_runtime_checked_i32_native() {
    run_shared(false);
}
#[cfg(target_os = "linux")]
#[test]
fn shared_static_checked_i32_native() {
    run_shared(true);
}
#[cfg(target_os = "linux")]
fn run_shared(static_profile: bool) {
    use serde_json::Value;
    use std::{fs, os::unix::process::ExitStatusExt, process::Command};
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/checked-i32-guarded-guest-v1.json");
    let digest = Command::new("git")
        .arg("hash-object")
        .arg(fixture)
        .output()
        .unwrap();
    assert!(digest.status.success());
    assert_eq!(
        String::from_utf8(digest.stdout).unwrap().trim(),
        "feb5b7b3ddeb226af4a96005c87be33821390470"
    );
    let m: Value =
        serde_json::from_str(include_str!("fixtures/checked-i32-guarded-guest-v1.json")).unwrap();
    let dir = std::env::temp_dir().join(format!(
        "atto-guarded-i32-{}-{static_profile}",
        std::process::id()
    ));
    fs::create_dir(&dir).unwrap();
    let observer = dir.join("observer.c");
    fs::write(
        &observer,
        r#"#include <stdint.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
extern int32_t atto_guest_main(int32_t);
int main(int argc,char **argv) {
    if(argc!=2)return 65;
    int32_t x=(int32_t)strtoimax(argv[1],0,10);
    printf("%" PRId32 "\n",atto_guest_main(x));return 0;
}
"#,
    )
    .unwrap();
    let mut values = 0;
    let mut traps = 0;
    let mut denials = 0;
    for group in ["positive", "negative"] {
        for c in m[group].as_array().unwrap() {
            let id = c["id"].as_str().unwrap();
            let source = c["source"].as_str().unwrap();
            if static_profile && group == "negative" {
                let error = compile_static_checked_i32(source).expect_err(id);
                assert!(error.contains("E_CHECKED_I32_UNPROVEN"), "{id}: {error}");
                denials += 1;
                continue;
            }
            let object = if static_profile {
                compile_static_checked_i32(source)
            } else {
                compile_guarded_i32(source)
            }
            .unwrap_or_else(|e| panic!("{id}: {e}"));
            let obj = dir.join("guest.o");
            let exe = dir.join("guest");
            fs::write(&obj, object).unwrap();
            let link = Command::new("cc")
                .arg(&observer)
                .arg(&obj)
                .arg("-o")
                .arg(&exe)
                .output()
                .unwrap();
            assert!(
                link.status.success(),
                "{}",
                String::from_utf8_lossy(&link.stderr)
            );
            if group == "positive" {
                for (x, want) in m["vectors"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .zip(c["expected"].as_array().unwrap())
                {
                    let r = Command::new(&exe)
                        .arg(x.as_i64().unwrap().to_string())
                        .output()
                        .unwrap();
                    assert!(r.status.success(), "{id} {x}");
                    assert_eq!(
                        String::from_utf8(r.stdout).unwrap(),
                        format!("{}\n", want.as_i64().unwrap())
                    );
                    values += 1;
                }
            } else {
                let r = Command::new(&exe)
                    .arg(c["overflowWitness"].as_i64().unwrap().to_string())
                    .output()
                    .unwrap();
                assert_eq!(r.status.signal(), Some(4), "{id}");
                assert!(r.stdout.is_empty());
                traps += 1;
            }
        }
    }
    for body in [
        "return if x < 0 then 7 elif x eq 0 then 8 elif x > 10 then 9 else 42 fi;",
        "return unless x >= 0 then 7 elif x eq 0 then 8 elif x > 10 then 9 else 42 fi;",
        "ifnot x >= 0 do return 7; elif x eq 0 do return 8; elif x > 10 do return 9; else do return 42; fi",
        "do unless x >= 0 then return 7; elif x eq 0 then return 8; elif x > 10 then return 9; else return 42; fi",
        "return ifnot x >= 0 then 7 elif x eq 0 then 8 elif x > 10 then 9 elif x + 1 > 0 then 42 else 0 fi;",
        "if x < 0 do return 7; elif x eq 0 do return 8; elif x > 10 do return 9; else do return 42; fi",
        "do if x < 0 then return 7; elif x eq 0 then return 8; elif x > 10 then return 9; fi return 42;",
        "return if x < 0 then 7 elif x eq 0 then 8 elif x > 10 then 9 elif x + 1 > 0 then 42 else 0 fi;",
    ] {
        let source = format!("pub fnc main(i32 x): i32 {{ {body} }}");
        let object = if static_profile {
            compile_static_checked_i32(&source)
        } else {
            compile_guarded_i32(&source)
        }.unwrap_or_else(|e| panic!("{body}: {e}"));
        let obj = dir.join("chain.o");
        let exe = dir.join("chain");
        fs::write(&obj, object).unwrap();
        assert!(Command::new("cc").arg(&observer).arg(&obj).arg("-o").arg(&exe)
            .status().unwrap().success());
        for (input, want) in [(i32::MIN, 7), (0, 8), (1, 42), (10, 42), (11, 9), (i32::MAX, 9)] {
            let r = Command::new(&exe).arg(input.to_string()).output().unwrap();
            assert!(r.status.success(), "{body} {input}");
            assert_eq!(r.stdout, format!("{want}\n").as_bytes());
        }
    }
    fs::remove_dir_all(dir).unwrap();
    if static_profile {
        assert_eq!((values, traps, denials), (90, 0, 8));
        println!("GUARDED_I32_NATIVE_STATIC_PASS values={values} static_denials={denials}");
    } else {
        assert_eq!((values, traps, denials), (90, 8, 0));
        println!(
            "GUARDED_I32_NATIVE_RUNTIME_PASS values={values} traps={traps} static_profile=false"
        );
    }
}

#[test]
fn reject_invalid_chain_before_emission() {
    for body in [
        "return if x eq 0 then 1 fi;",
        "do if x eq 0 then return 1; else do return 2; fi",
        "return unless x then 7 else 8 fi;",
        "return if 3 then 4 elif 4 then 5 else 8 fi;",
        "return if x eq x then 1 elif x > 1 then main(x) else 0 fi;",
        "return if x eq x then 1 elif missing > 0 then 2 else 3 fi;",
        "if x eq 0 do return 1; elif x > 0 then return 2; else return 3; fi",
        "if x eq 0 do return 1; else\ndo return 2; fi",
    ] {
        let source = format!("pub fnc main(i32 x): i32 {{ {body} }}");
        assert!(compile_guarded_i32(&source).is_err(), "{body}");
        assert!(compile_static_checked_i32(&source).is_err(), "{body}");
    }
    let unsafe_arm =
        "pub fnc main(i32 x): i32 { return if x < 0 then 0 elif x > 0 then x + 1 else 1 fi; }";
    assert!(compile_static_checked_i32(unsafe_arm).is_err());
    let arms = "elif x eq 0 then 2 ".repeat(17);
    let long = format!("pub fnc main(i32 x): i32 {{ return if x < 0 then 1 {arms}else 3 fi; }}");
    assert!(compile_guarded_i32(&long).is_err());
}
