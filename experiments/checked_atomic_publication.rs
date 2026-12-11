//! Host-only publication probe: the current Rust implementation strengthens orders to SC.
#![deny(unsafe_code)]
#[path="checked_atomic_i64_v1.rs"] mod atomic;
use atomic::CheckedAtomicI64Cell;
use std::{thread,time::{Instant,Duration}};
fn run(publish:i32,observe:i32,label:&str){
 let data=CheckedAtomicI64Cell::new(0);let ready=CheckedAtomicI64Cell::new(0);let ack=CheckedAtomicI64Cell::new(0);
 let deadline=Instant::now()+Duration::from_secs(15);
 let await_value=|cell:&CheckedAtomicI64Cell,target:i64|loop{
   let v=cell.load(observe).unwrap();assert!(v<=target,"sequence overshoot");
   if v==target{break}assert!(Instant::now()<deadline,"deadline");thread::yield_now();
 };
 thread::scope(|s|{
   s.spawn(||{for i in 1..=4096 {await_value(&ack,i-1);data.store(-17*i,0).unwrap();ready.store(i,publish).unwrap();}});
   s.spawn(||{for i in 1..=4096 {await_value(&ready,i);assert_eq!(data.load(0).unwrap(),-17*i,"stale payload");ack.store(i,publish).unwrap();}});
 });
 assert_eq!(ack.load(4),Ok(4096));
 println!("RUST_PUBLICATION_PASS mode={label} rounds=4096");
}
fn main(){
 // Exercise remaining public operations without suppressing unused API warnings.
 let c=CheckedAtomicI64Cell::new(6);assert_eq!(c.fetch_and(3,4),Ok(6));assert_eq!(c.fetch_or(4,4),Ok(2));assert_eq!(c.fetch_xor(3,4),Ok(6));assert_eq!(c.swap(42,4),Ok(5));assert!(c.compare_exchange(42,7,4,4).unwrap().exchanged);assert_eq!(c.fetch_add(1,4),Ok(7));assert_eq!(c.fetch_sub(1,4),Ok(8));
 run(2,1,"release_acquire");run(4,4,"seq_cst");
}
