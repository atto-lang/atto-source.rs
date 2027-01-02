use atto_compiler::{compile,compile_with_scalar_frame_cfg};
use atto_compiler::check::scalar_frame_events::{FrameGraph,Op};
use std::collections::BTreeSet;
const BOTH:&str="pub fnc main(): int { val a=42; val b=7; val flag=true; if flag then return a; fi return b; }";
const EXCLUSIVE:&str="pub fnc main(): int { val flag=false; if flag then val x=42; return x; fi val y=7; return y; }";
const JOIN:&str="pub fnc main(): int { val a=42; val b=7; val flag=true; if flag then val x=a; else val y=b; fi return 9; }";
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
#[test]
fn actual_branches_and_joins_have_complete_lifetime_events(){
 for src in [BOTH,EXCLUSIVE,JOIN]{
  let (bytes,g)=compile_with_scalar_frame_cfg(src).unwrap();
  assert_eq!(bytes,compile(src).unwrap());assert_eq!(g,compile_with_scalar_frame_cfg(src).unwrap().1);
  assert!(g.events.iter().any(|e|e.op==Op::Nop&&e.next.len()==2));
  assert!(replay(&g,None)>0);
 }
}
#[test]
fn actual_loop_redefinition_and_traps_refuse(){
 for src in [
  "pub fnc main(): int { let x=1; set x <- 2; return x; }",
  "pub fnc main(): int { val x=1; val y=x+2; return y; }",
  "pub fnc main(): int { let x=1; while x eq 1 { set x <- 2; } return x; }",
  "pub susp fnc main(): int { val x=3; return await x; }",
 ]{
  assert!(compile(src).is_ok(),"{src}");
  assert_eq!(compile_with_scalar_frame_cfg(src).unwrap_err().code,"E_FRAME_EVENTS","{src}");
 }
}
#[test]
fn forged_cross_arm_read_refuses(){
 use atto_compiler::{check,lexer,parser};
 let ast=parser::Parser::new(lexer::lex(EXCLUSIVE).unwrap()).parse_program().unwrap();
 let mut p=check::check(&ast).unwrap();
 // The final return refers to the true-arm local, uninitialized on the false path.
 let g=check::scalar_frame_events::derive_cfg(&p).unwrap();
 let slot=g.cells.iter().find(|c|c.slot==1).unwrap().slot;
 let last=p.funcs[0].body.last_mut().unwrap();
 if let check::TStmt::Return(Some(e))=last {e.e=check::TExpr::Local(slot);}
 else {panic!("expected terminal return");}
 assert_eq!(check::scalar_frame_events::derive_cfg(&p).unwrap_err().code,"E_FRAME_EVENTS");
}
fn input(g:&FrameGraph,cap:u64)->String{
 let mut s=format!("1\n{} {} {} 8\n",g.cells.len(),g.events.len(),cap);
 for c in &g.cells{s+=&format!("{} {}\n",c.size,c.align);}
 for e in &g.events{s+=&format!("{} {} {}",e.op as u8,e.cell,e.next.len());for n in &e.next{s+=&format!(" {n}");}s+="\n";}
 s
}
#[test]
#[ignore="requires pinned native adapter; CI explicitly runs this test"]
fn native_planner_and_actual_guest_agree_on_branch_cases(){
 use std::io::Write;
 use std::process::{Command,Stdio};
 let exe=std::env::var("ATTO_FRAME_NATIVE").expect("pinned shared adapter");
 for (src,used,want) in [(BOTH,20,42),(EXCLUSIVE,8,7),(JOIN,20,9)]{
  let (bytes,g)=compile_with_scalar_frame_cfg(src).unwrap();
  let mut child=Command::new(&exe).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
  child.stdin.take().unwrap().write_all(input(&g,used).as_bytes()).unwrap();
  let out=child.wait_with_output().unwrap();assert!(out.status.success());assert!(out.stderr.is_empty());
  let line=String::from_utf8(out.stdout).unwrap();let (_,layout)=line.trim().split_once(" OK ").expect("native admission");
  let v:Vec<u64>=layout.split_whitespace().map(|x|x.parse().unwrap()).collect();
  assert_eq!(v.len(),g.cells.len()+1);assert_eq!(v[0],used);assert!(replay(&g,Some(&v[1..]))>0);
  let script=format!("const fs=require('fs'); const m=new WebAssembly.Module(fs.readFileSync(0)); const i=new WebAssembly.Instance(m,{{}}); if(i.exports.main()!=={}n)process.exit(1);",want);
  let mut run=Command::new("node").args(["-e",&script]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
  run.stdin.take().unwrap().write_all(&bytes).unwrap();let out=run.wait_with_output().unwrap();assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));
 }
 println!("TYPED_SCALAR_BRANCH_NATIVE_PASS graphs=3 actual_guests=3");
}
