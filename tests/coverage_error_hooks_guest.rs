//! `--coverage=full` on programs that throw, raise, catch, recover, defer and
//! finally. Each probe must count exactly when its hook happens, and the
//! instrumented guest must behave like the plain one (atto.tool-hooks.v1 I2).
use std::{path::{Path, PathBuf}, process::{Command, Output}};

const PROGRAM: &str = r#"fnc raises(): int raises(Error) {
  raise Error("boom");
}
fnc throws(int v): int throws(Error) {
  if v > 1 then
    throw Error("t");
  fi
  return v;
}
fnc recovers(): int {
  defer { stdio.println("cleanup"); };
  recover |err, cursor| -> { return 40; };
  return raises();
}
fnc guarded(int v): int {
  let int out = 0;
  try {
    set out <- throws(v);
  } catch (Error e) {
    set out <- 2;
  } finally {
    stdio.println("finally");
  }
  return out;
}
fnc quiet(): int {
  defer { stdio.println("quiet"); };
  recover |err, cursor| -> { return 99; };
  try {
    return throws(0);
  } catch (Error e) {
    return 98;
  }
}
pub fnc main(): int { return recovers() + guarded(5) + guarded(1) + quiet(); }
"#;

// Prints `result|panic|host-call log` for one run of main, then, for an
// instrumented guest, one `kind symbol line count` row per non-region site.
const RUN: &str = r#"
const fs=require('node:fs'),[wasm,map]=process.argv.slice(1);
const m=new WebAssembly.Module(fs.readFileSync(wasm)),im={},log=[];let e;
for(const x of WebAssembly.Module.imports(m))(im[x.module]??={})[x.name]=(p,n)=>{
  log.push(x.name+':'+Buffer.from(e.memory.buffer,Number(p),Number(n)).toString());return false;};
e=new WebAssembly.Instance(m,im).exports;
const r=e.main();console.log(r+'|'+e.panic_code.value+'|'+log.join());
if(map){const s=JSON.parse(fs.readFileSync(map)).sites;
  if(Object.keys(e).filter(k=>/^__atto_cov_\d+$/.test(k)).length!==s.length)throw Error('export/map count');
  s.forEach((x,i)=>{if(x.kind==='error'||x.kind==='cleanup')
    console.log([x.kind,x.symbol,x.line,e['__atto_cov_'+i].value].join(' '));});}
"#;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("atto-cov-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn attoc(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_attoc")).current_dir(dir).args(args).output().unwrap()
}

fn ok(o: Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}

fn node(dir: &Path, args: &[&str]) -> String {
    ok(Command::new("node").current_dir(dir).args(["-e", RUN, "--"]).args(args).output().expect("Node required"))
}

const FULL: &[&str] = &["--coverage=full", "--coverage-map", "map.json", "--index", "facts.jsonl",
    "--index-unit", "p.atto", "p.atto", "-o", "cov.wasm"];

