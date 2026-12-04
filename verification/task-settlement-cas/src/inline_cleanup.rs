//! Fixed-capacity typed cleanup records for the standalone task candidate.
//! Storage is inline in the caller's context; no allocation by this module.
//! T's constructor/destructor and the caller's backing allocation are outside
//! that guarantee. Destructors must not panic. No compiler integration.
#[derive(Debug,PartialEq,Eq)]
pub enum RegisterError<E>{ Closed, Full, Duplicate, CaptureQuota, Build(E) }
#[derive(Debug,PartialEq,Eq)]
pub enum Drain<E>{ Empty, Progress, Pending, WrongTurn, WakeExhausted, Failed(E), Quarantined, NotSealed }
#[derive(Debug,PartialEq,Eq)]
pub enum HandlerStep<E>{ Done, Pending, Failed(E) }
struct Record<T,const C:usize>{
    site:u32, count:usize, fields:[Option<T>;C],
}
impl<T,const C:usize> Record<T,C>{
    fn new(site:u32)->Self{Self{site,count:0,fields:std::array::from_fn(|_|None)}}
    fn clear(&mut self){
        while self.count>0 {
            self.count-=1;
            drop(self.fields[self.count].take());
        }
    }
}
impl<T,const C:usize> Drop for Record<T,C>{fn drop(&mut self){self.clear();}}
pub struct InlineCleanup<T,const N:usize,const C:usize>{
    records:[Option<Record<T,C>>;N],len:usize,sealed:bool,quarantined:bool,pending:bool,
}
impl<T,const N:usize,const C:usize> InlineCleanup<T,N,C>{
    pub fn new()->Self{
        Self{records:std::array::from_fn(|_|None),len:0,sealed:false,quarantined:false,pending:false}
    }
    pub fn len(&self)->usize{self.len}
    pub fn is_empty(&self)->bool{self.len==0}
    pub fn is_quarantined(&self)->bool{self.quarantined}
    pub(crate) fn quarantine(&mut self){self.quarantined=true;}
    pub fn seal(&mut self){self.sealed=true;}
    pub fn drained(&self)->bool{self.sealed&&!self.quarantined&&self.len==0}
    // Admission precedes ANY capture construction. Build directly into the
    // reserved inline record; publish len only after all fields are present.
    pub fn register<E>(&mut self,site:u32,count:usize,mut build:impl FnMut(usize)->Result<T,E>)
        ->Result<(),RegisterError<E>>{
        if self.sealed||self.quarantined{return Err(RegisterError::Closed);}
        if count>C{return Err(RegisterError::CaptureQuota);}
        if self.records[..self.len].iter().any(|r|r.as_ref().unwrap().site==site){
            return Err(RegisterError::Duplicate);
        }
        if self.len==N{return Err(RegisterError::Full);}
        // A local guard borrows the stack's reserved record. On failure or
        // unwind it clears the initialized prefix before returning control.
        struct Build<'a,T,const C:usize>{cell:&'a mut Option<Record<T,C>>,committed:bool}
        impl<T,const C:usize> Drop for Build<'_,T,C>{
            fn drop(&mut self){if !self.committed{drop(self.cell.take());}}
        }
        let cell=&mut self.records[self.len];
        *cell=Some(Record::new(site));
        let mut guard=Build{cell,committed:false};
        for ordinal in 0..count{
            let value=build(ordinal).map_err(RegisterError::Build)?;
            let record=guard.cell.as_mut().unwrap();
            record.fields[ordinal]=Some(value);
            record.count+=1;
        }
        guard.committed=true;drop(guard);self.len+=1;
        Ok(())
    }
    // Keep the active record in its original inline slot during suspension.
    // Only a trusted driver supplies resume=true after its external wake.
    // Quarantine is set before callback entry, so unwind cannot certify drain.
    pub(crate) fn drive<E>(&mut self,resume:bool,handler:impl FnOnce(u32,&[Option<T>])->HandlerStep<E>)->Drain<E>{
        if self.quarantined{return Drain::Quarantined;}
        if !self.sealed{return Drain::NotSealed;}
        if resume!=self.pending{return Drain::WrongTurn;}
        if self.len==0{return Drain::Empty;}
        self.quarantined=true;
        let record=self.records[self.len-1].as_ref().unwrap();
        let result=handler(record.site,&record.fields[..record.count]);
        match result{
            HandlerStep::Pending=>{
                self.pending=true;self.quarantined=false;Drain::Pending
            },
            HandlerStep::Done|HandlerStep::Failed(_)=>{
                self.pending=false;
                self.len-=1;
                // All capture drops finish before successful drain is visible.
                drop(self.records[self.len].take());
                match result{
                    HandlerStep::Done=>{self.quarantined=false;Drain::Progress},
                    HandlerStep::Failed(error)=>Drain::Failed(error),
                    HandlerStep::Pending=>unreachable!(),
                }
            }
        }
    }
    pub fn drain_one<E>(&mut self,handler:impl FnOnce(u32,&[Option<T>])->Result<(),E>)->Drain<E>{
        self.drive(false,|site,fields|match handler(site,fields){
            Ok(())=>HandlerStep::Done,Err(e)=>HandlerStep::Failed(e),
        })
    }
}
impl<T,const N:usize,const C:usize> Drop for InlineCleanup<T,N,C>{
    fn drop(&mut self){
        while self.len>0{self.len-=1;drop(self.records[self.len].take());}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use std::cell::RefCell;
    struct Capture<'a>{id:u32,trace:&'a RefCell<Vec<u32>>}
    impl Drop for Capture<'_>{fn drop(&mut self){self.trace.borrow_mut().push(self.id);}}
    #[test] fn every_partial_prefix_rolls_back_reverse(){
        for n in 0..=8{for fail in 0..=n{
            let log=RefCell::new(vec![]);
            let mut stack=InlineCleanup::<Capture<'_>,2,8>::new();
            let result=stack.register(1,n,|i|if i==fail{Err(i)}else{Ok(Capture{id:i as u32,trace:&log})});
            if fail<n{
                assert_eq!(result,Err(RegisterError::Build(fail)));
                assert_eq!(*log.borrow(),(0..fail as u32).rev().collect::<Vec<_>>());
                assert_eq!(stack.len(),0);
                assert!(stack.register(1,0,|_|Err::<Capture<'_>,_>(())).is_ok());
            }else{assert!(result.is_ok());}
            stack.seal();assert_eq!(stack.drain_one(|site,_|{assert_eq!(site,1);Ok::<_,()>(())}),Drain::Progress);
            assert!(stack.drained());
            assert_eq!(*log.borrow(),(0..fail as u32).rev().collect::<Vec<_>>());
        }}
    }
    #[test] fn nested_records_lifo_and_admission_before_build(){
        let log=RefCell::new(vec![]);let mut stack=InlineCleanup::<Capture<'_>,2,3>::new();
        for site in [7,9]{
            stack.register(site,3,|i|Ok::<_,()>(Capture{id:site*10+i as u32,trace:&log})).unwrap();
        }
        assert_eq!(stack.register(11,1,|_|panic!("full must not build")),Err::<(),_>(RegisterError::<()>::Full));
        assert_eq!(stack.register(7,1,|_|panic!("duplicate must not build")),Err::<(),_>(RegisterError::<()>::Duplicate));
        assert_eq!(stack.register(11,4,|_|panic!("quota must not build")),Err::<(),_>(RegisterError::<()>::CaptureQuota));
        assert_eq!(stack.drain_one(|_,_|panic!("not sealed")),Drain::<()>::NotSealed);
        stack.seal();
        assert_eq!(stack.register(11,0,|_|panic!("sealed")),Err::<(),_>(RegisterError::<()>::Closed));
        for site in [9,7]{
            assert_eq!(stack.drain_one(|s,fields|{assert_eq!(s,site);assert_eq!(fields.len(),3);assert_eq!(fields[0].as_ref().unwrap().id,site*10);Ok::<_,()>(())}),Drain::Progress);
        }
        assert!(stack.drained());assert_eq!(stack.drain_one(|_,_|panic!("empty")),Drain::<()>::Empty);
        assert_eq!(*log.borrow(),vec![92,91,90,72,71,70]);
    }
    #[test] fn build_unwind_and_handler_failure_fail_closed(){
        let log=RefCell::new(vec![]);let mut stack=InlineCleanup::<Capture<'_>,3,3>::new();
        let failed=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
            let _=stack.register(4,3,|i|{if i==2{panic!("construction");}Ok::<_,()>(Capture{id:i as u32,trace:&log})});
        }));
        assert!(failed.is_err());assert_eq!(*log.borrow(),vec![1,0]);assert!(stack.is_empty());
        for site in [5,6]{stack.register(site,1,|_|Ok::<_,()>(Capture{id:site,trace:&log})).unwrap();}
        stack.seal();
        assert_eq!(stack.drain_one(|_,_|Err("fatal")),Drain::Failed("fatal"));
        assert!(stack.is_quarantined());assert!(!stack.drained());assert_eq!(stack.len(),1);
        assert_eq!(stack.drain_one(|_,_|panic!("must not reenter")),Drain::<()>::Quarantined);
        assert_eq!(*log.borrow(),vec![1,0,6]);drop(stack);assert_eq!(*log.borrow(),vec![1,0,6,5]);
    }
    #[test] fn integrates_with_unique_cleanup_authority(){
        #[cfg(feature="loom")] loom::model(authority_case);
        #[cfg(not(feature="loom"))] authority_case();
    }
    fn authority_case(){
        let slot=crate::authority::Slot::new(1).unwrap();
        let mut stack=InlineCleanup::<u64,2,2>::new();
        stack.register(1,2,|i|Ok::<_,()>(i as u64+40)).unwrap();
        let exec=slot.start().unwrap();let wake=exec.park().ok().unwrap();
        assert!(slot.cancellation().request());assert!(!wake.deliver());
        let claim=slot.claim_cleanup().unwrap();stack.seal();
        assert!(!slot.retire());assert!(!stack.drained());
        assert_eq!(stack.drain_one(|site,fields|{assert_eq!(site,1);assert_eq!(fields[1],Some(41));Ok::<_,()>(())}),Drain::Progress);
        assert!(stack.drained());claim.finish();assert!(slot.retire());
    }
}
