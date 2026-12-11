//! Current-main combined index/function coverage contract. No full-site claims.
use std::{io::Write, path::PathBuf, process::{Command,Stdio}, sync::atomic::{AtomicUsize,Ordering}};
static NEXT:AtomicUsize=AtomicUsize::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new()->Self {
        let p=std::env::temp_dir().join(format!("atto-tooling-combined-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
        std::fs::create_dir(&p).unwrap();Self(p)
    }
}
impl Drop for Temp {fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
#[test]
fn independent_index_mode_preserves_function_coverage_and_guest_result() {
    let t=Temp::new();
    std::fs::write(t.0.join("case.atto"),"fnc helper(int x) -> int { return x + 1; } fnc main() -> int { return helper(41); }").unwrap();
    let run=|args:&[&str]| {
        let out=Command::new(env!("CARGO_BIN_EXE_attoc")).current_dir(&t.0).args(args).output().unwrap();
        assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));
    };
    run(&["case.atto","-o","plain.wasm"]);
    run(&["--index","plain.jsonl","--index-unit","case.atto","case.atto","-o","index.wasm"]);
    run(&["--coverage=functions","case.atto","-o","cov.wasm"]);
    run(&["--coverage=functions","--index","cov.jsonl","--index-unit","case.atto","case.atto","-o","both.wasm"]);
    let read=|name:&str| std::fs::read(t.0.join(name)).unwrap();
    assert_eq!(read("plain.wasm"),read("index.wasm"));
    assert_eq!(read("cov.wasm"),read("both.wasm"));
    assert_eq!(read("plain.jsonl"),read("cov.jsonl"));
    let facts=String::from_utf8(read("plain.jsonl")).unwrap();
    assert!(facts.contains("\"outcome\":\"accepted\""));
    for id in ["helper/1","main/0"] {
        assert!(facts.contains(&format!("\"id\":\"{id}/site/0\"")),"missing checked site {id}");
    }
    // The runtime function ordinals are not asserted to equal index site IDs.
    let script=r#"
const fs=require('node:fs');
const [enabled]=process.argv.slice(1);
const module=new WebAssembly.Module(fs.readFileSync(0));
const e=new WebAssembly.Instance(module,{}).exports;
const names=Object.keys(e).filter(k=>k.startsWith('__atto_cov_'));
const maps=WebAssembly.Module.customSections(module,'atto.coverage.functions.v1');
if(enabled==='yes'){
 if(names.length!==2||maps.length!==1)throw Error('coverage inventory');
 for(const k of names)if(!k.startsWith('__atto_cov_fn_')||typeof e[k]!=='function'||e[k]()!==0)throw Error('getter admission');
}else if(names.length||maps.length)throw Error('disabled coverage leaked');
for(let i=0;i<3;i++)if(e.main()!==42n||e.panic_code.value!==0)throw Error('guest semantics');
for(const k of names)if(e[k]()!==3)throw Error('counter mismatch');
"#;
    for (file,enabled) in [("plain.wasm","no"),("index.wasm","no"),("cov.wasm","yes"),("both.wasm","yes")] {
        let mut child=Command::new("node").arg("-e").arg(script).arg("--").arg(enabled)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("Node required");
        child.stdin.take().unwrap().write_all(&read(file)).unwrap();
        let out=child.wait_with_output().unwrap();
        assert!(out.status.success(),"{file}: {}",String::from_utf8_lossy(&out.stderr));
    }
}
