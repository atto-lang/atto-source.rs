//! Programs with a known answer: the value that `main` returns, or the error code.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};
pub use Want::*;

pub enum Want {
    /// `main` returns this number.
    Runs(i64),
    /// Compilation stops with this code and emits nothing.
    Rejected(&'static str),
}
pub type Case = (&'static str, Want, &'static str);

/// Compile every case, then run the accepted ones in one Node.js process.
pub fn check(cases: &[Case]) {
    let mut wrong = Vec::new();
    let mut guests = String::new();
    for (id, want, source) in cases {
        match (want, compile(source)) {
            (Runs(value), Ok(wasm)) => {
                let hex = wasm.iter().fold(String::new(), |mut hex, byte| {
                    hex.push_str(&format!("{byte:02x}"));
                    hex
                });
                guests.push_str(&format!("{id} {value} {hex}\n"));
            }
            (Rejected(code), Err(error)) if error.code == *code => {}
            (Runs(_), Err(error)) => wrong.push(format!("{id}: must run, got {error}")),
            (Rejected(code), Ok(_)) => wrong.push(format!("{id}: must be rejected with {code}")),
            (Rejected(code), Err(error)) => wrong.push(format!("{id}: expected {code}, got {error}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    if guests.is_empty() { return; }
    let script = r#"
        const deny = () => { throw Error('unexpected host effect'); };
        let bad = 0, ran = 0;
        for (const line of require('node:fs').readFileSync(0, 'utf8').trim().split('\n')) {
            const [id, want, hex] = line.split(' ');
            const module = new WebAssembly.Module(Buffer.from(hex, 'hex'));
            const imports = {};
            for (const i of WebAssembly.Module.imports(module)) (imports[i.module] ??= {})[i.name] = deny;
            const guest = new WebAssembly.Instance(module, imports).exports;
            const got = guest.main();
            ran++;
            if (got !== BigInt(want) || (guest.panic_code && guest.panic_code.value !== 0)) {
                bad++; console.error(id + ': expected ' + want + ', got ' + got);
            }
        }
        if (bad) process.exit(1);
        console.log('ran ' + ran);
    "#;
    let mut node = Command::new("node").args(["-e", script])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    node.stdin.take().unwrap().write_all(guests.as_bytes()).unwrap();
    let out = node.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.stdout, format!("ran {}\n", guests.lines().count()).as_bytes());
}
