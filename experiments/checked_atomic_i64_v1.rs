//! HOST_ONLY: independent checked signed-i64 runtime candidate, not Atto lowering.
//! A caller must prove storage lifetime and sharing authority; no raw guest handles.
#![deny(unsafe_code)]
#[cfg(not(target_has_atomic = "64"))]
compile_error!("checked atomic i64 requires native 64-bit atomics");
use core::sync::atomic::{AtomicI64, Ordering::SeqCst};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomicError { InvalidOrder, Overflow }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompareExchange { pub exchanged: bool, pub observed: i64 }
pub struct CheckedAtomicI64Cell(AtomicI64);
fn admit(valid: bool) -> Result<(), AtomicError> {
    if valid { Ok(()) } else { Err(AtomicError::InvalidOrder) }
}
impl CheckedAtomicI64Cell {
    pub const fn new(value: i64) -> Self { Self(AtomicI64::new(value)) }
    pub fn load(&self, order: i32) -> Result<i64, AtomicError> {
        admit(matches!(order,0|1|4))?; Ok(self.0.load(SeqCst))
    }
    pub fn store(&self, value: i64, order: i32) -> Result<(), AtomicError> {
        admit(matches!(order,0|2|4))?; self.0.store(value,SeqCst); Ok(())
    }
    pub fn swap(&self, value: i64, order: i32) -> Result<i64, AtomicError> {
        admit((0..=4).contains(&order))?; Ok(self.0.swap(value,SeqCst))
    }
    pub fn compare_exchange(&self, expected: i64, desired: i64, s: i32, f: i32) -> Result<CompareExchange, AtomicError> {
        admit(match s { 0|2 => f==0, 1|3 => matches!(f,0|1), 4 => matches!(f,0|1|4), _ => false })?;
        Ok(match self.0.compare_exchange(expected,desired,SeqCst,SeqCst) {
            Ok(observed) => CompareExchange { exchanged:true, observed },
            Err(observed) => CompareExchange { exchanged:false, observed }
        })
    }
    fn checked(&self, delta: i64, order: i32, subtract: bool) -> Result<i64, AtomicError> {
        admit((0..=4).contains(&order))?;
        let mut old=self.0.load(SeqCst);
        loop {
            let next=(if subtract { old.checked_sub(delta) } else { old.checked_add(delta) })
                .ok_or(AtomicError::Overflow)?;
            match self.0.compare_exchange(old,next,SeqCst,SeqCst) {
                Ok(observed) => return Ok(observed),
                Err(observed) => old=observed
            }
        }
    }
    pub fn fetch_add(&self, delta: i64, order: i32) -> Result<i64, AtomicError> { self.checked(delta,order,false) }
    pub fn fetch_sub(&self, delta: i64, order: i32) -> Result<i64, AtomicError> { self.checked(delta,order,true) }
    pub fn fetch_and(&self, value: i64, order: i32) -> Result<i64, AtomicError> {
        admit((0..=4).contains(&order))?; Ok(self.0.fetch_and(value,SeqCst))
    }
    pub fn fetch_or(&self, value: i64, order: i32) -> Result<i64, AtomicError> {
        admit((0..=4).contains(&order))?; Ok(self.0.fetch_or(value,SeqCst))
    }
    pub fn fetch_xor(&self, value: i64, order: i32) -> Result<i64, AtomicError> {
        admit((0..=4).contains(&order))?; Ok(self.0.fetch_xor(value,SeqCst))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Barrier, thread};
    #[test]
    fn order_matrix_and_receipts() {
        let matrix=["10000","11000","10000","11000","11001"];
        for s in -1..=5 { for f in -1..=5 {
            let cell=CheckedAtomicI64Cell::new(42);
            let valid=(0..=4).contains(&s)&&(0..=4).contains(&f)&&matrix[s as usize].as_bytes()[f as usize]==b'1';
            if valid {
                assert_eq!(cell.compare_exchange(41,99,s,f),Ok(CompareExchange{exchanged:false,observed:42}));
                assert_eq!(cell.load(4),Ok(42));
                assert_eq!(cell.compare_exchange(42,7,s,f),Ok(CompareExchange{exchanged:true,observed:42}));
                assert_eq!(cell.load(4),Ok(7));
            } else {
                assert_eq!(cell.compare_exchange(42,7,s,f),Err(AtomicError::InvalidOrder));
                assert_eq!(cell.load(4),Ok(42));
            }
        }}
        println!("PASS 49 CAS order pairs");
    }
    #[test]
    fn scalar_boundaries_and_invalid_orders() {
        for o in -1..=5 {
            let c=CheckedAtomicI64Cell::new(6);
            assert_eq!(c.load(o).is_ok(),matches!(o,0|1|4));
            assert_eq!(c.store(7,o).is_ok(),matches!(o,0|2|4));
            assert_eq!(c.load(4),Ok(if matches!(o,0|2|4){7}else{6}));
            let c=CheckedAtomicI64Cell::new(6);
            if (0..=4).contains(&o) {
                assert_eq!(c.fetch_and(3,o),Ok(6));assert_eq!(c.fetch_or(4,o),Ok(2));
                assert_eq!(c.fetch_xor(3,o),Ok(6));assert_eq!(c.swap(0,o),Ok(5));
                assert_eq!(c.fetch_sub(i64::MIN,o),Err(AtomicError::Overflow));assert_eq!(c.load(4),Ok(0));
                c.store(i64::MIN,4).unwrap();assert_eq!(c.fetch_sub(i64::MIN,o),Ok(i64::MIN));assert_eq!(c.load(4),Ok(0));
                c.store(i64::MAX,4).unwrap();assert_eq!(c.fetch_add(1,o),Err(AtomicError::Overflow));assert_eq!(c.load(4),Ok(i64::MAX));
                c.store(i64::MIN,4).unwrap();assert_eq!(c.fetch_sub(1,o),Err(AtomicError::Overflow));assert_eq!(c.load(4),Ok(i64::MIN));
            } else {
                for result in [c.fetch_and(3,o),c.fetch_or(3,o),c.fetch_xor(3,o),c.swap(3,o),c.fetch_add(3,o),c.fetch_sub(3,o)] {
                    assert_eq!(result,Err(AtomicError::InvalidOrder));
                }
                assert_eq!(c.load(4),Ok(6));
            }
        }
    }
    fn race(add: bool) {
        const CAP: usize=4096;const N: usize=4;const ATTEMPTS: usize=2048;
        let start=if add{i64::MAX-CAP as i64}else{i64::MIN+CAP as i64};
        let limit=if add{i64::MAX}else{i64::MIN};
        let cell=CheckedAtomicI64Cell::new(start);let gate=Barrier::new(N);
        let mut results=thread::scope(|scope| {
            let mut tasks=Vec::new();
            for id in 0..N {
                let c=&cell;let g=&gate;
                tasks.push(scope.spawn(move || {
                    g.wait();let mut receipts=Vec::new();let mut overflow=0;
                    for i in 0..ATTEMPTS {
                        let o=((id+i)%5) as i32;
                        match if add{c.fetch_add(1,o)}else{c.fetch_sub(1,o)} {
                            Ok(old)=>receipts.push(old),
                            Err(AtomicError::Overflow)=>{assert_eq!(c.load(4),Ok(limit));overflow+=1;},
                            Err(e)=>panic!("unexpected {e:?}")
                        }
                    }
                    (receipts,overflow)
                }));
            }
            tasks.into_iter().map(|t|t.join().unwrap()).collect::<Vec<_>>()
        });
        let rejected:usize=results.iter().map(|r|r.1).sum();
        let mut observed:Vec<_>=results.iter_mut().flat_map(|r|r.0.drain(..)).collect();
        observed.sort_unstable();
        let expected:Vec<_>=if add{(start..limit).collect()}else{((limit+1)..=start).collect()};
        assert_eq!(observed,expected);assert_eq!(rejected,N*ATTEMPTS-CAP);
        assert_eq!(cell.load(4),Ok(limit));
        println!("PASS {}: {} unique successes, {} rejected overflows",if add{"add"}else{"sub"},observed.len(),rejected);
    }
    #[test] fn contended_add(){race(true);}
    #[test] fn contended_sub(){race(false);}
}
