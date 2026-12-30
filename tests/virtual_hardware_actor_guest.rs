//! Exercises real Atto actor receive handlers in separate WebAssembly instances.
//! The Node host is intentionally serial and deny-by-default. This proves
//! guest message ordering/state and stale-ticket rejection, NOT threading, KVM,
//! production authentication, native AOT or a full actor supervisor runtime.
use std::io::Write;
use std::process::{Command, Stdio};

const NIC: &str = include_str!("virtual-hardware/nic_actor.atto");
const ROUTER: &str = include_str!("virtual-hardware/router_actor.atto");
const SWITCH: &str = include_str!("virtual-hardware/switch_actor.atto");
const MODEM: &str = include_str!("virtual-hardware/modem_actor.atto");

fn run_actor(name: &str, actor_type: &str, actor_src: &str,
             mail: &[i64], expected_lines: &[&str]) {
    run_actors(name, actor_type, actor_src, &[mail], expected_lines);
}

fn run_actors(name: &str, actor_type: &str, actor_src: &str,
              groups: &[&[i64]], expected_lines: &[&str]) {
    run_actors_with_order(name, actor_type, actor_src, groups, expected_lines, false);
}

fn run_actors_with_order(name: &str, actor_type: &str, actor_src: &str,
              groups: &[&[i64]], expected_lines: &[&str], interleaved: bool) {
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
const interleaved = process.argv[2] === 'round-robin';
function deliver(actor, index) {
  if (actor.inst === main) throw Error('actor not isolated');
  actor.inst.exports.actor_receive(actor.type,actor.queue[index],BigInt(index));
  if (actor.inst.exports.panic_code.value !== 0)
    throw Error('actor panic code ' + actor.inst.exports.panic_code.value);
}
if (interleaved) {
  const lengths = actors.map(actor => actor.queue.length);
  for (let i=0; i<Math.max(0,...lengths); i++)
    for (let a=0; a<actors.length; a++)
      if (i<lengths[a]) deliver(actors[a],i);
} else {
  for (const actor of actors)
    for (let i=0; i<actor.queue.length; i++) deliver(actor,i);
}
if (main.exports.panic_code.value !== 0) throw Error('main panic');
if (line !== '') throw Error('unterminated output');
const got = lines.join(',');
if (got !== process.argv[1])
  throw Error('actor output mismatch: got ['+got+'] expected ['+process.argv[1]+']');
console.log('VHW_ACTOR_EXECUTED '+lines.length+' lines panic=0 actors='+actors.length);
"#;
    let expected = expected_lines.join(",");
    let mut child = Command::new("node").args(["-e", script, "--", &expected,
            if interleaved { "round-robin" } else { "serial" }])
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
fn nic_actor_link_generation_rejects_stale_completion() {
    run_actor("nic", "VirtualNic", NIC,
        &[60, -5, 65537, 60, 65537, 65538, 60, -2, -3,
          60, 65539, -4, 131073, -4],
        &["1","1","0","1","-1","0","1","-2","-3","1","-1","1","2","0","0","2"]);
}
#[test]
fn router_actor_routes_and_rejects_special_destinations() {
    run_actor("router", "VirtualRouter", ROUTER,
        &[167837697, 167772161, 2130706433, -1, -2],
        &["3","2","-1","-1","2","2","-1"]);
}
#[test]
fn switch_actor_traps_control_and_expires_learned_fdb() {
    run_actor("switch", "VirtualSwitch", SWITCH,
        &[-1, 2199023255553, 1652522221568, -2, 2199023255553,
          -3, 2199023255553, -4],
        &["2","2","-1","-2","-2","-3","-2","1"]);
}
#[test]
fn modem_actor_rejects_old_epoch_ack_and_legacy_commands() {
    run_actor("modem", "VirtualModem", MODEM,
        &[1,2,3,4,8,1048600,2097176,9,1048601,2097177,
          2097177,2097192,5,2097193,-2,-3],
        &["1","2","3","4","-1","-1","64","-1","-1","0","-1","64","1","-1","3","6"]);
}

const DEVICE_RUNTIME: &str = include_str!("virtual-hardware/device_runtime.atto");

#[test]
fn atto_runtime_lifecycle_and_fifo() {
    run_actor("atto-runtime", "VirtualDeviceRuntime", DEVICE_RUNTIME,
        &[-5, 9, -1, -1, -3, 0, i64::MAX, 8, -4, -3, 7, -3, -3, -3, -9, 6, -2, -5, -1, -3, 8, -4],
        &["0","-10","-1","-10","-12","1","2","-11","2","0","2","9223372036854775807","7","-12","-13","1","-2","2","-10","-10","-10","-10"]);
}
#[test]
fn atto_runtime_fresh_actor_and_retire_before_start() {
    run_actor("atto-runtime-fresh", "VirtualDeviceRuntime", DEVICE_RUNTIME,
        &[-5,-1,-4,-3,42,-3], &["0","-1","0","-12","1","42"]);
    run_actor("atto-runtime-retire", "VirtualDeviceRuntime", DEVICE_RUNTIME,
        &[-2,-5,-1,-2,-2,-5], &["-10","0","-1","-2","-10","2"]);
}

#[test]
fn atto_runtime_two_instances_have_independent_queues() {
    run_actors("atto-runtime-two", "VirtualDeviceRuntime", DEVICE_RUNTIME,
        &[&[-1, 17, -4, -3, -2], &[-5, -1, -4, 29, -3, -4]],
        &["-1","1","1","17","-2","0","-1","0","1","29","0"]);
}


#[test]
fn nested_keyword_else_owns_its_own_fi() {
    const SOURCE: &str = r#"
define serial actor NestedBranch as
    receive(ActorMail<int> mail): void {
        if mail.value eq 0 then
            stdio.println(10);
        elif mail.value eq 1 then
            if mail.value eq 2 then
                stdio.println(11);
            else
                if mail.value eq 1 then
                    stdio.println(42);
                else
                    stdio.println(12);
                fi
            fi
            stdio.println(43);
        else
            stdio.println(44);
        fi
        return;
    }
end
"#;
    run_actor("nested-keyword-else", "NestedBranch", SOURCE,
        &[0, 1, 2], &["10", "42", "43", "44"]);
}

#[test]
fn same_line_else_if_remains_an_elif_alias() {
    const SOURCE: &str = r#"
define serial actor FlatBranch as
    receive(ActorMail<int> mail): void {
        if mail.value eq 0 then
            stdio.println(10);
        else if mail.value eq 1 then
            stdio.println(42);
        else
            stdio.println(44);
        fi
        return;
    }
end
"#;
    run_actor("same-line-else-if", "FlatBranch", SOURCE,
        &[0, 1, 2], &["10", "42", "44"]);
}

#[test]
fn missing_nested_fi_is_rejected() {
    let source = r#"pub fnc main(): int {
        if true then return 1;
        else
            if true then return 2; else return 3; fi
    }"#;
    assert!(atto_compiler::compile(source).is_err());
}

