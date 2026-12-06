//! Bounded native host histories; all requests use SC or an invalid order.
#[path = "checked_atomic_i64_v1.rs"] mod atomic;
use atomic::{AtomicError, CheckedAtomicI64Cell};
use std::{sync::{Barrier,atomic::{AtomicUsize,Ordering}},thread};
const V:[i64;7]=[i64::MIN,i64::MIN+1,-1,0,1,i64::MAX-1,i64::MAX];
#[derive(Clone,Copy,Debug)]struct Req{op:usize,a:i64,b:i64,order:i32,fail:i32}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]enum Receipt{Ok(i64),Mismatch(i64),Invalid,Overflow}
#[derive(Clone,Copy,Debug)]struct Event{q:Req,begin:usize,end:usize,result:Receipt}
fn step(x:i64,q:Req)->(Receipt,i64){
    use Receipt::*;
    let valid=match q.op{0=>matches!(q.order,0|1|4),1=>matches!(q.order,0|2|4),3=>q.order>=0&&q.order<=4&&q.fail>=0&&q.fail<=4&&([1,3,1,3,19][q.order as usize]>>q.fail)&1!=0,_=>(0..=4).contains(&q.order)};
    if !valid{return(Invalid,x)}
    match q.op{0=>(Ok(x),x),1=>(Ok(0),q.a),2=>(Ok(x),q.a),3=>if x==q.a{(Ok(x),q.b)}else{(Mismatch(x),x)},
        4|5=>{let wide=if q.op==4{i128::from(x)+i128::from(q.a)}else{i128::from(x)-i128::from(q.a)};
            if wide<i128::from(i64::MIN)||wide>i128::from(i64::MAX){(Overflow,x)}else{(Ok(x),wide as i64)}},
        6=>(Ok(x),x&q.a),7=>(Ok(x),x|q.a),8=>(Ok(x),x^q.a),_=>unreachable!()}
}
fn actual(c:&CheckedAtomicI64Cell,q:Req)->Receipt{
    if q.op==3{return match c.compare_exchange(q.a,q.b,q.order,q.fail){Ok(v)=>if v.exchanged{Receipt::Ok(v.observed)}else{Receipt::Mismatch(v.observed)},Err(AtomicError::InvalidOrder)=>Receipt::Invalid,Err(AtomicError::Overflow)=>Receipt::Overflow}}
    let r=match q.op{0=>c.load(q.order),1=>c.store(q.a,q.order).map(|_|0),2=>c.swap(q.a,q.order),4=>c.fetch_add(q.a,q.order),5=>c.fetch_sub(q.a,q.order),6=>c.fetch_and(q.a,q.order),7=>c.fetch_or(q.a,q.order),8=>c.fetch_xor(q.a,q.order),_=>unreachable!()};
    match r{Ok(x)=>Receipt::Ok(x),Err(AtomicError::InvalidOrder)=>Receipt::Invalid,Err(AtomicError::Overflow)=>Receipt::Overflow}
}
fn valid(h:&[Event;6],initial:i64,final_value:i64)->bool{
    let mut pred=[0u8;6];
    for i in 0..6{assert!(h[i].begin<h[i].end);for j in 0..6{if h[j].end<h[i].begin{pred[i]|=1<<j;}}}
    fn search(h:&[Event;6],p:&[u8;6],done:u8,x:i64,final_value:i64)->bool{
        if done==63{return x==final_value}
        for i in 0..6{let bit=1<<i;if done&bit!=0||p[i]&!done!=0{continue}
            let (r,next)=step(x,h[i].q);if r==h[i].result&&search(h,p,done|bit,next,final_value){return true}}
        false
    }
    search(h,&pred,0,initial,final_value)
}
fn controls(){
    let load=Req{op:0,a:0,b:0,order:4,fail:4};
    let mut h=std::array::from_fn(|i|Event{q:load,begin:2*i,end:2*i+1,result:Receipt::Ok(0)});
    assert!(valid(&h,0,0));h[0].q=Req{op:1,a:42,..load};assert!(!valid(&h,0,0));
    h[0].q=Req{op:4,a:1,..load};assert!(!valid(&h,0,0));
    h[0]=Event{q:load,begin:0,end:1,result:Receipt::Ok(42)};h[1]=Event{q:Req{op:1,a:42,..load},begin:2,end:3,result:Receipt::Ok(0)};
    for e in &mut h[2..]{e.result=Receipt::Ok(42)}assert!(!valid(&h,0,42));h[0].end=4;assert!(valid(&h,0,42));
    h=std::array::from_fn(|i|Event{q:load,begin:2*i,end:2*i+1,result:Receipt::Ok(i64::MAX)});
    h[0].q=Req{op:4,a:1,..load};h[0].result=Receipt::Overflow;assert!(valid(&h,i64::MAX,i64::MAX));
    h[0].result=Receipt::Ok(i64::MAX);assert!(!valid(&h,i64::MAX,i64::MIN));
    println!("RUST_HISTORY_CONTROLS_PASS valid=3 mutations=4");
}
fn main(){
    controls();let mut seed=0x9e3779b97f4a7c15u64;let mut rand=||{seed^=seed<<13;seed^=seed>>7;seed^=seed<<17;seed};
    let mut ops=[0;9];let mut statuses=[0;4];let mut overlaps=0;
    for round in 0..420{
        let initial=V[round%7];let c=CheckedAtomicI64Cell::new(initial);let gate=Barrier::new(3);let clock=AtomicUsize::new(0);
        let req:[Req;6]=std::array::from_fn(|_|{let op=(rand()%9)as usize;ops[op]+=1;let a=V[(rand()%7)as usize];let b=V[(rand()%7)as usize];
            // Valid SC operations, or invalid order probes. Do not assert SC for weaker memory accesses.
            let order=if round%5==0&&rand()%2==0{-1}else{4};let fail=if round%5==0&&rand()%2==0{2}else{4};Req{op,a,b,order,fail}});
        let history=thread::scope(|s|{let mut handles=Vec::new();for t in 0..3{let (c,gate,clock,req)=(&c,&gate,&clock,&req);handles.push(s.spawn(move||std::array::from_fn::<_,2,_>(|i|{
            gate.wait();let q=req[t*2+i];let begin=clock.fetch_add(1,Ordering::SeqCst);let result=actual(c,q);let end=clock.fetch_add(1,Ordering::SeqCst);Event{q,begin,end,result}
        })));}let events:Vec<Event>=handles.into_iter().flat_map(|h|h.join().unwrap()).collect();<[Event;6]>::try_from(events).unwrap()});
        let final_value=c.load(4).unwrap();assert!(valid(&history,initial,final_value),"round {round} {history:?} final {final_value}");
        for i in 0..6{statuses[match history[i].result{Receipt::Ok(_)=>0,Receipt::Mismatch(_)=>1,Receipt::Invalid=>2,Receipt::Overflow=>3}]+=1;
            for j in i+1..6{if history[i].begin<history[j].end&&history[j].begin<history[i].end{overlaps+=1;}}}
    }
    assert!(ops.iter().all(|&x|x>0)&&statuses.iter().all(|&x|x>0));
    println!("RUST_HISTORY_PASS histories=420 operations=2520 overlaps={overlaps}");
}
