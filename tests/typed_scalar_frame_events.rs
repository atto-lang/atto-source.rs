use atto_compiler::{compile,compile_with_scalar_frame_events};
use atto_compiler::check::scalar_frame_events::{Op,FrameGraph};
const SEQ:&str="pub fnc main(): int { val x = 42; val y = x; return y; }";
const MIX:&str="pub fnc main(): int { val x = 42; val flag = true; val same = flag eq false; val y = x; return y; }";
const INTER:&str="pub fnc main(): int { val x = 42; val y = 41; val equal = x eq y; return x; }";
#[test]
fn extracts_from_emitted_typed_program_without_changing_guest(){
 for src in [SEQ,MIX,INTER]{
  let (bytes,g)=compile_with_scalar_frame_events(src).unwrap();
  assert_eq!(bytes,compile(src).unwrap());assert_eq!(g,compile_with_scalar_frame_events(src).unwrap().1);
  let mut live=vec![false;g.cells.len()];
  for (i,e) in g.events.iter().enumerate(){
   assert_eq!(e.next,if e.op==Op::Exit{vec![]}else{vec![i+1]});
   match e.op{
    Op::Begin=>{assert!(!live[e.cell as usize]);live[e.cell as usize]=true;},
    Op::Use=>assert!(live[e.cell as usize]),
    Op::Drop=>{assert!(live[e.cell as usize]);live[e.cell as usize]=false;},
    Op::Exit=>assert!(live.iter().all(|x|!*x)),
    Op::Nop=>panic!("straight-line graph must not branch"),
   }
  }
 }
 let (_,g)=compile_with_scalar_frame_events(MIX).unwrap();
 assert!(g.cells.iter().any(|c|c.size==4)&&g.cells.iter().any(|c|c.size==8));
 let (_,g)=compile_with_scalar_frame_events(SEQ).unwrap();
 assert_eq!(g.events.iter().map(|e|e.op).collect::<Vec<_>>(),vec![Op::Begin,Op::Use,Op::Drop,Op::Begin,Op::Use,Op::Drop,Op::Exit]);
}
#[test]
fn refuses_missing_effect_or_redefinition_evidence(){
 for src in [
 "pub fnc main(): int { let x=1; x=2; return x; }",
 "pub fnc main(): int { val x=1; val y=x+2; return y; }",
 "pub fnc main(): int { val x=1; if x eq 1 then return x; fi return 2; }",
 "fnc f(): int {return 42;} pub fnc main(): int {val x=f();return x;}",
 "pub susp fnc main(): int {await sleeper(1ms);return 3;}",
 ]{
  assert!(compile(src).is_ok(),"{src}");
  assert_eq!(compile_with_scalar_frame_events(src).unwrap_err().code,"E_FRAME_EVENTS","{src}");
 }
}
#[test]
fn ready_await_preserves_effect_and_frame_profile_boundary(){
 // Merged spec #431: explicit ready-int await is valid in a marked callable.
 // A susp callable still lies outside this straight-line frame certificate.
 let ready="pub susp fnc main(): int {val x=3;return await x;}";
 let bytes=compile(ready).expect("marked ready-int await");
 assert_eq!(&bytes[..8],b"\0asm\x01\0\0\0");
 assert_eq!(compile_with_scalar_frame_events(ready).unwrap_err().code,"E_FRAME_EVENTS");
 let unmarked="pub fnc main(): int {val x=3;return await x;}";
 assert_eq!(compile(unmarked).unwrap_err().code,"E_SUSPEND");
 assert!(compile_with_scalar_frame_events(unmarked).is_err());
 let wrong="pub susp fnc main(): int {return await true;}";
 assert_eq!(compile(wrong).unwrap_err().code,"E_TYPE");
 assert!(compile_with_scalar_frame_events(wrong).is_err());
 // No scalar frame certificate for a real pending host operation either.
 let pending="pub susp fnc main(): int {await sleeper(1ms);return 3;}";
 assert!(compile(pending).is_ok());
 assert_eq!(compile_with_scalar_frame_events(pending).unwrap_err().code,"E_FRAME_EVENTS");
}
fn input(g:&FrameGraph,cap:u64)->String{
 let mut s=format!("1\n{} {} {} 8\n",g.cells.len(),g.events.len(),cap);
 for c in &g.cells{s+=&format!("{} {}\n",c.size,c.align);}
 for e in &g.events{
  s+=&format!("{} {} {}",e.op as u8,e.cell,e.next.len());
  for n in &e.next{s+=&format!(" {n}");}s+="\n";
 }s
}
#[test]
#[ignore = "requires pinned C++ shared planner adapter; CI executes explicitly"]
fn shared_native_planner_consumes_actual_typed_graphs(){
 use std::io::Write;
 use std::process::{Command,Stdio};
 let exe=std::env::var("ATTO_FRAME_NATIVE").expect("pinned shared adapter");
 for (src,cap,used) in [(SEQ,8,8),(MIX,16,12),(INTER,24,16)]{
  let (_,g)=compile_with_scalar_frame_events(src).unwrap();
  let mut child=Command::new(&exe).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
  child.stdin.take().unwrap().write_all(input(&g,cap).as_bytes()).unwrap();
  let out=child.wait_with_output().unwrap();assert!(out.status.success());assert!(out.stderr.is_empty());
  let line=String::from_utf8(out.stdout).unwrap();
  let (_,layout)=line.trim().split_once(" OK ").expect("native verifier accepts extracted graph");
  let v:Vec<u64>=layout.split_whitespace().map(|x|x.parse().unwrap()).collect();
  assert_eq!(v.len(),g.cells.len()+1);assert_eq!(v[0],used,"{src}");
  let mut live=vec![false;g.cells.len()];
  for e in &g.events{
   let i=e.cell as usize;
   match e.op{
    Op::Begin=>{for j in 0..live.len(){if live[j]{assert!(v[i+1]+g.cells[i].size<=v[j+1]||v[j+1]+g.cells[j].size<=v[i+1]);}}live[i]=true;},
    Op::Drop=>live[i]=false,
    _=>{}
   }
  }
 }
 println!("TYPED_SCALAR_FRAME_NATIVE_PASS graphs=3");
}

