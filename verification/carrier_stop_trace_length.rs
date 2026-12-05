//! Abstract STOP theorem and exhaustive trace oracle; not runtime refinement.
use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};
fn pinned(path: &str, sha: &str) -> String {
    let out=Command::new("git").args(["hash-object",path]).output().expect("hash-object");
    assert!(out.status.success() && out.stderr.is_empty());
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim_end(),sha);
    std::fs::read_to_string(path).expect("read model")
}
fn solve(input:&str)->Vec<String>{
    let mut c=Command::new("z3").args(["-in","-smt2","-T:60"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("start solver");
    if let Err(e)=c.stdin.take().unwrap().write_all(input.as_bytes()){
        let _=c.kill();let _=c.wait();panic!("solver input: {e}");
    }
    let o=c.wait_with_output().expect("solver output");
    assert!(o.status.success() && o.stderr.is_empty(),"solver failed: {:?}",o.status);
    let lines:Vec<String>=String::from_utf8(o.stdout).unwrap().lines().map(str::to_owned).collect();
    assert_eq!(lines.len(),29);
    assert!(lines.iter().all(|s|s=="sat"||s=="unsat"));
    lines
}
fn theorem(){
    let base=pinned("formal/CarrierStopQuiescenceRank.smt2","780a90fbeaf71d6d138df4c206ff361797d2989d");
    let trace=pinned("formal/CarrierStopTraceLength.smt2","378398f5600021cc226c67a61cced434a2bd4303");
    let mut expected=vec!["unsat";10];expected.extend(["sat";7]);expected.extend(["unsat";10]);expected.extend(["sat";2]);
    assert_eq!(solve(&format!("{base}{trace}")),expected);
    println!("BASELINE: 20 UNSAT, 9 SAT");
    let mutants:[(&str,&str,&str,&[usize]);4]=[
      ("credit-max","(<= (q s) (p s))","(>= (q s) (p s))",&[6,7]),
      ("claim-ignored","(ite (= t (claim s)) 1 0)","(ite (= t (claim s)) 0 0)",&[4,9]),
      ("slow-as-fast","(ite (> (credit s) 0) (claim s) (choose s))","(choose s)",&[6]),
      ("trace-no-claim","(+ claims (claim-bit x y))","claims",&[9])];
    for (name,old,new,indices) in mutants {
        assert_eq!(trace.matches(old).count(),1,"nonunique {name}");
        let mut want=expected.clone();for i in indices{want[17+i-1]="sat";}
        assert_eq!(solve(&format!("{base}{}",trace.replacen(old,new,1))),want,"mutation {name}");
        println!("STOP_THEOREM_MUTANT_DETECTED {name}");
    }
}
type S=[u8;7];
const NAMES:[&str;9]=["claim","remove-own","remove-other","settle-own","settle-other","finish","abandon","exit","return-own"];
fn rank(s:S)->u32{let [q,r,d,o,w,p,u]=s;u32::from(2*q+r+d+o+w+p+u)}
fn valid(s:S)->bool{let [q,r,d,o,w,p,u]=s;q<=4&&w<=4&&q+r+d+o<=8&&r+p<=w&&u<=1&&(u!=0||(q==0&&d==0))}
fn edges(s:S)->Vec<(usize,S)>{
    let [q,r,d,o,w,p,u]=s;let mut e=Vec::new();
    if q>0&&p>0{e.push((0,[q-1,r+1,d,o,w,p-1,u]));}
    if q>0&&u>0{e.push((1,[q-1,r,d+1,o,w,p,u]));}
    if q>0{e.push((2,[q-1,r,d,o+1,w,p,u]));}
    if d>0{e.push((3,[q,r,d-1,o,w,p,u]));}
    if o>0{e.push((4,[q,r,d,o-1,w,p,u]));}
    if r>0{e.push((5,[q,r-1,d,o,w,p,u]));}
    if p>0{e.push((6,[q,r,d,o,w,p-1,u]));}
    if w>r+p{e.push((7,[q,r,d,o,w-1,p,u]));}
    if u>0&&q==0&&d==0{e.push((8,[q,r,d,o,w,p,0]));}
    e
}
fn lengths(s:S,omit:Option<usize>,memo:&mut HashMap<S,u32>)->Result<u32,String>{
    if let Some(&v)=memo.get(&s){return Ok(v);}
    let mut bits=0;let mut any=false;
    for (k,t) in edges(s){
        if omit==Some(k){continue;}any=true;
        if !valid(t)||rank(t)>=rank(s){return Err(format!("invalid transition {k} {s:?} {t:?}"));}
        bits|=lengths(t,omit,memo)?.checked_shl(1).ok_or("length overflow")?;
    }
    if !any {if s!=[0;7]{return Err(format!("nonterminal deadlock {s:?}"));}bits=1;}
    memo.insert(s,bits);Ok(bits)
}
fn verify(omit:Option<usize>)->Result<(u32,u32,u32,usize),String>{
    let mut memo=HashMap::new();let(mut states,mut transitions,mut witnesses)=(0,0,0);let mut kinds=[false;9];
    for q in 0..5{for r in 0..5{for d in 0..9{for o in 0..9{for w in 0..5{for p in 0..5{for u in 0..2{
        let s=[q,r,d,o,w,p,u];if !valid(s){continue;}
        let hi=rank(s);let lo=hi-u32::from(q.min(p));let mut want=0u32;
        for i in lo..=hi{want|=1u32.checked_shl(i).ok_or("rank exceeds bitset")?;}
        let got=lengths(s,omit,&mut memo)?;
        if got!=want{return Err(format!("wrong length interval {s:?}: {got:#x} != {want:#x}"));}
        states+=1;witnesses+=got.count_ones();
        for(k,_)in edges(s){if omit!=Some(k){transitions+=1;kinds[k]=true;}}
    }}}}}}}
    Ok((states,transitions,witnesses,kinds.iter().filter(|&&x|x).count()))
}
fn bounded(){
    let result=verify(None).expect("baseline");assert_eq!(result,(4235,20382,6570,9));
    println!("STOP_TRACE_CENSUS states={} transitions={} length_witnesses={} kinds={}",result.0,result.1,result.2,result.3);
    for k in [0,8,5,3,4,7,6]{
        let error=verify(Some(k)).expect_err("undetected omission");
        println!("STOP_TRACE_MUTANT_DETECTED {} {error}",NAMES[k]);
    }
    println!("STOP_TRACE_BOUNDED_PASS 7 MUTANTS ABSTRACT_ONLY");
}
fn main(){theorem();bounded();}
