//! `and`/`&&`, `or`/`||` and `xor`/`^^` in guard conditions, run as native code.
use oreslang_source_rs::{compile_guarded_i32, compile_static_checked_i32};

fn guest(condition: &str) -> String {
    format!("pub fnc main(i32 x): i32 {{ do if {condition} then return 1; fi return 0; }}")
}

/// Each spelling with the truth its precedence and evaluation require.
type Case = (&'static str, fn(i32) -> bool);
const CASES: &[Case] = &[
    ("x > 0 and x < 5", |x| x > 0 && x < 5),
    ("x < 0 or x > 5", |x| !(0..=5).contains(&x)),
    ("x > 0 xor x < 5", |x| (x > 0) ^ (x < 5)),
    ("x > 0 ^^ x < 5", |x| (x > 0) ^ (x < 5)),
    // Left to right: three operands are parity, not "exactly one".
    ("x > 0 xor x > 1 ^^ x > 2", |x| (x > 0) ^ (x > 1) ^ (x > 2)),
    // xor binds tighter than and, and tighter than or.
    ("x > 0 and x > 1 xor x > 2", |x| {
        x > 0 && ((x > 1) ^ (x > 2))
    }),
    ("x > 0 xor x > 1 && x < 5", |x| ((x > 0) ^ (x > 1)) && x < 5),
    ("x > 0 or x > 1 xor x < 5", |x| x > 0 || ((x > 1) ^ (x < 5))),
    ("x eq 0 or x > 1 and x < 5", |x| x == 0 || (x > 1 && x < 5)),
];

#[test]
fn both_profiles_admit_every_spelling() {
    for (condition, _) in CASES {
        let source = guest(condition);
        compile_guarded_i32(&source).unwrap_or_else(|e| panic!("{condition}: {e}"));
        compile_static_checked_i32(&source).unwrap_or_else(|e| panic!("{condition}: {e}"));
    }
}

#[test]
fn xor_operands_must_be_safe_whichever_way_the_first_one_goes() {
    // Lazy operators skip the overflow; the eager one always reaches it.
    for (condition, admitted) in [
        ("x < 2147483647 and x + 1 > 0", true),
        ("x eq 2147483647 or x + 1 > 0", true),
        ("x < 2147483647 xor x + 1 > 0", false),
        ("x eq 2147483647 ^^ x + 1 > 0", false),
    ] {
        let result = compile_static_checked_i32(&guest(condition));
        assert_eq!(result.is_ok(), admitted, "{condition}");
        if let Err(error) = result {
            assert!(
                error.contains("E_CHECKED_I32_UNPROVEN"),
                "{condition}: {error}"
            );
        }
    }
}

#[test]
fn operators_need_boolean_operands_on_both_sides() {
    for condition in [
        "x xor 1",
        "x ^^ 1",
        "x ^^ 1 > 0",
        "x > 0 xor 1",
        "x > 0 xor",
        "xor x > 0",
        "x > 0 xor xor x > 1",
        "x > 0 XOR x > 1",
        "x > 0 and 1",
        "or x > 0",
    ] {
        assert!(
            compile_guarded_i32(&guest(condition)).is_err(),
            "{condition}"
        );
    }
}

#[cfg(unix)]
#[test]
fn compiled_guards_match_the_truth_table() {
    use std::{fs, os::unix::process::ExitStatusExt, process::Command};
    let dir = std::env::temp_dir().join(format!("atto-guard-words-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let observer = dir.join("observer.c");
    fs::write(
        &observer,
        "#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\n\
         extern int32_t atto_guest_main(int32_t);\n\
         int main(int argc,char **argv){for(int i=1;i<argc;i++)\
         printf(\"%d\\n\",atto_guest_main((int32_t)strtol(argv[i],0,10)));return 0;}\n",
    )
    .unwrap();
    let run = |id: usize, condition: &str, inputs: &[i32]| {
        let (object, exe) = (dir.join(format!("{id}.o")), dir.join(format!("guest{id}")));
        fs::write(&object, compile_guarded_i32(&guest(condition)).unwrap()).unwrap();
        let link = Command::new("cc")
            .arg(&observer)
            .arg(&object)
            .arg("-o")
            .arg(&exe)
            .output()
            .unwrap();
        assert!(
            link.status.success(),
            "{}",
            String::from_utf8_lossy(&link.stderr)
        );
        Command::new(&exe)
            .args(inputs.iter().map(i32::to_string))
            .output()
            .unwrap()
    };
    let inputs = [i32::MIN, -1, 0, 1, 2, 3, 4, 5, 6, i32::MAX];
    // One thread per guest: linking and first launch dominate the run time.
    std::thread::scope(|scope| {
        for (id, (condition, truth)) in CASES.iter().enumerate() {
            let (run, inputs) = (&run, &inputs);
            scope.spawn(move || {
                let out = run(id, condition, inputs);
                assert!(out.status.success(), "{condition}");
                let want: String = inputs
                    .iter()
                    .map(|&x| if truth(x) { "1\n" } else { "0\n" })
                    .collect();
                assert_eq!(String::from_utf8(out.stdout).unwrap(), want, "{condition}");
            });
        }
        // The right operand of xor runs after either outcome of the left one.
        for (id, condition) in ["x < 0 xor x + 1 > 0", "x > 0 xor x + 1 > 0"]
            .iter()
            .enumerate()
        {
            let run = &run;
            scope.spawn(move || {
                let out = run(100 + id, condition, &[i32::MAX]);
                assert!(
                    out.status.signal().is_some(),
                    "{condition}: overflow must trap"
                );
            });
        }
    });
    fs::remove_dir_all(&dir).unwrap();
}
