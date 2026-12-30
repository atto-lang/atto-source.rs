//! Mixed actor guest qualification. Explicit host schedule, not parallel execution.
use std::io::Write;
use std::process::{Command, Stdio};
fn run_scheduled(name: &str, actor_types: &[&str], actor_src: &str,
                 groups: &[&[i64]], schedule: &[usize], expected_lines: &[&str]) {
    assert_eq!(schedule.len(), groups.iter().map(|g| g.len()).sum::<usize>());
    for (i,g) in groups.iter().enumerate() {
        assert_eq!(schedule.iter().filter(|&&x| x == i).count(),g.len());
    }
    assert_eq!(actor_types.len(),groups.len());
    let mut sends = String::new();
    for (i, mail) in groups.iter().enumerate() {
        sends.push_str(&format!("  val device{i} = spawn {}();\n", actor_types[i]));
        for value in *mail {
            sends.push_str(&format!("  device{i}.send({value});\n"));
        }
    }
    let guest = format!("{actor_src}\npub fnc main(): int {{\n{sends}\n  return 0;\n}}\n");
    let wasm = atto_compiler::compile(&guest)
        .unwrap_or_else(|err| panic!("{name}: failed to compile real actor source: {err}"));
    assert!(wasm.starts_with(b"\0asm\x01\0\0\0"), "actor Wasm magic");
    assert_eq!(wasm, atto_compiler::compile(&guest).expect("deterministic actor compilation"));
    let script = r#"
const fs = require('node:fs');
const bytes = fs.readFileSync(0);
if (!WebAssembly.validate(bytes)) throw Error('invalid actor guest wasm');
const module = new WebAssembly.Module(bytes);
const imports = new Set(['print_i64','print_bool','print_str','print_newline',
                         'print_f64','actor_spawn','actor_send']);
for (const imp of WebAssembly.Module.imports(module)) {
  if (imp.module !== 'atto' || !imports.has(imp.name))
    throw Error('untrusted import ' + imp.module + '.' + imp.name);
}
const actors = [], lines = [];
let line = '';
const decoder = new TextDecoder();
function host(holder) {
  return {
    print_i64: val => { line += String(val); },
    print_bool: val => { line += val ? 'true' : 'false'; },
    print_f64: val => { line += String(val); },
    print_str: (off,len) => {
      const memory = holder.inst?.exports?.memory;
      if (!memory) throw Error('missing per-instance guest memory');
      line += decoder.decode(new Uint8Array(memory.buffer,off,len));
    },
    print_newline: () => { lines.push(line); line=''; },
    actor_spawn: type => {
      if (actors.length >= 8) throw Error('exhausted bounded actor host slots');
      const h = {inst:null};
      const inst = new WebAssembly.Instance(module,{atto:host(h)});
      h.inst=inst;
      if (!inst.exports.actor_init || !inst.exports.actor_receive)
        throw Error('missing actual actor ABI exports');
      inst.exports.actor_init(type);
      const id = actors.length;
      actors.push({type,inst,queue:[]});
      return id;
    },
    actor_send: (ref,value) => {
      const actor=actors[ref];
      if (!actor || actor.queue.length >= 128) throw Error('invalid or full mailbox');
      actor.queue.push(value);
    },
  };
}
const mainHost = {inst:null};
const main = new WebAssembly.Instance(module,{atto:host(mainHost)});
mainHost.inst=main;
if (String(main.exports.main()) !== '0') throw Error('Atto main failed');
const schedule = JSON.parse(process.argv[2]);
const offsets = actors.map(() => 0);
for (const id of schedule) {
  const actor = actors[id];
  if (!actor || actor.inst === main || offsets[id] >= actor.queue.length)
    throw Error('invalid dispatch schedule');
  const before = lines.length;
  const sequence = offsets[id]++;
  actor.inst.exports.actor_receive(actor.type, actor.queue[sequence], BigInt(sequence));
  if (actor.inst.exports.panic_code.value !== 0 || line !== '' || lines.length !== before + 1)
    throw Error('invalid per-dispatch observation');
}
if (actors.some((actor,id)=>offsets[id] !== actor.queue.length))
  throw Error('undelivered messages');

if (main.exports.panic_code.value !== 0) throw Error('main panic');
if (line !== '') throw Error('unterminated output');
const got = lines.join(',');
if (got !== process.argv[1])
  throw Error('actor output mismatch: got ['+got+'] expected ['+process.argv[1]+']');
console.log('VHW_ACTOR_EXECUTED '+lines.length+' lines panic=0 actors='+actors.length);
"#;
    let expected = expected_lines.join(",");
    let dispatch = format!("[{}]", schedule.iter().map(usize::to_string).collect::<Vec<_>>().join(","));
    let mut child = Command::new("node").args(["-e", script, &expected, &dispatch])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node.js is required for real actor WebAssembly tests");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let result = child.wait_with_output().expect("actor execution result");
    assert!(result.status.success(), "{name}: actual actor guest failed: {}",
            String::from_utf8_lossy(&result.stderr));
    let out = String::from_utf8(result.stdout).expect("UTF8 actor receipt");
    assert!(out.contains("VHW_ACTOR_EXECUTED"), "{name}: missing host receipt: {out}");
    println!("VHW_ACTOR_GUEST name={name} {}", out.trim());
}


#[test]
#[ignore = "merged failing (fails on its own PR head): fixture calls a file-level helper from an actor, which actor isolation (E_ISOLATION) forbids; restructure as an explicit import"]
fn timeline_restart_and_dsp_interleaved(){
 let source=format!("{}\n{}\n{}\n{}",
 include_str!("vrtl-composed/scalar.atto"), include_str!("vrtl-composed/timeline.atto"),
 include_str!("vrtl-composed/restart.atto"), include_str!("vrtl-composed/dsp.atto"));
 let clock=[2,-2,-2,-1,-4,-3];
 let restart=[0,1,9,10,-1,-2];
 let dsp=[-4,1,5,-3,9,-65536];
 let schedule:Vec<_>=(0..6).flat_map(|_|[0,1,2]).collect();
 run_scheduled("mixed-actors",&["VirtualTimeline","VirtualRestartBudget","VirtualMovingAverage"],&source,
 &[&clock,&restart,&dsp],&schedule,
 &["1","1","-4","1","2","-1","2","-3","0","2","1","1","2","1","3","0","10","65536"]);
}
