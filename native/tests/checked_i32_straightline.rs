//! Real compiled native i32 object, observed from C, not a Rust arithmetic simulation.
use oreslang_source_rs::{compile_checked_i32, compile_checked_i64};
#[test]
fn reject_mixed_width_and_unbounded_profiles() {
    for s in [
        "pub fnc main(int x): i32 { return x; }",
        "pub fnc main(i32 x): int { return x; }",
        "pub fnc main(i32 x): i32 { const int y = 1; return x+y; }",
        "pub fnc main(i32 x): i32 { return 2147483648; }",
        "pub fnc main(i32 x): i32 { return --2147483648; }",
        "pub fnc main(i32 x): i32 { return main(x); }",
        "pub fnc main(i32 x): i32 { do if x < 0 then return x; fi return 0; }",
        "pub fnc main(i32 x): i32 { return helper(x); } pub fnc helper(i32 x): i32 { return x; }",
    ] {
        assert!(compile_checked_i32(s).is_err(), "{s}");
    }
    assert!(compile_checked_i64("pub fnc main(i32 x): i32 { return x; }").is_err());
    assert!(compile_checked_i64("pub fnc main(): int { return 42; }").is_ok());
}
#[cfg(target_os = "linux")]
#[test]
fn actual_native_i32_boundary_values_and_traps() {
    use std::{fs, os::unix::process::ExitStatusExt, process::Command};
    let dir = std::env::temp_dir().join(format!("atto-checked-i32-{}", std::process::id()));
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
    let cases = [
        ("return x;", 0),
        ("return x+1;", 1),
        ("return x-1;", 2),
        ("return x*2;", 3),
        ("return -x;", 4),
        ("const i32 unused = x+1; return 7;", 5),
        ("return -2147483648;", 6),
        ("return helper(x);", 7),
    ];
    let mut values = 0;
    let mut traps = 0;
    for (body, mode) in cases {
        let helper = if mode == 7 {
            " fnc helper(i32 a): i32 { return a+1; }"
        } else {
            ""
        };
        let source = format!("pub fnc main(i32 x): i32 {{ {body} }}{helper}");
        let object = compile_checked_i32(&source).unwrap();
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
        for x in [
            i32::MIN,
            i32::MIN + 1,
            -32768,
            -1,
            0,
            1,
            32767,
            i32::MAX - 1,
            i32::MAX,
        ] {
            let want = match mode {
                0 => Some(x),
                1 | 7 => x.checked_add(1),
                2 => x.checked_sub(1),
                3 => x.checked_mul(2),
                4 => x.checked_neg(),
                5 => x.checked_add(1).map(|_| 7),
                6 => Some(i32::MIN),
                _ => unreachable!(),
            };
            let r = Command::new(&exe).arg(x.to_string()).output().unwrap();
            if let Some(v) = want {
                assert!(r.status.success(), "{mode} {x}");
                assert_eq!(String::from_utf8(r.stdout).unwrap(), format!("{v}\n"));
                values += 1;
            } else {
                assert_eq!(r.status.signal(), Some(4), "{mode} {x}");
                assert!(r.stdout.is_empty());
                traps += 1;
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(values + traps, 72);
    println!("CHECKED_I32_STRAIGHTLINE_NATIVE_PASS values={values} traps={traps}");
}
