//! Distinguish checked runtime traps from conservative whole-domain admission.
//! Exact square threshold on both signed endpoints, observed through native C ABI.
#[cfg(target_os = "linux")]
#[test]
fn guarded_square_boundary_native() {
    use oreslang_source_rs::{compile_guarded_i32, compile_static_checked_i32};
    use std::{fs, os::unix::process::ExitStatusExt, process::Command};
    let dir = std::env::temp_dir().join(format!("atto-i32-square-{}", std::process::id()));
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
    if (argc != 2) return 65;
    char *end;
    errno = 0;
    intmax_t x = strtoimax(argv[1], &end, 10);
    if (errno || end == argv[1] || *end || x < INT32_MIN || x > INT32_MAX) return 65;
    printf("%" PRId32 "\n", atto_guest_main((int32_t)x));
    return 0;
}
"#,
    )
    .unwrap();
    let inputs = [
        i32::MIN,
        -46342,
        -46341,
        -46340,
        -46339,
        -1,
        0,
        1,
        46339,
        46340,
        46341,
        46342,
        i32::MAX,
    ];
    let mut values = 0;
    let mut traps = 0;
    let mut denials = 0;
    for limit in [46340i32, 46341] {
        let source = format!("pub fnc main(i32 x): i32 {{ do if x >= -{limit} && x <= {limit} then return x*x; fi return 0; }}");
        let static_result = compile_static_checked_i32(&source);
        let mut objects = vec![compile_guarded_i32(&source).expect("runtime profile")];
        if limit == 46340 {
            objects.push(static_result.expect("safe full-domain square"));
        } else {
            let error = static_result.expect_err("unsafe full-domain square");
            assert!(error.contains("E_CHECKED_I32_UNPROVEN"), "{error}");
            denials += 1;
        }
        for object in objects {
            let obj = dir.join("guest.o");
            let exe = dir.join("guest");
            fs::write(&obj, object).unwrap();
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
            for x in inputs {
                let want = if x >= -limit && x <= limit {
                    i32::try_from(i128::from(x) * i128::from(x)).ok()
                } else {
                    Some(0)
                };
                let r = Command::new(&exe).arg(x.to_string()).output().unwrap();
                if let Some(v) = want {
                    assert!(r.status.success(), "limit={limit} x={x}");
                    assert_eq!(String::from_utf8(r.stdout).unwrap(), format!("{v}\n"));
                    assert!(r.stderr.is_empty());
                    values += 1;
                } else {
                    assert_eq!(r.status.signal(), Some(4), "limit={limit} x={x}");
                    assert!(r.stdout.is_empty());
                    traps += 1;
                }
            }
        }
    }
    assert_eq!((values, traps, denials), (37, 2, 1));
    println!(
        "CHECKED_I32_SQUARE_BOUNDARY_PASS values={values} traps={traps} static_denials={denials}"
    );
}
