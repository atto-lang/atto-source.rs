//! Actual statically admitted Atto source -> native object -> C ABI guest.
#[cfg(target_os = "linux")]
#[test]
fn checked_scale_native() {
    use oreslang_source_rs::{compile_static_checked_i32, compile_static_checked_i32_scale};
    use std::{collections::BTreeSet, fs, path::PathBuf, process::Command};

    let dir = std::env::temp_dir().join(format!("atto-i32-scale-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    struct Cleanup(PathBuf);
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
int main(int argc,char**argv){
 if(argc!=2)return 65;
 char* end; errno=0;
 intmax_t n=strtoimax(argv[1],&end,10);
 if(errno || end==argv[1] || *end || n<INT32_MIN || n>INT32_MAX)return 65;
 printf("%" PRId32 "\n",atto_guest_main((int32_t)n));return 0;
}
"#,
    )
    .unwrap();
    let link = |object: Vec<u8>, label: &str| {
        let obj = dir.join(format!("{label}.o"));
        let exe = dir.join(label);
        fs::write(&obj, object).unwrap();
        let result = Command::new("cc")
            .args(["-std=c11", "-Wall", "-Wextra", "-Werror"])
            .arg(&observer)
            .arg(obj)
            .arg("-o")
            .arg(&exe)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        exe
    };
    let source = |lo: i64, hi: i64, expr: &str| {
        format!("pub fnc main(i32 x): i32 {{ do if x >= {lo} && x <= {hi} then return {expr}; fi return 0; }}")
    };
    let mut objects = 0;
    let mut values = 0;
    let mut denials = 0;
    let min = i64::from(i32::MIN);
    let max = i64::from(i32::MAX);
    for k in 1..=30 {
        let m = 1_i64 << k;
        let (lo, hi) = (min / m, max / m);
        for expr in [format!("x * {m}"), format!("{m} * x")] {
            let code = source(lo, hi, &expr);
            let baseline = link(compile_static_checked_i32(&code).unwrap(), "baseline");
            let optimized = link(compile_static_checked_i32_scale(&code).unwrap(), "optimized");
            objects += 2;
            let inputs = BTreeSet::from([
                min, max, lo - 1, lo, lo + 1, hi - 1, hi, hi + 1, -1, 0, 1,
            ]);
            for x in inputs {
                let expected = if (lo..=hi).contains(&x) { x * m } else { 0 };
                for exe in [&baseline, &optimized] {
                    let result = Command::new(exe).arg(x.to_string()).output().unwrap();
                    assert!(result.status.success(), "factor={m} x={x}");
                    assert_eq!(result.stdout, format!("{expected}\n").into_bytes());
                    assert!(result.stderr.is_empty());
                }
                values += 1;
            }
            for (l, h) in [(lo - 1, hi), (lo, hi + 1)] {
                let error = compile_static_checked_i32_scale(&source(l, h, &expr))
                    .expect_err("unsafe scale interval");
                assert!(error.contains("E_CHECKED_I32_UNPROVEN"), "{error}");
                denials += 1;
            }
        }
    }
    let mut retained_cases = 0;
    for expr in ["x * 0", "x * 1", "x * 3", "x * -2", "(x + 1) * 2"] {
        let code = source(-10, 10, expr);
        let baseline = link(compile_static_checked_i32(&code).unwrap(), "baseline");
        let optimized = link(compile_static_checked_i32_scale(&code).unwrap(), "optimized");
        for x in -11..=11 {
            let a = Command::new(&baseline).arg(x.to_string()).output().unwrap();
            let b = Command::new(&optimized).arg(x.to_string()).output().unwrap();
            assert!(a.status.success() && b.status.success());
            assert_eq!(a.stdout, b.stdout);
            assert!(a.stderr.is_empty() && b.stderr.is_empty());
            retained_cases += 1;
        }
    }
    let dead = "pub fnc main(i32 x): i32 { do if x < -2147483648 then return x * 2; fi return 0; }";
    let exe = link(compile_static_checked_i32_scale(dead).unwrap(), "dead");
    let result = Command::new(exe).arg(min.to_string()).output().unwrap();
    assert!(result.status.success());
    assert_eq!(result.stdout, b"0\n");
    assert_eq!((objects, denials, retained_cases), (120, 120, 115));
    println!("RUST_I32_SCALE_PASS objects={objects} values={values} static_denials={denials} retained_cases={retained_cases} dead=1");
}