#[test]
fn lifecycle_actor_interleaved_delivery_matches_independent_fifo_model() {
    use std::collections::VecDeque;
    #[derive(Default)]
    struct Model { phase: u8, queue: VecDeque<i64> }
    impl Model {
        fn step(&mut self, command: i64) -> i64 {
            match command {
                -5 => return i64::from(self.phase),
                -1 if self.phase == 0 => { self.phase = 1; return -1; }
                -1 => return -10,
                _ if self.phase != 1 => return -10,
                -2 => { self.phase = 2; self.queue.clear(); return -2; }
                -4 => return self.queue.len() as i64,
                -3 => return self.queue.pop_front().unwrap_or(-12),
                n if n < 0 => return -13,
                _ => {}
            }
            if self.queue.len() == 2 { return -11; }
            self.queue.push_back(command);
            self.queue.len() as i64
        }
    }
    let mut groups = vec![Vec::new(); 4];
    // Deterministic diverse command histories, plus distinct signed boundaries.
    for (actor, group) in groups.iter_mut().enumerate() {
        group.extend([-5, -3, -1, actor as i64, i64::MAX, -4, 77, -3]);
        let commands = [-5, -4, -3, -1, -9, 0, 1, i64::MAX];
        let mut seed = (actor as u64 + 1) * 7919;
        for _ in 0..64 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            group.push(commands[(seed >> 32) as usize % commands.len()]);
        }
        group.extend([-2, -5, -1, -3, 17, -4]);
        group.truncate(78-actor);
    }
    let mut models = [Model::default(), Model::default(), Model::default(), Model::default()];
    let mut expected = Vec::new();
    for i in 0..78 {
        for (actor, group) in groups.iter().enumerate() {
            if let Some(&cmd) = group.get(i) {
                expected.push(models[actor].step(cmd).to_string());
            }
        }
    }
    assert_eq!(expected.len(),306);
    let groups: Vec<&[i64]> = groups.iter().map(Vec::as_slice).collect();
    let lines: Vec<&str> = expected.iter().map(String::as_str).collect();
    run_actors_with_order("lifecycle-interleaved-306", "VirtualDeviceRuntime",
        DEVICE_RUNTIME, &groups, &lines, true);
}