const FLOAT:&str="pub fnc main(): int { val f = 1.5; val g = f; val widened = 2; val result = widened; return result; }";
#[test]
fn covers_float_width_and_nested_lexical_blocks(){
    for src in [FLOAT] {
        let (bytes,g)=compile_with_scalar_frame_events(src).unwrap();
        assert_eq!(bytes,compile(src).unwrap());
        assert_eq!(g,compile_with_scalar_frame_events(src).unwrap().1);
        assert!(g.cells.iter().all(|c|c.size==4||c.size==8));
        let mut live=vec![false;g.cells.len()];
        for (i,e) in g.events.iter().enumerate(){
            assert_eq!(e.next,if e.op==Op::Exit{vec![]}else{vec![i+1]});
            let slot=e.cell as usize;
            match e.op{
                Op::Begin=>{assert!(!live[slot]);live[slot]=true;},
                Op::Use=>assert!(live[slot]),
                Op::Drop=>{assert!(live[slot]);live[slot]=false;},
                Op::Exit=>assert!(live.iter().all(|v|!*v)),
                Op::Nop=>panic!("straight-line graph must not branch"),
            }
        }
    }
    let (_,g)=compile_with_scalar_frame_events(FLOAT).unwrap();
    assert!(g.cells.iter().filter(|c|c.size==8).count()>=2);
}

#[test]
fn nested_typed_block_is_transparent_to_frame_events(){
    use atto_compiler::{check,lexer,parser};
    let ast=parser::Parser::new(lexer::lex(SEQ).unwrap()).parse_program().unwrap();
    let mut p=check::check(&ast).unwrap();
    let original=check::scalar_frame_events::derive(&p).unwrap();
    let body=std::mem::take(&mut p.funcs[0].body);
    p.funcs[0].body=vec![check::TStmt::Block(body)];
    assert_eq!(check::scalar_frame_events::derive(&p).unwrap(),original);
}
