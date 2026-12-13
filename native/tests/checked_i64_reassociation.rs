#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use oreslang_source_rs::compile_checked_i64;
use std::{fs, os::unix::process::ExitStatusExt, path::PathBuf, process::Command};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn checked_reassociation_full_width_native() {
    let dir =
        Scratch(std::env::temp_dir().join(format!("atto-reassociation-{}", std::process::id())));
    fs::create_dir(&dir.0).unwrap();
    let source = "pub fnc left(int a,int b,int c): int {return (a+b)+c;} pub fnc right(int a,int b,int c): int {return a+(b+c);}";
    let object = dir.0.join("guest.o");
    let bytes = compile_checked_i64(source).expect("checked source must compile");
    assert!(bytes.starts_with(b"\x7fELF"));
    fs::write(&object, bytes).unwrap();
    let driver = dir.0.join("driver.c");
    fs::write(
        &driver,
        r#"#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
extern int64_t left(int64_t,int64_t,int64_t);
extern int64_t right(int64_t,int64_t,int64_t);
int main(int argc,char **argv) {
 if(argc!=5) return 65;
 int64_t a=strtoimax(argv[2],0,10), b=strtoimax(argv[3],0,10), c=strtoimax(argv[4],0,10);
 printf("%" PRId64 "\n",argv[1][0]=='l'?left(a,b,c):right(a,b,c));
 return 0;
}
"#,
    )
    .unwrap();
    let exe = dir.0.join("guest");
    let linked = Command::new("cc")
        .args(["-O2", "-Wall", "-Wextra", "-Werror"])
        .arg(&driver)
        .arg(&object)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(linked.status.success(), "{:?}", linked);
    let edge = [i64::MIN, -1, 0, 1, i64::MAX];
    let mut counts = [0; 2];
    let mut distinct = 0;
    for a in edge {
        for b in edge {
            for c in edge {
                let l = a.checked_add(b).and_then(|v| v.checked_add(c));
                let r = b.checked_add(c).and_then(|v| a.checked_add(v));
                if l != r {
                    distinct += 1;
                }
                for (name, expected) in [("left", l), ("right", r)] {
                    let observed = Command::new(&exe)
                        .arg(name)
                        .args([a.to_string(), b.to_string(), c.to_string()])
                        .current_dir(&dir.0)
                        .output()
                        .unwrap();
                    match expected {
                        Some(v) => {
                            assert!(
                                observed.status.success(),
                                "{name} {a} {b} {c}: {:?}",
                                observed
                            );
                            assert_eq!(observed.stdout, format!("{v}\n").as_bytes());
                            counts[0] += 1;
                        }
                        None => {
                            assert_eq!(
                                observed.status.signal(),
                                Some(4),
                                "{name} {a} {b} {c}: {:?}",
                                observed
                            );
                            assert!(observed.stdout.is_empty());
                            counts[1] += 1;
                        }
                    }
                    assert!(observed.stderr.is_empty());
                }
            }
        }
    }
    assert_eq!(counts.iter().sum::<i32>(), 250);
    assert!(counts[0] > 0 && counts[1] > 0 && distinct > 0);
    println!(
        "RUST_REASSOCIATION_PASS cases=250 returns={} traps={} distinct={}",
        counts[0], counts[1], distinct
    );
}
