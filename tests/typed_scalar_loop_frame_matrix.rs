//! Actual final checked graphs, shared native verifier and independent guest oracle.
//! The graph remains diagnostic: successful layouts do not change emitted Wasm.
use atto_compiler::{compile,compile_with_scalar_loop_frame};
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
 let mut stdin=p.stdin.take().unwrap();let data=input.to_vec();
 let writer=std::thread::spawn(move||stdin.write_all(&data).unwrap());
 let out=p.wait_with_output().unwrap();writer.join().unwrap();assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));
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

fn cyclic(g:&FrameGraph)->bool{
 for (id,e) in g.events.iter().enumerate(){
  let mut todo=e.next.clone();let mut seen=BTreeSet::new();
  while let Some(j)=todo.pop(){
   if j==id{return true;}
   if seen.insert(j){todo.extend(&g.events[j].next);}
  }
 }
 false
}
#[test]
fn forged_first_iteration_read_rejected(){
 use atto_compiler::{check,lexer,parser};
 let src="pub fnc main(): int { let flag=true; while flag { val inner=42; set flag <- false; } return 7; }";
 let ast=parser::Parser::new(lexer::lex(src).unwrap()).parse_program().unwrap();
 let mut p=check::check(&ast).unwrap();
 let g=check::scalar_frame_events::derive_loop_cfg(&p).unwrap();
 assert!(cyclic(&g));
 let slot=g.cells.iter().find(|c|c.size==8).unwrap().slot;
 if let check::TStmt::Return(Some(e))=p.funcs[0].body.last_mut().unwrap(){e.e=check::TExpr::Local(slot);}
 else{panic!("expected terminal return");}
 assert_eq!(check::scalar_frame_events::derive_loop_cfg(&p).unwrap_err().code,"E_FRAME_EVENTS");
}
#[test]
#[ignore="requires pinned native shared planner; explicitly executed in CI"]
fn generated_loop_matrix(){
 let exe=std::env::var("ATTO_FRAME_NATIVE").expect("pinned native shared planner");
 let mut graphs=Vec::new();let mut guests=Vec::new();
 for (a,b,c) in [(42,7,9),(0,1,2),(100,200,300),(9223372036854775807i64,11,17),(99,99,99),(13,21,34)]{
  for first in [false,true]{for second in [false,true]{for shape in 0..4{
   let (body,want)=match shape{
    0=>("while flag { val y=b; set x <- y; set flag <- false; } return x;",if first{b}else{a}),
    1=>("while flag { let inner=second; while inner { set x <- b; set inner <- false; } set flag <- false; } return x;",if first&&second{b}else{a}),
    2=>("for (let again=first; again; set again <- false) do if second then set x <- b; continue; fi set x <- c; done return x;",if first{if second{b}else{c}}else{a}),
    _=>("loop { if flag then set x <- b; set flag <- false; continue; fi if second then set x <- c; fi break; } return x;",if second{c}else if first{b}else{a})
   };
   let source=format!("pub fnc main(): int {{ val a={a}; val b={b}; val c={c}; val first={first}; val second={second}; let flag=first; let x=a; {body} }}");
   let (bytes,g)=compile_with_scalar_loop_frame(&source).unwrap_or_else(|e|panic!("{source}: {e}"));
   assert_eq!(bytes,compile(&source).unwrap());assert_eq!(g,compile_with_scalar_loop_frame(&source).unwrap().1);
   assert!(cyclic(&g));
   graphs.push(g);
   guests.push(format!("[\"{}\",[{}]]",want,bytes.iter().map(|x|x.to_string()).collect::<Vec<_>>().join(",")));
  }}}
 }
 assert_eq!(graphs.len(),96);
 let mut input=format!("{}\n",graphs.len()+1);
 for g in &graphs{append(&mut input,g,256);}
 let mut invalid=graphs[0].clone();invalid.events[0].op=Op::Use;invalid.events[0].cell=0;
 append(&mut input,&invalid,256);
 let native=run(&exe,&[],input.as_bytes());let lines:Vec<_>=native.lines().collect();
 assert_eq!(lines.len(),97);assert_eq!(lines[96],"INVALID");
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
 assert!(reused>0&&states>96);
 let script="const fs=require('fs');const rows=JSON.parse(fs.readFileSync(0,'utf8'));for(const [want,bytes] of rows){const m=new WebAssembly.Module(Uint8Array.from(bytes));for(let i=0;i<2;i++){const g=new WebAssembly.Instance(m,{});if(g.exports.main()!==BigInt(want))throw Error(want);}}console.log(rows.length*2);";
 assert_eq!(run("timeout",&["20s","node","-e",script],format!("[{}]",guests.join(",")).as_bytes()).trim(),"192");
 println!("TYPED_LOOP_MATRIX_PASS graphs=96 guests=192 states={states} reused={reused} controls=1");
}
