use atto_compiler::{compile,compile_with_scalar_loop_frame};
use atto_compiler::check::scalar_frame_events::{FrameGraph,Op};
use std::collections::BTreeSet;
const WHILE:&str="pub fnc main(): int { let flag=true; let x=0; while flag { val y=42; set x <- y; set flag <- false; } return x; }";
const BREAK:&str="pub fnc main(): int { let x=0; loop { set x <- 42; break; } return x; }";
const CONTINUE:&str="pub fnc main(): int { let flag=true; let x=0; while flag { set x <- 42; set flag <- false; continue; } return x; }";
const FOR:&str="pub fnc main(): int { let x=0; for (let flag=true; flag; set flag <- false) do set x <- 42; continue; done return x; }";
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
fn actual_loop_graphs_replay_without_changing_wasm(){
 for src in [WHILE,BREAK,CONTINUE,FOR]{
  let (bytes,g)=compile_with_scalar_loop_frame(src).unwrap_or_else(|e|panic!("{src}: {e}"));
  assert_eq!(bytes,compile(src).unwrap());assert_eq!(g,compile_with_scalar_loop_frame(src).unwrap().1);
  assert!(replay(&g,None)>0);
 }
}
#[test]
fn unsupported_checked_arithmetic_and_suspend_still_refuse(){
 for src in [include_str!("fixtures/pass/16-loop-break.atto"),include_str!("fixtures/pass/18-continue-in-for.atto"),"pub susp fnc main(): int {val x=3;return await x;}"]{
  assert!(compile(src).is_ok());assert_eq!(compile_with_scalar_loop_frame(src).unwrap_err().code,"E_FRAME_EVENTS");
 }
}
#[test]
#[ignore="requires pinned native planner and real Wasm engine; CI explicitly runs"]
fn shared_native_loop_planner_and_guest(){
 use std::io::Write;use std::process::{Command,Stdio};
 let exe=std::env::var("ATTO_FRAME_NATIVE").unwrap();
 for src in [WHILE,BREAK,CONTINUE,FOR]{
  let (bytes,g)=compile_with_scalar_loop_frame(src).unwrap();
  let mut child=Command::new(&exe).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
  child.stdin.take().unwrap().write_all(input(&g,256).as_bytes()).unwrap();
  let out=child.wait_with_output().unwrap();assert!(out.status.success());assert!(out.stderr.is_empty());
  let line=String::from_utf8(out.stdout).unwrap();let (_,layout)=line.trim().split_once(" OK ").expect("native admission");
  let v:Vec<u64>=layout.split_whitespace().map(|x|x.parse().unwrap()).collect();
  assert_eq!(v.len(),g.cells.len()+1);assert!(replay(&g,Some(&v[1..]))>0);
  let script="const fs=require('fs');const m=new WebAssembly.Module(fs.readFileSync(0));for(let k=0;k<2;k++){const i=new WebAssembly.Instance(m,{});if(i.exports.main()!==42n)process.exit(1);}";
  let mut run=Command::new("node").args(["-e",script]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
  run.stdin.take().unwrap().write_all(&bytes).unwrap();let out=run.wait_with_output().unwrap();assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));
 }
 println!("TYPED_LOOP_FRAME_PASS graphs=4 guests=8");
}
