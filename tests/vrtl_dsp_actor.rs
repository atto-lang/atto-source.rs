//! Real compiled Atto timeline actor in a serial per-instance Wasm host.
use std::io::Write;
use std::process::{Command, Stdio};
fn run_actor(name: &str, actor_type: &str, actor_src: &str,
             mail: &[i64], expected_lines: &[&str]) {
    run_actors(name, actor_type, actor_src, &[mail], expected_lines);
}

fn run_actors(name: &str, actor_type: &str, actor_src: &str,
              groups: &[&[i64]], expected_lines: &[&str]) {
    let schedule: Vec<usize> = groups.iter().enumerate()
        .flat_map(|(i, group)| std::iter::repeat(i).take(group.len())).collect();
    run_scheduled(name, actor_type, actor_src, groups, &schedule, expected_lines);
}

fn run_scheduled(name: &str, actor_type: &str, actor_src: &str,
                 groups: &[&[i64]], schedule: &[usize], expected_lines: &[&str]) {
    assert_eq!(schedule.len(), groups.iter().map(|g| g.len()).sum::<usize>());
    for (i,g) in groups.iter().enumerate() {
        assert_eq!(schedule.iter().filter(|&&x| x == i).count(),g.len());
    }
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
    let mut child = Command::new("node").args(["-e", script, "--", &expected, &dispatch])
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

const SCALAR:&str=include_str!("vrtl-dsp-actor/moving_average.atto");
const ORIGINAL_ACTOR:&str=include_str!("vrtl-dsp-actor/moving_average_actor.atto");
const ACTOR:&str=include_str!("vrtl-dsp-actor/moving_average_actor_isolated.atto");

#[test]
fn implicit_same_file_callable_still_rejects(){
 let guest=format!("{SCALAR}\n{ORIGINAL_ACTOR}\npub fnc main(): int {{ val device = spawn VirtualMovingAverage(); device.send(1); return 0; }}");
 let error=atto_compiler::compile(&guest).expect_err("implicit actor dependency must reject");
 assert_eq!(error.code,"E_ISOLATION");
 assert!(error.message.contains("vrtl_dsp_average"), "{error}");
}

fn reference(mail:&[i64])->Vec<String>{
 let mut q=std::collections::VecDeque::new();
 mail.iter().map(|&m|{
  let n=if m == -65536 {q.clear();65536}
  else if !(-32768..=32767).contains(&m) {65537}
  else {if q.len()==3 {q.pop_front();}q.push_back(m);q.iter().sum::<i64>()/q.len() as i64};
  n.to_string()
 }).collect()
}
#[test]
fn rolling_reset_and_invalid(){
 let source=ACTOR;
 let mail=[-4,1,5,-3,9,32768,0,-65536,-32768,32767,0,i64::MAX,i64::MIN,4];
 let expected=reference(&mail);
 assert_eq!(&expected[..11], &["-4","-1","0","1","3","65537","2","65536","-32768","0","0"]);
 run_actor("dsp","VirtualMovingAverage",source,&mail,&expected.iter().map(String::as_str).collect::<Vec<_>>());
}
#[test]
fn rolling_independent_instances(){
 let source=ACTOR;
 let a=[-32768,-32768,-32768,32767,32767,32767,-65536,0];
 let b=[3,6,9,12,32768,-65536,-1,0];
 let expected:Vec<_>=reference(&a).into_iter().chain(reference(&b)).collect();
 run_actors("dsp-two","VirtualMovingAverage",source,&[&a,&b],&expected.iter().map(String::as_str).collect::<Vec<_>>());
}
#[test]
fn rolling_boundary_sequence(){
 let source=ACTOR;
 let alphabet=[-32768,-1,0,1,32767];
 let mut mail=Vec::new();
 for a in alphabet {for b in alphabet {mail.extend([-65536,a,b,32768,-a.min(32767)-1]);}}
 assert_eq!(mail.len(),125);
 let expected=reference(&mail);
 run_actor("dsp-boundaries","VirtualMovingAverage",source,&mail,&expected.iter().map(String::as_str).collect::<Vec<_>>());
}

#[test]
fn rolling_interleaved_instances(){
 let source=ACTOR;
 let a=[-32768,-32768,-32768,32767,32767,32767,-65536,0];
 let b=[3,6,9,12,32768,-65536,-1,0];
 let ra=reference(&a);let rb=reference(&b);
 let expected:Vec<_>=ra.iter().zip(&rb).flat_map(|(a,b)|[a.as_str(),b.as_str()]).collect();
 let schedule:Vec<_>=(0..a.len()).flat_map(|_|[0,1]).collect();
 run_scheduled("dsp-interleaved","VirtualMovingAverage",source,&[&a,&b],&schedule,&expected);
}

// The guest oracle can begin with a negative value; Node must treat it as data.
#[test]
fn negative_oracle_is_not_a_node_option(){
    let output=Command::new("node").args(["-e",
        "if(process.argv[1]!=='-4,-1,0'||process.argv[2]!=='[0,0,0]')process.exit(1)",
        "--","-4,-1,0","[0,0,0]"]).output().expect("Node.js is required");
    assert!(output.status.success(),"negative oracle argv regression: {}",String::from_utf8_lossy(&output.stderr));
}