#[test]
fn error_and_cleanup_hooks_count_exactly_when_they_happen() {
    let dir = temp("error-hooks");
    std::fs::write(dir.join("p.atto"), PROGRAM).unwrap();
    ok(attoc(&dir, &["p.atto", "-o", "plain.wasm"]));
    ok(attoc(&dir, FULL));
    let plain = node(&dir, &["plain.wasm"]);
    let covered = node(&dir, &["cov.wasm", "map.json"]);
    let mut lines = covered.lines();
    assert_eq!(lines.next(), plain.lines().next(), "instrumentation changed behavior");
    assert!(plain.starts_with("43|0|"), "{plain}");
    let mut rows: Vec<&str> = lines.collect();
    rows.sort_unstable();
    assert_eq!(rows, [
        "cleanup guarded/1 17 2",   // finally: caught path and normal path
        "cleanup quiet/0 27 1",     // defer on a normal return
        "cleanup recovers/0 11 1",  // defer while unwinding
        "error guarded/1 17 1",     // catch: only guarded(5)
        "error quiet/0 28 0",       // recover registered, never invoked
        "error quiet/0 29 0",       // catch never entered
        "error raises/0 2 1",       // raise
        "error recovers/0 12 1",    // recover invoked
        "error throws/1 6 1",       // throw: only v = 5
    ]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn every_c_style_for_clause_has_its_own_probe() {
    let dir = temp("for-clauses");
    std::fs::write(dir.join("p.atto"), "pub fnc main(): int {\n  let int n = 0;\n  for (let i = 0; i < 5; i++) do\n    if i == 2 then continue; fi\n    n += 1;\n  done\n  return n;\n}\n").unwrap();
    ok(attoc(&dir, FULL));
    // `position: count` for every statement site, from one run of main.
    let script = r#"
const fs=require('node:fs');const e=new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync('cov.wasm')),{}).exports;
if(e.main()!==4n)throw Error('result');
console.log(JSON.parse(fs.readFileSync('map.json')).sites.map((s,i)=>[s,i]).filter(([s])=>s.kind==='region')
  .map(([s,i])=>`${s.line}:${s.column}=${e['__atto_cov_'+i].value}`).sort().join(' '));"#;
    let out = ok(Command::new("node").current_dir(&dir).args(["-e", script]).output().expect("Node required"));
    // 3:8 is the initializer (once); 3:26 the update (five times, also after continue).
    assert_eq!(out.trim(), "2:3=1 3:26=5 3:3=1 3:8=1 4:20=1 4:5=5 5:5=4 7:3=1");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn each_actor_instance_counts_its_own_hits() {
    let dir = temp("actor");
    std::fs::write(dir.join("p.atto"), "actor W\n    receive(ActorMail<int> mail): void {\n        stdio.println(mail.value);\n        return;\n    }\nend\npub fnc main(): int {\n    val a = spawn W();\n    val b = spawn W();\n    a.send(5);\n    a.send(6);\n    b.send(7);\n    return 0;\n}\n").unwrap();
    ok(attoc(&dir, FULL));
    // One Wasm instance per actor, mail drained in spawn order after main.
    let script = r#"
const fs=require('node:fs');const m=new WebAssembly.Module(fs.readFileSync('cov.wasm')),out=[],actors=[];
const make=()=>new WebAssembly.Instance(m,{atto:{print_i64:v=>out.push(v),print_newline(){},
  actor_spawn:t=>{const x={t,q:[],e:make()};x.e.actor_init(t);return actors.push(x)-1},
  actor_send:(r,v)=>actors[r].q.push(v)}}).exports;
const main=make();main.main();for(const a of actors)a.q.forEach((v,s)=>a.e.actor_receive(a.t,v,BigInt(s)));
const i=JSON.parse(fs.readFileSync('map.json')).sites.findIndex(s=>s.kind==='function'&&s.symbol.startsWith('W.receive'));
console.log(out.join(),[main,...actors.map(a=>a.e)].map(e=>e['__atto_cov_'+i].value).join());"#;
    let out = ok(Command::new("node").current_dir(&dir).args(["-e", script]).output().expect("Node required"));
    assert_eq!(out.trim(), "5,6,7 0,2,1");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn programs_with_unprobed_bodies_are_refused_without_guest_or_map() {
    for (name, source) in [
        ("generator", include_str!("fixtures/pass/131-generator-empty.atto")),
        ("task", include_str!("fixtures/task/interleaving.atto")),
        // Both callees are inlined away before the checker runs.
        ("inlined", include_str!("fixtures/canonical-formal-forwarding/canonical_formal_forward_implicit.atto")),
    ] {
        let dir = temp(name);
        std::fs::write(dir.join("p.atto"), source).unwrap();
        ok(attoc(&dir, &["p.atto", "-o", "plain.wasm"]));
        let refused = attoc(&dir, FULL);
        assert!(!refused.status.success(), "{name}");
        assert!(String::from_utf8_lossy(&refused.stderr).contains("E_COVERAGE_UNSUPPORTED"), "{name}");
        // The index sidecar is independent of coverage and may still be written.
        for f in ["cov.wasm", "map.json"] { assert!(!dir.join(f).exists(), "{name}: {f} written on refusal"); }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn sequence_steps_are_probed_without_an_index() {
    // Without --index the map must be just as complete: a step missing from it
    // would read as covered.
    let dir = temp("sequence");
    std::fs::write(dir.join("s.atto"), "fnc pick(int n): int {\n  const int r = (> let x = n, (> let y = x + 3, y));\n  return r;\n}\npub fnc main(): int { return pick(5) + pick(6); }\n").unwrap();
    ok(attoc(&dir, &["--coverage=full", "--coverage-map", "s.json", "s.atto", "-o", "s.wasm"]));
    let counts = ok(Command::new("node").current_dir(&dir).args(["-e", r#"
const fs=require('node:fs');const e=new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync('s.wasm')),{}).exports;
const r=e.main();const s=JSON.parse(fs.readFileSync('s.json')).sites;
console.log(r+' '+s.map((x,i)=>[x,i]).filter(([x])=>x.kind==='region'&&x.symbol==='pick/1').map(([,i])=>e['__atto_cov_'+i].value).join());
"#]).output().expect("Node required"));
    // const r, let x, let y, return: each once per call.
    assert_eq!(counts.trim(), "17 2,2,2,2");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn coverage_admits_protected_state_writes() {
    let dir = temp("critical");
    let source = include_str!("fixtures/pass/state-read-block-named-binders.atto");
    std::fs::write(dir.join("c.atto"), source).unwrap();
    ok(attoc(&dir, &["--coverage=full", "--coverage-map", "c.json", "c.atto", "-o", "c.wasm"]));
    let map = std::fs::read_to_string(dir.join("c.json")).unwrap();
    // Both assignments inside the critical section have a probe.
    for line in [9, 10] { assert!(map.contains(&format!("\"line\":{line},")), "{map}"); }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_branches_keep_their_own_guard_identity() {
    // The outer arm's probe is made after its body is checked; it must not
    // take the number of a guard nested in that body.
    let dir = temp("nested");
    std::fs::write(dir.join("p.atto"), "fnc pick(int a): int {\n  let int w = 0;\n  if a > 3 {\n    if a > 5 { set w <- 1; } else { set w <- 2; }\n  } else {\n    if a > 1 { set w <- 3; }\n  }\n  return w;\n}\npub fnc main(): int { return pick(9) + pick(8) + pick(4) + pick(2) + pick(0); }\n").unwrap();
    ok(attoc(&dir, FULL));
    let counts = ok(Command::new("node").current_dir(&dir).args(["-e", r#"
const fs=require('node:fs');const e=new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync('cov.wasm')),{}).exports;
const r=e.main();const s=JSON.parse(fs.readFileSync('map.json')).sites;
console.log(r+' '+s.map((x,i)=>[x.semantic_id,e['__atto_cov_'+i].value]).filter(([k])=>/\/g\d+$|\/coverage\//.test(k)).map(([k,n])=>k.split('/').slice(-1)+'='+n).filter(x=>x[0]==='g').sort().join());
"#]).output().expect("Node required"));
    // 9 and 8 take g0,g1; 4 takes g0,g2; 2 takes g3,g4; 0 takes only g3.
    assert_eq!(counts.trim(), "7 g0=3,g1=2,g2=1,g3=2,g4=1");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn coverage_and_hot_upgrade_manifests_do_not_combine() {
    let dir = temp("upgrade");
    std::fs::write(dir.join("p.atto"), "pub fnc main(): int { return 1; }\n").unwrap();
    let refused = attoc(&dir, &["--coverage=full", "--coverage-map", "m.json", "--actor-state-manifest=s.json", "p.atto", "-o", "w.wasm"]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("E_COVERAGE_UNSUPPORTED"));
    for file in ["m.json", "s.json", "w.wasm"] { assert!(!dir.join(file).exists(), "{file}"); }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_staged_set_is_one_statement() {
    // The parser splits these forms into a capture and a store. Only the store
    // is a statement of the program.
    let dir = temp("staged-set");
    std::fs::write(dir.join("p.atto"), "pub fnc main(): int {\n  let int n = 0;\n  for (let int i = 0; i < 4; set i <- i + 1) {\n    set n += i;\n  }\n  set n <- n + 1;\n  return n;\n}\n").unwrap();
    ok(attoc(&dir, FULL));
    let script = r#"
const fs=require('node:fs');const e=new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync('cov.wasm')),{}).exports;
if(e.main()!==7n)throw Error('result');
console.log(JSON.parse(fs.readFileSync('map.json')).sites.map((s,i)=>[s,i]).filter(([s])=>s.kind==='region')
  .map(([s,i])=>`${s.semantic_id.split('/').pop()}@${s.line}:${s.column}=${e['__atto_cov_'+i].value}`).join(' '));"#;
    let out = ok(Command::new("node").current_dir(&dir).args(["-e", script]).output().expect("Node required"));
    assert_eq!(out.trim(), "0@2:3=1 1@3:3=1 2@3:8=1 3@4:5=4 4@3:30=4 5@6:3=1 6@7:3=1");
    std::fs::remove_dir_all(dir).unwrap();
}
