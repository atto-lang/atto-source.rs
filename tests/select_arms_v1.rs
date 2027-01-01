//! The shared select-arms corpus: rejections match byte for byte, and every
//! accepted program runs as guest Wasm. Node is the engine and is required.
use std::{fs, process::Command};

#[test]
fn corpus() {
    let text = include_str!("select_arms_v1/corpus.txt");
    let dir = std::env::temp_dir().join(format!("atto-rs-select-arms-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (mut plan, mut rejected) = (String::new(), 0);
    for record in text.split("=== ").skip(1) {
        let (name, rest) = record.split_once("\n--- ").unwrap();
        let (expect, rest) = rest.split_once('\n').unwrap();
        let (source, output) = rest.split_once("--- output\n").unwrap();
        let compiled = atto_compiler::compile_select_arms_v1(source);
        if expect.starts_with("reject") {
            assert_eq!(compiled.unwrap_err(), output.trim_end(), "{name}");
            rejected += 1;
            continue;
        }
        let bytes = compiled.unwrap_or_else(|e| panic!("{name}: {e}"));
        fs::write(dir.join(format!("{name}.wasm")), bytes).unwrap();
        plan.push_str(&format!("{name} {}\n", expect.strip_prefix("result ").unwrap_or("fault")));
    }
    assert!(plan.lines().count() >= 40 && rejected >= 60, "corpus is truncated");
    fs::write(dir.join("plan.txt"), &plan).unwrap();
    let engine = dir.join("run.cjs");
    fs::write(&engine, r#"
const fs = require('node:fs'), assert = require('node:assert/strict'), dir = __dirname;
let ran = 0;
for (const line of fs.readFileSync(dir + '/plan.txt', 'utf8').trim().split('\n')) {
  const [name, want] = line.split(' ');
  const module = new WebAssembly.Module(fs.readFileSync(`${dir}/${name}.wasm`)), imports = {};
  for (const i of WebAssembly.Module.imports(module))
    (imports[i.module] ??= {})[i.name] = () => { throw Error('unexpected host call ' + i.name); };
  const {main} = new WebAssembly.Instance(module, imports).exports;
  if (want === 'fault') assert.throws(main, WebAssembly.RuntimeError, name);
  else assert.equal(String(main()), want, name);
  ran++;
}
console.log(ran);
"#).unwrap();
    let out = Command::new("node").arg(&engine).output().expect("node is required");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), plan.lines().count().to_string());
    fs::remove_dir_all(dir).unwrap();
}
