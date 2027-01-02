//! Actual final checked graphs, shared native verifier and independent guest oracle.
//! The graph remains diagnostic: successful layouts do not change emitted Wasm.
use atto_compiler::{compile,compile_with_checked_trap_frame};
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

fn replay(g:&FrameGraph,trap:usize,dest:usize,old:u32,offsets:&[u64])->usize{
 let mut work=vec![(0usize,0u32,0u32)];let mut seen=BTreeSet::new();let mut exits=BTreeSet::new();
 while let Some((id,mut live,mut begins))=work.pop(){
  if !seen.insert((id,live,begins)){continue;}
  let e=&g.events[id];let i=e.cell as usize;
  match e.op{
   Op::Begin=>{
    assert_eq!(live&(1<<i),0);if i==dest{begins+=1;}
    assert_eq!(offsets[i]%g.cells[i].align,0);
    for j in 0..g.cells.len(){if live&(1<<j)!=0{
     assert!(offsets[i]+g.cells[i].size<=offsets[j]||offsets[j]+g.cells[j].size<=offsets[i]);
    }}
    live|=1<<i;
   },
   Op::Use=>assert_ne!(live&(1<<i),0),
   Op::Drop=>{assert_ne!(live&(1<<i),0);live&=!(1<<i);},
   Op::Nop=>assert_eq!(e.cell,0),
   Op::Exit=>{
    assert_eq!(live,0);assert!(e.next.is_empty());
    assert_eq!(begins,if id==trap{old}else{old+1},"destination commit on wrong path");
    exits.insert(id);continue;
   }
  }
  assert!(!e.next.is_empty());for &j in &e.next{work.push((j,live,begins));}
 }
 assert_eq!(seen.iter().map(|(id,_,_)|*id).collect::<BTreeSet<_>>().len(),g.events.len());
 assert_eq!(exits.len(),2);assert!(exits.contains(&trap));seen.len()
}
#[test]
#[ignore="requires pinned native shared planner and real Wasm engine"]
fn checked_trap_matrix(){
 let exe=std::env::var("ATTO_FRAME_NATIVE").unwrap();
 let mut graphs=Vec::new();let mut guests=Vec::new();let mut traps=0;
 let edge=[i64::MIN,-3037000500,-1,0,3037000500,i64::MAX];
 for a in edge{for b in edge{for (op,want) in [("+",a.checked_add(b)),("-",a.checked_sub(b)),("*",a.checked_mul(b))]{for replace in [false,true]{
  let src=if replace{format!("pub fnc main(): int {{ let a={a}; val b={b}; set a <- a{op}b; return a; }}")}
      else{format!("pub fnc main(): int {{ val a={a}; val b={b}; val c=a{op}b; return c; }}")};
  let (bytes,r)=compile_with_checked_trap_frame(&src).unwrap_or_else(|e|panic!("{src}: {e}"));
  assert_eq!(bytes,compile(&src).unwrap());assert_eq!(r,compile_with_checked_trap_frame(&src).unwrap().1);
  let trap=r.trap_exit.expect("explicit arithmetic trap exit");
  let dest=if replace{0}else{2};assert_eq!(r.graph.cells.len(),if replace{2}else{3});
  graphs.push((r.graph,trap,dest,u32::from(replace)));
  if want.is_none(){traps+=1;}
  let expected=want.map(|v|format!("\"{v}\"")).unwrap_or("null".into());
  guests.push(format!("[{},[{}]]",expected,bytes.iter().map(|x|x.to_string()).collect::<Vec<_>>().join(",")));
 }}}}
 assert_eq!(graphs.len(),216);assert!(traps>0&&traps<216);
 let mut input=format!("{}\n",graphs.len()+1);
 for (g,_,_,_) in &graphs{append(&mut input,g,256);}
 let mut bad=graphs[0].0.clone();bad.events[0].op=Op::Use;bad.events[0].cell=0;append(&mut input,&bad,256);
 let native=run(&exe,&[],input.as_bytes());let lines:Vec<_>=native.lines().collect();assert_eq!(lines.len(),217);assert_eq!(lines[216],"INVALID");
 let mut states=0;
 for ((g,trap,dest,old),line) in graphs.iter().zip(&lines){
  let (_,layout)=line.split_once(" OK ").expect("shared native admission");
  let v:Vec<u64>=layout.split_whitespace().map(|x|x.parse().unwrap()).collect();assert_eq!(v.len(),g.cells.len()+1);
  assert_eq!(v[0],g.cells.iter().zip(&v[1..]).map(|(c,o)|c.size+o).max().unwrap());
  states+=replay(g,*trap,*dest,*old,&v[1..]);
 }
 let script="const fs=require('fs');const rows=JSON.parse(fs.readFileSync(0,'utf8'));for(const [want,bytes] of rows){const m=new WebAssembly.Module(Uint8Array.from(bytes));for(let i=0;i<2;i++){let r;try{r=new WebAssembly.Instance(m,{}).exports.main();}catch(e){if(want===null&&e instanceof WebAssembly.RuntimeError)continue;throw e;}if(want===null||r!==BigInt(want))throw Error(String(want));}}console.log(rows.length*2);";
 assert_eq!(run("timeout",&["20s","node","-e",script],format!("[{}]",guests.join(",")).as_bytes()).trim(),"432");
 println!("CHECKED_TRAP_MATRIX_PASS graphs=216 guests=432 traps={traps} states={states} controls=1");
}
