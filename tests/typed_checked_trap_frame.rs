use atto_compiler::{compile,compile_with_checked_trap_frame};
use atto_compiler::check::scalar_frame_events::{FrameGraph,Op};
use std::collections::BTreeSet;
const CASES:[(&str,Option<i64>);8]=[
 ("pub fnc main(): int { val a=40; val b=2; val c=a+b; return c; }",Some(42)),
 ("pub fnc main(): int { val a=9223372036854775807; val b=1; val c=a+b; return c; }",None),
 ("pub fnc main(): int { let a=42; val b=2; set a <- a*b; return a; }",Some(84)),
 ("pub fnc main(): int { let a=9223372036854775807; val b=2; set a <- a*b; return a; }",None),
 ("pub fnc main(): int { val a=-9223372036854775808; val b=1; return a-b; }",None),
 ("pub fnc main(): int { val a=42; val b=2; return a-b; }",Some(40)),
 ("pub fnc main(): int { val a=42; return -a; }",Some(-42)),
 ("pub fnc main(): int { val a=7; return a; }",Some(7)),
];
fn replay(g:&FrameGraph,offsets:Option<&[u64]>)->usize{
 let mut pending=vec![(0usize,0u32)];let mut seen=BTreeSet::new();let mut exits=0;
 while let Some((id,mut live))=pending.pop(){
  if !seen.insert((id,live)){continue;}
  assert!(id<g.events.len());let e=&g.events[id];let i=e.cell as usize;
  match e.op{
   Op::Begin=>{
    assert_eq!(live&(1<<i),0);
    if let Some(o)=offsets{for j in 0..g.cells.len(){if live&(1<<j)!=0{assert!(o[i]+g.cells[i].size<=o[j]||o[j]+g.cells[j].size<=o[i]);}}}
    live|=1<<i;
   },
   Op::Use=>assert_ne!(live&(1<<i),0),
   Op::Drop=>{assert_ne!(live&(1<<i),0);live&=!(1<<i);},
   Op::Nop=>assert_eq!(e.cell,0),
   Op::Exit=>{assert_eq!(live,0);assert!(e.next.is_empty());exits+=1;continue;}
  }
  assert!(!e.next.is_empty());for &j in &e.next{pending.push((j,live));}
 }
 assert_eq!(seen.iter().map(|(id,_)|*id).collect::<BTreeSet<_>>().len(),g.events.len());
 exits
}
fn input(g:&FrameGraph,cap:u64)->String{
 let mut s=format!("1\n{} {} {} 8\n",g.cells.len(),g.events.len(),cap);
 for c in &g.cells{s+=&format!("{} {}\n",c.size,c.align);}
 for e in &g.events{s+=&format!("{} {} {}",e.op as u8,e.cell,e.next.len());for n in &e.next{s+=&format!(" {n}");}s+="\n";}
 s
}

#[test]
fn checked_trap_exit_is_distinct_and_bytes_unchanged(){
 for (src,_) in CASES{
  let (bytes,r)=compile_with_checked_trap_frame(src).unwrap_or_else(|e|panic!("{src}: {e}"));
  assert_eq!(bytes,compile(src).unwrap());assert_eq!(r,compile_with_checked_trap_frame(src).unwrap().1);
  assert_eq!(r.trap_exit.is_some(),src!=CASES[7].0);
  if let Some(i)=r.trap_exit{assert_eq!(r.graph.events[i].op,Op::Exit);assert!(replay(&r.graph,None)>=2);}
  else{assert_eq!(replay(&r.graph,None),1);}
 }
}
#[test]
fn rejected_profiles_do_not_omit_effects(){
 let div="pub fnc main(): int { val a=42; val b=0; return Integer.div_trunc(a, b); }";
 assert!(compile(div).is_ok());assert!(compile_with_checked_trap_frame(div).is_err());
 for src in ["pub fnc main(): int { let a=1; while a<2 { set a <- a+1; } return a; }","fnc f(): int { return 1; } pub fnc main(): int { val a=f(); return a; }","pub susp fnc main(): int { val a=3; return await a; }"]{
  assert!(compile(src).is_ok());assert_eq!(compile_with_checked_trap_frame(src).unwrap_err().code,"E_FRAME_EVENTS");
 }
}
#[test]
#[ignore="requires pinned native adapter and real Wasm engine"]
fn shared_native_trap_graph_and_guest(){
 use std::io::Write;use std::process::{Command,Stdio};
 let exe=std::env::var("ATTO_FRAME_NATIVE").unwrap();
 for (src,want) in CASES{
  let (bytes,r)=compile_with_checked_trap_frame(src).unwrap();let g=r.graph;
  let mut child=Command::new(&exe).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
  child.stdin.take().unwrap().write_all(input(&g,256).as_bytes()).unwrap();
  let out=child.wait_with_output().unwrap();assert!(out.status.success());assert!(out.stderr.is_empty());
  let line=String::from_utf8(out.stdout).unwrap();let (_,layout)=line.trim().split_once(" OK ").expect("native admission");
  let v:Vec<u64>=layout.split_whitespace().map(|x|x.parse().unwrap()).collect();
  assert_eq!(v.len(),g.cells.len()+1);assert!(replay(&g,Some(&v[1..]))>0);
  let expected=want.map(|v|format!("{v}n")).unwrap_or("null".into());
  let script=format!("const fs=require('fs');const m=new WebAssembly.Module(fs.readFileSync(0));const w={expected};for(let k=0;k<2;k++){{let r;try{{r=new WebAssembly.Instance(m,{{}}).exports.main();}}catch(e){{if(w===null&&e instanceof WebAssembly.RuntimeError)continue;throw e;}}if(w===null||r!==w)process.exit(1);}}");
  let mut run=Command::new("node").args(["-e",&script]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
  run.stdin.take().unwrap().write_all(&bytes).unwrap();let out=run.wait_with_output().unwrap();assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));
 }
 println!("TYPED_CHECKED_TRAP_FRAME_PASS graphs=8 guests=16 trap_cases=3");
}
