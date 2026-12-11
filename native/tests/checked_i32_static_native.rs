//! Exact shared guarded corpus, conservative static admission and actual native output.
use oreslang_source_rs::compile_static_checked_i32;
#[test]
fn reject_outside_guarded_profile() {
    for s in [
        "pub fnc main(i32 x): i32 { do if x < 0 then return missing; fi return x; }",
        "pub fnc main(i32 x): i32 { do if x < 0 then return main(x); fi return x; }",
        "pub fnc main(i32 x): i32 { do if x < 0 then return x; fi return x; } fnc f(i32 x): i32 { return x; }",
        "pub fnc main(i32 x): i32 { do if x < 0 then return x; fi }",
        "pub fnc main(i32 x): i32 { do if x < 0 then return x; else return x; fi return 0; }",
        "pub fnc main(int x): i32 { return x; }",
    ] { assert!(compile_static_checked_i32(s).is_err(), "{s}"); }
}
#[cfg(target_os = "linux")]
#[test]
fn shared_static_checked_i32_native() {
    use serde_json::Value;
    use std::{fs, process::Command};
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
    let dir = std::env::temp_dir().join(format!("atto-guarded-i32-{}", std::process::id()));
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
    for group in ["positive", "negative"] {
        for c in m[group].as_array().unwrap() {
            let id = c["id"].as_str().unwrap();
            let result = compile_static_checked_i32(c["source"].as_str().unwrap());
            if group == "negative" {
                let error =
                    result.expect_err("unsafe program must be rejected before object emission");
                assert!(error.contains("E_CHECKED_I32_UNPROVEN"), "{id}: {error}");
                traps += 1;
                continue;
            }
            let object = result.unwrap_or_else(|e| panic!("{id}: {e}"));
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
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
    assert_eq!((values, traps), (90, 8));
    println!("GUARDED_I32_NATIVE_STATIC_PASS values={values} static_denials={traps}");
}

#[test]
fn conservative_admission_controls() {
    for s in [
        "pub fnc main(i32 x): i32 { const i32 unused = x+1; return 0; }",
        "pub fnc main(i32 x): i32 { return x*x; }",
        "pub fnc main(i32 x): i32 { do if x neq 0 then return x+1; fi return 0; }",
    ] {
        assert!(
            compile_static_checked_i32(s)
                .unwrap_err()
                .contains("E_CHECKED_I32_UNPROVEN"),
            "{s}"
        );
    }
    for s in [
        "pub fnc main(i32 x): i32 { do if x < -2147483648 then return x+1; fi return x; }",
        "pub fnc main(i32 x): i32 { do if x < -2147483648 && x+1 > 0 then return 1; fi return 0; }",
        "pub fnc main(i32 x): i32 { do if x <= 100 && x >= -100 then return x*x; fi return 0; }",
    ] {
        assert!(compile_static_checked_i32(s).is_ok(), "{s}");
    }
}
