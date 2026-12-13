//! Actual final checked graphs, shared native verifier and independent guest oracle.
//! The graph remains diagnostic: successful layouts do not change emitted Wasm.
use atto_compiler::{compile,compile_with_scalar_frame_cfg};
use atto_compiler::check::scalar_frame_events::{FrameGraph,Op};
use std::collections::BTreeSet;
use std::io::Write;
use std::process::{Command,Stdio};
fn append(s:&mut String,g:&FrameGraph,cap:u64){
 s.push_str(&format!("{} {} {} 8\n",g.cells.len(),g.events.len(),cap));
 for c in &g.cells{s.push_str(&format!("{} {}\n",c.size,c.align));}
 for e in &g.events{
  s.push_str(&format!("{} {} {}",e.op as u8,e.cell,e.next.len()));
  for j in &e.next{s.push_str(&format!(" {j}"));}s.push('\n');
 }
}
fn run(exe:&str,args:&[&str],input:&[u8])->String{
 let mut p=Command::new(exe).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
 p.stdin.take().unwrap().write_all(input).unwrap();
 let out=p.wait_with_output().unwrap();assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));
 assert!(out.stderr.is_empty());String::from_utf8(out.stdout).unwrap()
}
fn replay(g:&FrameGraph,offsets:&[u64])->usize{
 let mut work=vec![(0usize,0u32)];let mut seen=BTreeSet::new();let mut exits=0;
 while let Some((id,mut live))=work.pop(){
  if !seen.insert((id,live)){continue;}let e=&g.events[id];let i=e.cell as usize;
  match e.op{
   Op::Begin=>{
    assert_eq!(live&(1<<i),0);
    assert_eq!(offsets[i]%g.cells[i].align,0);
    for j in 0..g.cells.len(){if live&(1<<j)!=0{
      assert!(offsets[i]+g.cells[i].size<=offsets[j]||offsets[j]+g.cells[j].size<=offsets[i]);
    }}
    live|=1<<i;
   },
   Op::Use=>assert_ne!(live&(1<<i),0),
   Op::Drop=>{assert_ne!(live&(1<<i),0);live&=!(1<<i);},
   Op::Nop=>assert_eq!(e.cell,0),
   Op::Exit=>{assert_eq!(live,0);assert!(e.next.is_empty());exits+=1;continue;}
  }
  assert!(!e.next.is_empty());for &j in &e.next{work.push((j,live));}
 }
 assert_eq!(seen.iter().map(|(id,_)|*id).collect::<BTreeSet<_>>().len(),g.events.len());
 assert!(exits>0);seen.len()
}
#[test]
#[ignore="requires pinned native shared planner; explicitly executed in CI"]
fn generated_branch_matrix(){
 let exe=std::env::var("ATTO_FRAME_NATIVE").expect("pinned native shared planner");
 let mut graphs=Vec::new();let mut guests=Vec::new();
 for (a,b,c) in [(42,7,9),(0,1,2),(100,200,300),(9223372036854775807i64,11,17),(99,99,99),(13,21,34)]{
  for first in [false,true]{for second in [false,true]{for shape in 0..3{
   let (body,want)=match shape{
    0=>("if first then if second then return a; fi return b; fi return c;",if first{if second{a}else{b}}else{c}),
    1=>("if first then val x=a; else val y=b; fi if second then return c; fi return a;",if second{c}else{a}),
    _=>("if first then val x=a; if second then return x; fi fi return b;",if first&&second{a}else{b})
   };
   let source=format!("pub fnc main(): int {{ val a={a}; val b={b}; val c={c}; val first={first}; val second={second}; {body} }}");
   let (bytes,g)=compile_with_scalar_frame_cfg(&source).unwrap_or_else(|e|panic!("{source}: {e}"));
   assert_eq!(bytes,compile(&source).unwrap());assert_eq!(g,compile_with_scalar_frame_cfg(&source).unwrap().1);
   graphs.push(g);
   guests.push(format!("[\"{}\",[{}]]",want,bytes.iter().map(|x|x.to_string()).collect::<Vec<_>>().join(",")));
  }}}
 }
 assert_eq!(graphs.len(),72);
 let mut input=format!("{}\n",graphs.len()+1);
 for g in &graphs{append(&mut input,g,256);}
 // Native admission must independently reject an invalid read at entry.
 let mut invalid=graphs[0].clone();invalid.events[0].op=Op::Use;invalid.events[0].cell=0;
 append(&mut input,&invalid,256);
 let native=run(&exe,&[],input.as_bytes());let lines:Vec<_>=native.lines().collect();
 assert_eq!(lines.len(),73);assert_eq!(lines[72],"INVALID");
 let mut states=0;let mut reused=0;
 for (g,line) in graphs.iter().zip(&lines){
  let (_,layout)=line.split_once(" OK ").expect("shared native verifier admission");
  let v:Vec<u64>=layout.split_whitespace().map(|x|x.parse().unwrap()).collect();
  assert_eq!(v.len(),g.cells.len()+1);
  assert_eq!(v[0],g.cells.iter().zip(&v[1..]).map(|(c,o)|c.size+o).max().unwrap());
  assert!(v[0]<=256);
  if v[0]<g.cells.iter().map(|c|c.size).sum(){reused+=1;}
  states+=replay(g,&v[1..]);
 }
 assert!(reused>0&&states>72);
 let script="const fs=require('fs');const rows=JSON.parse(fs.readFileSync(0,'utf8'));for(const [want,bytes] of rows){const m=new WebAssembly.Module(Uint8Array.from(bytes));for(let i=0;i<2;i++){const g=new WebAssembly.Instance(m,{});if(g.exports.main()!==BigInt(want))throw Error(want);}}console.log(rows.length*2);";
 assert_eq!(run("node",&["-e",script],format!("[{}]",guests.join(",")).as_bytes()).trim(),"144");
 println!("TYPED_BRANCH_MATRIX_PASS graphs=72 guests=144 states={states} reused={reused} controls=1");
}
