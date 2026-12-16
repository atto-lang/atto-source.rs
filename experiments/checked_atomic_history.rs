//! Bounded observed-history parity with Forge #897. Host only.
#![deny(unsafe_code)]
#[path="checked_atomic_i64_v1.rs"] mod atomic;
use atomic::{AtomicError,CheckedAtomicI64Cell};
use std::sync::{Barrier,atomic::{AtomicUsize,Ordering::SeqCst}};
use std::thread;
#[derive(Clone,Copy,Debug,PartialEq,Eq)] enum Status{Ok,Invalid,Overflow,Mismatch}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] struct Receipt(Status,i64);
#[derive(Clone,Copy,Debug)] struct Req{op:usize,a:i64,b:i64,o:i32,f:i32}
#[derive(Clone,Copy,Debug)] struct Event{q:Req,start:usize,end:usize,r:Receipt}
const LOAD:Req=Req{op:0,a:0,b:0,o:4,f:4};
const EMPTY:Event=Event{q:LOAD,start:0,end:1,r:Receipt(Status::Ok,0)};
type History=[Event;6];
fn oracle(v:i64,q:Req)->(Receipt,i64){
 let valid=match q.op{0=>matches!(q.o,0|1|4),1=>matches!(q.o,0|2|4),3=>{
 let mask=[1u32,3,1,3,19]; (0..=4).contains(&q.o)&&(0..=4).contains(&q.f)&&(mask[q.o as usize]>>q.f)&1!=0
 },_ => (0..=4).contains(&q.o)};
 if !valid{return(Receipt(Status::Invalid,0),v)}
 let next=match q.op{0=>v,1|2=>q.a,3=>{if v!=q.a{return(Receipt(Status::Mismatch,v),v)}q.b},
 4|5=>{let w=if q.op==4{i128::from(v)+i128::from(q.a)}else{i128::from(v)-i128::from(q.a)};
 match i64::try_from(w){Ok(n)=>n,Err(_)=>return(Receipt(Status::Overflow,0),v)}},
 6=>v&q.a,7=>v|q.a,8=>v^q.a,_=>panic!("op")};
 (Receipt(Status::Ok,if q.op==1{0}else{v}),next)
}
fn result(r:Result<i64,AtomicError>)->Receipt{match r{Ok(v)=>Receipt(Status::Ok,v),Err(AtomicError::InvalidOrder)=>Receipt(Status::Invalid,0),Err(AtomicError::Overflow)=>Receipt(Status::Overflow,0)}}
fn call(c:&CheckedAtomicI64Cell,q:Req)->Receipt{match q.op{
 0=>result(c.load(q.o)),1=>result(c.store(q.a,q.o).map(|()|0)),2=>result(c.swap(q.a,q.o)),
 3=>match c.compare_exchange(q.a,q.b,q.o,q.f){Ok(r)=>Receipt(if r.exchanged{Status::Ok}else{Status::Mismatch},r.observed),Err(e)=>result(Err(e))},
 4=>result(c.fetch_add(q.a,q.o)),5=>result(c.fetch_sub(q.a,q.o)),6=>result(c.fetch_and(q.a,q.o)),7=>result(c.fetch_or(q.a,q.o)),8=>result(c.fetch_xor(q.a,q.o)),_=>panic!("op")}}
fn linear(h:&History,initial:i64,final_v:i64)->bool{
 let mut pred=[0u32;6];for i in 0..6{assert!(h[i].start<h[i].end);for j in 0..6{if h[j].end<h[i].start{pred[i]|=1<<j;}}}
 fn dfs(h:&History,pred:&[u32;6],done:u32,v:i64,final_v:i64)->bool{
 if done==63{return v==final_v}for i in 0..6{let bit=1<<i;if done&bit!=0||pred[i]&!done!=0{continue}let(r,n)=oracle(v,h[i].q);if r==h[i].r&&dfs(h,pred,done|bit,n,final_v){return true}}false}
 dfs(h,&pred,0,initial,final_v)
}
fn controls(){let mut h=[EMPTY;6];for(i,e)in h.iter_mut().enumerate(){e.start=2*i;e.end=2*i+1}
 assert!(linear(&h,0,0));h[0].q=Req{op:1,a:42,..LOAD};assert!(!linear(&h,0,0));
 h[0].q=Req{op:4,a:1,..LOAD};assert!(!linear(&h,0,0));
 h[0].q=LOAD;h[0].r=Receipt(Status::Ok,42);h[1].q=Req{op:1,a:42,..LOAD};for e in &mut h[2..]{e.r=Receipt(Status::Ok,42)}
 assert!(!linear(&h,0,42));h[0].end=4;assert!(linear(&h,0,42));
 for(i,e)in h.iter_mut().enumerate(){*e=Event{q:LOAD,start:2*i,end:2*i+1,r:Receipt(Status::Ok,i64::MAX)}}
 h[0].q=Req{op:4,a:1,..LOAD};h[0].r=Receipt(Status::Overflow,0);assert!(linear(&h,i64::MAX,i64::MAX));h[0].r=Receipt(Status::Ok,i64::MAX);assert!(!linear(&h,i64::MAX,i64::MIN));
 println!("ORACLE_CONTROLS_PASS valid=3 mutations=4");}
