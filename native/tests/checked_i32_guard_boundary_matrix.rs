//! Actual compiled native object execution, with separate static and runtime profiles.
#[cfg(target_os = "linux")]
#[test]
fn shared_guard_boundary_matrix_native() {
    use oreslang_source_rs::{compile_guarded_i32, compile_static_checked_i32};
    use serde_json::Value;
    use std::{fs, os::unix::process::ExitStatusExt, process::Command};
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/checked-i32-guard-boundary-matrix-v1.json");
    let hash = Command::new("git")
        .arg("hash-object")
        .arg(path)
        .output()
        .unwrap();
    assert!(hash.status.success());
    assert_eq!(
        String::from_utf8(hash.stdout).unwrap().trim(),
        "55976da3e81412321747a07e8318585d3fa3c340"
    );
    let m: Value = serde_json::from_str(include_str!(
        "fixtures/checked-i32-guard-boundary-matrix-v1.json"
    ))
    .unwrap();
    let cases = m["cases"].as_array().unwrap();
    let inputs = m["vectors"].as_array().unwrap();
    assert_eq!((cases.len(), inputs.len()), (12, 15));
    let dir = std::env::temp_dir().join(format!("atto-i32-matrix-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());
    let observer = dir.join("observer.c");
    fs::write(
        &observer,
        r#"#include <stdint.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <errno.h>
extern int32_t atto_guest_main(int32_t);
int main(int argc, char **argv) {
    if(argc!=2)return 65;
    char *end; errno=0;
    intmax_t n=strtoimax(argv[1],&end,10);
    if(errno || end==argv[1] || *end || n<INT32_MIN || n>INT32_MAX)return 65;
    printf("%" PRId32 "\n",atto_guest_main((int32_t)n));return 0;
}
"#,
    )
    .unwrap();
    let (mut values, mut traps, mut denials) = (0, 0, 0);
    for c in cases {
        let id = c["id"].as_str().unwrap();
        let src = c["source"].as_str().unwrap();
        let expected = c["expected"].as_array().unwrap();
        assert_eq!(expected.len(), inputs.len());
        for static_mode in [false, true] {
            let result = if static_mode {
                compile_static_checked_i32(src)
            } else {
                compile_guarded_i32(src)
            };
            if static_mode && c["staticAdmission"] == "E_CHECKED_I32_UNPROVEN" {
                let e = result.expect_err("unsafe static guard");
                assert!(e.contains("E_CHECKED_I32_UNPROVEN"), "{id}: {e}");
                denials += 1;
                continue;
            }
            let obj = dir.join("guest.o");
            let exe = dir.join("guest");
            fs::write(&obj, result.unwrap_or_else(|e| panic!("{id}: {e}"))).unwrap();
            let link = Command::new("cc")
                .args(["-std=c11", "-Wall", "-Wextra", "-Werror"])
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
            for (x, want) in inputs.iter().zip(expected) {
                let r = Command::new(&exe)
                    .arg(x.as_i64().unwrap().to_string())
                    .output()
                    .unwrap();
                if want == "CHECKED_OVERFLOW" {
                    assert!(!static_mode);
                    assert_eq!(r.status.signal(), Some(4), "{id} {x}");
                    assert!(r.stdout.is_empty());
                    traps += 1;
                } else {
                    assert!(r.status.success(), "{id} {x}");
                    assert_eq!(
                        String::from_utf8(r.stdout).unwrap(),
                        format!("{}\n", want.as_i64().unwrap())
                    );
                    assert!(r.stderr.is_empty());
                    values += 1;
                }
            }
        }
    }
    assert_eq!((values, traps, denials), (327, 3, 2));
    println!("RUST_I32_GUARD_MATRIX_PASS values={values} traps={traps} static_denials={denials}");
}
