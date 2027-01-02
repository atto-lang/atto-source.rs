//! Four small profiles read programs on their own. Each accepts `set a <- b`.
use std::process::Command;

fn check(name: &str, source: &str) -> (bool, String) {
    let dir = std::env::temp_dir().join(format!("atto-set-arrow-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temporary folder");
    let file = dir.join("main.atto");
    std::fs::write(&file, source).expect("program");
    let out = Command::new(env!("CARGO_BIN_EXE_attoc")).arg(&file).arg("-o").arg(dir.join("out.wasm"))
        .output().expect("compiler");
    std::fs::remove_dir_all(&dir).expect("remove temporary folder");
    (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn a_generator_updates_a_live_local() {
    let program = "fnc *gen down(int limit): Generator<int> {\n  let count = 0;\n  let base = 10;\n  \
        while count < limit do\n    set count <- count + 1;\n    set base <- base - 2;\n    yield base * count;\n  done\n}\n\
        pub fnc main(): int {\n  let sum = 0;\n  for value in down(3) do set sum <- sum + value; done\n  return sum;\n}\n";
    let (ok, error) = check("generator", program);
    assert!(ok, "{error}");
}

#[test]
fn a_cooperative_actor_updates_its_total() {
    let (ok, error) = check("cooperate", include_str!("fixtures/m8/cooperative_sum.atto"));
    assert!(ok, "{error}");
    let (ok, _) = check("no-set", &include_str!("fixtures/m8/cooperative_sum.atto").replace("set i <-", "i <-"));
    assert!(!ok, "a bare arrow needs set");
}
