//! Real compiled Atto timeline actor in a serial per-instance Wasm host.
use std::io::Write;
use std::process::{Command, Stdio};
fn run_actor(name: &str, actor_type: &str, actor_src: &str,
             mail: &[i64], expected_lines: &[&str]) {
    run_actors(name, actor_type, actor_src, &[mail], expected_lines);
}

fn run_actors(name: &str, actor_type: &str, actor_src: &str,
              groups: &[&[i64]], expected_lines: &[&str]) {
    let mut sends = String::new();
    for (i, mail) in groups.iter().enumerate() {
        sends.push_str(&format!("  val device{i} = spawn {actor_type}();\n"));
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
for (const actor of actors) {
  if (actor.inst === main) throw Error('actor not isolated');
  let sequence=0n;
  for (const value of actor.queue)
    actor.inst.exports.actor_receive(actor.type,value,sequence++);
  if (actor.inst.exports.panic_code.value !== 0)
    throw Error('actor panic code ' + actor.inst.exports.panic_code.value);
}
if (main.exports.panic_code.value !== 0) throw Error('main panic');
if (line !== '') throw Error('unterminated output');
const got = lines.join(',');
if (got !== process.argv[1])
  throw Error('actor output mismatch: got ['+got+'] expected ['+process.argv[1]+']');
console.log('VHW_ACTOR_EXECUTED '+lines.length+' lines panic=0 actors='+actors.length);
"#;
    let expected = expected_lines.join(",");
    let mut child = Command::new("node").args(["-e", script, &expected])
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

const SOURCE: &str = include_str!("vrtl-timeline/timeline_actor.atto");
#[test]
fn timeline_order_capacity_and_due() {
    run_actor("timeline", "VirtualTimeline", SOURCE,
      &[3,1,2,-1,-2,-1,-1,0,-2,-2,-1,-3,-4,-9],
      &["1","2","-11","-12","1","1","-12","-10","2","3","3","0","3","-13"]);
}
#[test]
fn timeline_independent_instances() {
    run_actors("timeline-two","VirtualTimeline",SOURCE,
      &[&[2,-2,-2,-1,-4],&[-4,-3,0,-1,-1]],
      &["1","1","2","2","2","0","0","1","0","-12"]);
}
#[test]
fn timeline_equal_deadlines_and_zero() {
    run_actor("timeline-equal","VirtualTimeline",SOURCE,
      &[0,0,-1,-1,-1,-3,-2,0],
      &["1","2","0","0","-12","0","1","-10"]);
}
