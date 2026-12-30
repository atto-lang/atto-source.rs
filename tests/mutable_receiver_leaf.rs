//! Standalone production CLI regression. Run with ATTOC=/path/to/attoc,
//! or as a Cargo integration test.
use std::{fs, process::Command};

const SOURCE: &str = r#"define class Cursor as
  let mut int used = 0;
  pub advance(mut self)(int amount): int {
    self.used = self.used + amount;
    return self.used;
  }
end
pub fnc main(): int {
  let mut Cursor b = new Cursor();
  return b.advance(42);
}"#;

#[test]
fn scalar_receiver_calls_and_rejections() {
    let compiler = std::env::var_os("ATTOC")
        .or_else(|| option_env!("CARGO_BIN_EXE_attoc").map(Into::into))
        .expect("set ATTOC");
    let dir = std::env::temp_dir().join(format!("atto-receiver-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let input = dir.join("main.atto");
    let wasm = dir.join("main.wasm");
    for (old, new, expected) in [
        ("", "", ""),
        ("let mut Cursor", "val Cursor", "E_OWNERSHIP"),
        (
            "return b.advance",
            "val Cursor c = take! b; return b.advance",
            "E_MOVED",
        ),
        (
            "return b.advance(42);",
            "val x = borrow! b; return b.advance(42) + x.advance(1);",
            "E_BORROW",
        ),
        (
            "return b.advance",
            "val x = borrow! b; return x.advance",
            "E_BORROW",
        ),
        (
            "return b.advance",
            "val x = b; return x.advance",
            "E_OWNERSHIP",
        ),
        ("(mut self)", "", "E_OWNERSHIP"),
        ("let mut int used", "val int used", "E_IMMUTABLE"),
        ("b.advance(42)", "b.advance(b.advance(1))", "E_UNSUPPORTED"),
        (
            "return self.used;",
            "return self.advance(2);",
            "E_UNSUPPORTED",
        ),
        ("int amount", "Cursor amount", "E_UNSUPPORTED"),
    ] {
        let src = SOURCE.replacen(old, new, 1);
        if !expected.is_empty() {
            assert_ne!(src, SOURCE);
        }
        fs::write(&input, &src).unwrap();
        let result = Command::new(&compiler)
            .arg(&input)
            .arg("-o")
            .arg(&wasm)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&result.stderr);
        if expected.is_empty() {
            assert!(result.status.success(), "{err}");
            assert!(Command::new("node").args(["-e",r#"
            const moduleBytes = require('node:fs').readFileSync(process.argv[1]);
            const {main, panic_code} = new WebAssembly.Instance(new WebAssembly.Module(moduleBytes)).exports;
            if (main() !== 42n || panic_code.value) throw Error('bad receiver result');
            "#]).arg(&wasm).status().unwrap().success());
            fs::remove_file(&wasm).unwrap();
        } else {
            assert_eq!(result.status.code(), Some(1), "{src}: {err}");
            assert!(err.contains(&format!(": {expected}:")), "{src}: {err}");
            assert!(!wasm.exists());
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
