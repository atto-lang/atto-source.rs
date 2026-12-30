//! Production CLI checks. Run via Cargo or set ATTOC with a standalone rustc test.
use std::{fs, process::Command};

#[test]
fn embedded_class_ownership_and_selection() {
    let compiler = std::env::var_os("ATTOC")
        .or_else(|| option_env!("CARGO_BIN_EXE_attoc").map(Into::into))
        .unwrap();
    let dir = std::env::temp_dir().join(format!("atto-class-import-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let input = dir.join("guest.atto");
    let wasm = dir.join("out.wasm");
    let header = "import class SmallAsciiBuilder from \"atto.alloc/small_ascii_builder\";";
    let cases = [
  (header,"let mut SmallAsciiBuilder b = new SmallAsciiBuilder(); if !b.append(42) then return 1; fi return b.byte_at(0);",""),
  ("import class SmallAsciiBuilder from alloc.small_ascii_builder;","let mut SmallAsciiBuilder b = new SmallAsciiBuilder(); if !b.append(42) then return 1; fi return b.byte_at(0);",""),
  (header,"let mut SmallAsciiBuilder b = new SmallAsciiBuilder(); val x = take! b; return b.byte_len();","E_MOVED"),
  (header,"let mut SmallAsciiBuilder b = new SmallAsciiBuilder(); val x = borrow! b; if b.append(5) then return x.byte_len(); fi return 1;","E_BORROW"),
  (header,"val SmallAsciiBuilder b = new SmallAsciiBuilder(); if b.append(5) then return 2; fi return 1;","E_OWNERSHIP"),
  (header,"val SmallAsciiBuilder b = new SmallAsciiBuilder(); return b.bits;","E_PRIVATE"),
  ("import class Fake from alloc.small_ascii_builder;","return 0;","E_UNBOUND"),
  ("import class SmallAsciiBuilder from core.small_ascii_builder;","return 0;","E_IMPORT"),
  ("import module small_ascii_builder from alloc.small_ascii_builder;","return 0;","E_IMPORT"),
  ("import class SmallAsciiBuilder from alloc.small_ascii_builder; import class SmallAsciiBuilder from alloc.small_ascii_builder;","return 0;","E_DUPLICATE"),
 ];
    for (prefix, body, code) in cases {
        let src = format!("{prefix}\npub fnc main(): int {{ {body} }}\n");
        fs::write(&input, &src).unwrap();
        let result = Command::new(&compiler)
            .arg(&input)
            .arg("-o")
            .arg(&wasm)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&result.stderr);
        if code.is_empty() {
            assert!(result.status.success(), "{src} {err}");
            assert!(Command::new("node").args(["-e","const m=new WebAssembly.Instance(new WebAssembly.Module(require('fs').readFileSync(process.argv[1]))); if(m.exports.main()!==42n||m.exports.panic_code.value) process.exit(1)"]).arg(&wasm).status().unwrap().success());
            fs::remove_file(&wasm).unwrap();
        } else {
            assert_eq!(result.status.code(), Some(1), "{src} {err}");
            assert!(err.contains(&format!(": {code}:")), "{src} {err}");
            assert!(!wasm.exists());
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