// Enumerate every length-three history over a fixed boundary/invalid request alphabet.
// Check both the receipt and the actual cell state after EACH operation.
fn exhaustive_sequences() {
    let starts = [i64::MIN, i64::MIN+1, -1, 0, 1, i64::MAX-1, i64::MAX];
    let requests = [
        LOAD, Req{o:-1,..LOAD}, Req{o:2,..LOAD}, Req{op:1,a:0,..LOAD},
        Req{op:1,a:i64::MIN,..LOAD}, Req{op:1,a:i64::MAX,..LOAD},
        Req{op:1,a:17,o:1,..LOAD}, Req{op:2,a:0,..LOAD},
        Req{op:2,a:i64::MAX,..LOAD}, Req{op:2,a:17,o:5,..LOAD},
        Req{op:3,a:0,b:1,..LOAD}, Req{op:3,a:i64::MAX,b:i64::MIN,..LOAD},
        Req{op:3,a:i64::MIN,b:i64::MAX,..LOAD},
        Req{op:3,a:0,b:17,o:0,f:4,..LOAD},
        Req{op:4,a:1,..LOAD}, Req{op:4,a:-1,..LOAD},
        Req{op:4,a:i64::MIN,..LOAD}, Req{op:4,a:i64::MAX,..LOAD},
        Req{op:4,a:1,o:-1,..LOAD}, Req{op:5,a:1,..LOAD},
        Req{op:5,a:-1,..LOAD}, Req{op:5,a:i64::MIN,..LOAD},
        Req{op:5,a:i64::MAX,..LOAD}, Req{op:5,a:1,o:5,..LOAD},
        Req{op:6,a:i64::MIN,..LOAD}, Req{op:6,a:0,..LOAD},
        Req{op:7,a:i64::MAX,..LOAD}, Req{op:7,a:-1,..LOAD},
        Req{op:8,a:-1,..LOAD}, Req{op:8,a:i64::MIN,..LOAD},
        Req{op:6,a:17,o:5,..LOAD}, Req{op:8,a:17,o:-1,..LOAD},
    ];
    let mut histories = 0usize;
    let mut transitions = 0usize;
    let mut statuses = [0usize;4];
    for initial in starts {
        for a in requests {
            for b in requests {
                for c in requests {
                    let cell=CheckedAtomicI64Cell::new(initial);
                    let mut state=initial;
                    for q in [a,b,c] {
                        let (expected,next)=oracle(state,q);
                        let observed=call(&cell,q);
                        assert_eq!(observed,expected,"initial={initial}, prior={state}, request={q:?}");
                        assert_eq!(cell.load(4),Ok(next),"initial={initial}, prior={state}, request={q:?}");
                        statuses[observed.0 as usize]+=1;
                        state=next;
                        transitions+=1;
                    }
                    histories+=1;
                }
            }
        }
    }
    assert_eq!(histories,229376);
    assert_eq!(transitions,688128);
    assert!(statuses.iter().all(|&n| n>0));
    println!("RUST_EXHAUSTIVE_SEQUENCE_PASS histories={histories} transitions={transitions} statuses={statuses:?}");
}
fn main(){
 controls();exhaustive_sequences();let vals=[i64::MIN,i64::MIN+1,-1,0,1,i64::MAX-1,i64::MAX];let mut seed=0x9e3779b97f4a7c15u64;
 let mut rand=||{seed^=seed<<13;seed^=seed>>7;seed^=seed<<17;seed};
 let mut ops=[0usize;9];let mut statuses=[0usize;4];let mut overlaps=0;let mut forced_pairs=0;let mut natural_pairs=0;
 for round in 0..420 {let initial=vals[round%7];let cell=CheckedAtomicI64Cell::new(initial);let mut h=[EMPTY;6];
 for e in &mut h{let op=(rand()%9)as usize;let a=vals[(rand()%7)as usize];let b=vals[(rand()%7)as usize];let o=if round%5==0{(rand()%7)as i32-1}else{4};let f=if round%5==0{(rand()%7)as i32-1}else{4};e.q=Req{op,a,b,o,f};ops[op]+=1}
 let gate=Barrier::new(3);let clock=AtomicUsize::new(0);
 thread::scope(|s|{for pair in h.chunks_exact_mut(2){let c=&cell;let g=&gate;let k=&clock;s.spawn(move||{for e in pair{g.wait();e.start=k.fetch_add(1,SeqCst);if round%5==0{g.wait();}e.r=call(c,e.q);e.end=k.fetch_add(1,SeqCst);}});}});
 let final_v=cell.load(4).unwrap();assert!(linear(&h,initial,final_v),"round={round} initial={initial} final={final_v} history={h:?}");
 for i in 0..6{statuses[h[i].r.0 as usize]+=1;for j in i+1..6{if h[i].start<h[j].end&&h[j].start<h[i].end{overlaps+=1;if round%5==0{forced_pairs+=1}else{natural_pairs+=1}}}}
 }
 assert!(ops.iter().all(|&x|x>0));assert!(statuses.iter().all(|&x|x>0));
 assert!(forced_pairs>=504);assert_eq!(overlaps,forced_pairs+natural_pairs);
 println!("RUST_HISTORY_PASS histories=420 operations=2520 overlapping_pairs={overlaps} forced_pairs={forced_pairs} natural_pairs={natural_pairs} statuses={statuses:?}");
}
