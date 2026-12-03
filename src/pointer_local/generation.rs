//! Test-only operational model for repeated read-only local acquisition.
//! No production source admission, runtime handle ABI or loop lowering.
//! A static cyclic proof cannot compare a monotonically increasing concrete
//! epoch for equality at its header; future work needs a symbolic fresh
//! generation invariant. This model checks the concrete transition boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Handle { lane: usize, generation: u64 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase { Idle, Live, Read }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Lane { generation: u64, phase: Phase }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Error { Identity, Lifetime, Exhausted }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Model<const N: usize> { lanes: [Lane; N] }
impl<const N:usize> Model<N> {
    fn new()->Self { Self{lanes:[Lane{generation:0,phase:Phase::Idle};N]} }
    fn acquire(&mut self,lane:usize)->Result<Handle,Error>{
        let l=self.lanes.get_mut(lane).ok_or(Error::Identity)?;
        if l.phase!=Phase::Idle{return Err(Error::Lifetime);}
        let generation=l.generation.checked_add(1).ok_or(Error::Exhausted)?;
        *l=Lane{generation,phase:Phase::Live};
        Ok(Handle{lane,generation})
    }
    fn transition(&mut self,h:Handle,required:Phase,next:Phase)->Result<(),Error>{
        let l=self.lanes.get_mut(h.lane).ok_or(Error::Identity)?;
        if h.generation==0 || l.generation!=h.generation{return Err(Error::Identity);}
        if l.phase!=required{return Err(Error::Lifetime);}
        l.phase=next;Ok(())
    }
    fn read(&mut self,h:Handle)->Result<(),Error>{self.transition(h,Phase::Live,Phase::Read)}
    fn consume(&mut self,h:Handle)->Result<(),Error>{self.transition(h,Phase::Read,Phase::Idle)}
    fn boundary(&self)->Result<(),Error>{
        if self.lanes.iter().all(|l|l.phase==Phase::Idle){Ok(())}else{Err(Error::Lifetime)}
    }
}

// Symbolic names are local to one iteration. An acquisition site is used at
// most once in the body; on the next iteration the whole binding environment
// is fresh, not a reused concrete generation number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Binding { Unbound, Live(usize), Read(usize), Consumed }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScopedOp {
    Acquire { lane: usize, site: usize },
    Read { site: usize },
    Consume { site: usize },
    Effect,
    Escape { site: usize },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScopeError { Budget, Identity, Lifetime, Escape }
fn verify_iteration(lanes: usize, sites: usize, body: &[ScopedOp])->Result<(),ScopeError>{
    if lanes==0 || lanes>8 || sites==0 || sites>16 || body.len()>128 {
        return Err(ScopeError::Budget);
    }
    let mut slots=[Binding::Unbound;16];
    let mut owners=[None;8];
    for &op in body {
        match op {
            ScopedOp::Acquire{lane,site}=>{
                if lane>=lanes || site>=sites {return Err(ScopeError::Identity);}
                if slots[site]!=Binding::Unbound || owners[lane].is_some() {
                    return Err(ScopeError::Lifetime);
                }
                slots[site]=Binding::Live(lane);
                owners[lane]=Some(site);
            }
            ScopedOp::Read{site}=>{
                if site>=sites{return Err(ScopeError::Identity);}
                let Binding::Live(lane)=slots[site] else{return Err(ScopeError::Lifetime);};
                if owners[lane]!=Some(site){return Err(ScopeError::Lifetime);}
                slots[site]=Binding::Read(lane);
            }
            ScopedOp::Consume{site}=>{
                if site>=sites{return Err(ScopeError::Identity);}
                let Binding::Read(lane)=slots[site] else{return Err(ScopeError::Lifetime);};
                if owners[lane]!=Some(site){return Err(ScopeError::Lifetime);}
                slots[site]=Binding::Consumed;
                owners[lane]=None;
            }
            ScopedOp::Effect=>{
                if owners.iter().any(Option::is_some){return Err(ScopeError::Lifetime);}
            }
            ScopedOp::Escape{..}=>return Err(ScopeError::Escape),
        }
    }
    if owners.iter().any(Option::is_some) || slots.iter().any(|s|matches!(s,Binding::Live(_)|Binding::Read(_))){
        return Err(ScopeError::Lifetime);
    }
    // No handle-valued output is representable. All names die at the boundary.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Clone,Copy,Debug,PartialEq,Eq)]
    enum Op { Acquire,Read(u64),Consume(u64),Boundary,WrongLane }
    fn apply(m:&mut Model<1>,op:Op)->Result<(),Error>{
        match op {
            Op::Acquire=>m.acquire(0).map(|_|()),
            Op::Read(g)=>m.read(Handle{lane:0,generation:g}),
            Op::Consume(g)=>m.consume(Handle{lane:0,generation:g}),
            Op::Boundary=>m.boundary(),
            Op::WrongLane=>m.read(Handle{lane:1,generation:1}),
        }
    }
    #[test]
    fn every_short_trace_matches_independent_prefix_oracle(){
        use Op::*;
        let alphabet=[Acquire,Read(1),Consume(1),Read(2),Consume(2),Boundary,WrongLane];
        let expected=[Acquire,Read(1),Consume(1),Acquire,Read(2),Consume(2)];
        let mut traces=0usize;
        for len in 0..=6usize {
            for mut ordinal in 0..alphabet.len().pow(len as u32) {
                let mut m=Model::<1>::new();
                let mut prefix=0;
                for _ in 0..len {
                    let op=alphabet[ordinal%alphabet.len()];ordinal/=alphabet.len();
                    let before=m;
                    // A boundary is legal precisely between full generations.
                    // Other operations must extend the literal valid prefix.
                    let ok=if op==Boundary {prefix%3==0}
                        else {expected.get(prefix)==Some(&op)};
                    let actual=apply(&mut m,op);
                    assert_eq!(actual.is_ok(),ok,"prefix {prefix}, operation {op:?}");
                    if ok && op!=Boundary {prefix+=1;}
                    if !ok {assert_eq!(m,before,"rejection changed state");}
                }
                traces+=1;
            }
        }
        assert_eq!(traces,137257);
    }
    #[test]
    fn scoped_iteration_matches_independent_complete_word_oracle(){
        use ScopedOp::*;
        let x=[Acquire{lane:0,site:0},Read{site:0},Consume{site:0}];
        let y=[Acquire{lane:0,site:1},Read{site:1},Consume{site:1}];
        let alphabet=[x[0],x[1],x[2],y[0],y[1],y[2]];
        let xy=[x,y].concat();let yx=[y,x].concat();
        let mut count=0;let mut accepted=0;
        for len in 0..=6 {
            for mut i in 0..alphabet.len().pow(len as u32) {
                let mut body=Vec::new();
                for _ in 0..len {body.push(alphabet[i%alphabet.len()]);i/=alphabet.len();}
                let expected=body.is_empty()||body.as_slice()==x.as_slice()||body.as_slice()==y.as_slice()
                    ||body==xy||body==yx;
                let actual=verify_iteration(1,2,&body).is_ok();
                assert_eq!(actual,expected,"{body:?}");
                count+=1;accepted+=usize::from(actual);
            }
        }
        assert_eq!((count,accepted),(55_987,5));
    }
    #[test]
    fn scoped_names_are_fresh_at_each_iteration_and_cannot_escape(){
        use ScopedOp::*;
        let body=[Acquire{lane:0,site:0},Read{site:0},Consume{site:0},
            Acquire{lane:0,site:1},Read{site:1},Consume{site:1},Effect];
        assert_eq!(verify_iteration(1,2,&body),Ok(()));
        let mut concrete=Model::<1>::new();
        let mut previous=None;
        for _ in 0..1024 {
            let mut slots=[None;2];
            for op in body {
                match op {
                    Acquire{lane,site}=>{
                        let h=concrete.acquire(lane).unwrap();
                        if let Some(stale)=previous {
                            let before=concrete;
                            assert_eq!(concrete.read(stale),Err(Error::Identity));
                            assert_eq!(concrete.consume(stale),Err(Error::Identity));
                            assert_eq!(concrete,before);
                        }
                        slots[site]=Some(h);
                    }
                    Read{site}=>concrete.read(slots[site].unwrap()).unwrap(),
                    Consume{site}=>{
                        let h=slots[site].take().unwrap();
                        concrete.consume(h).unwrap();previous=Some(h);
                    }
                    Effect=>concrete.boundary().unwrap(),
                    Escape{..}=>unreachable!(),
                }
            }
            assert_eq!(slots,[None;2]);
            assert_eq!(concrete.boundary(),Ok(()));
        }
        assert_eq!(concrete.lanes[0].generation,2048);
        for (index,op) in [(1,Read{site:1}),(4,Read{site:0}),(5,Consume{site:0}),
            (1,Effect),(1,Escape{site:0}),(3,Acquire{lane:0,site:0}),
            (0,Acquire{lane:1,site:0})] {
            let mut bad=body;bad[index]=op;
            assert!(verify_iteration(1,2,&bad).is_err(),"{bad:?}");
        }
        assert_eq!(verify_iteration(1,2,&body[..5]),Err(ScopeError::Lifetime));
    }

    #[test]
    fn repeated_generations_are_distinct_and_never_wrap(){
        let mut m=Model::<1>::new();
        let first=m.acquire(0).unwrap();
        m.read(first).unwrap();m.consume(first).unwrap();
        for g in 2..=1024 {
            let current=m.acquire(0).unwrap();
            assert_eq!(current.generation,g);
            let before=m;
            assert_eq!(m.read(first),Err(Error::Identity));
            assert_eq!(m.consume(first),Err(Error::Identity));
            assert_eq!(m,before);
            m.read(current).unwrap();m.consume(current).unwrap();
        }
        m.lanes[0].generation=u64::MAX-1;
        let last=m.acquire(0).unwrap();
        assert_eq!(last.generation,u64::MAX);
        m.read(last).unwrap();m.consume(last).unwrap();
        let before=m;
        assert_eq!(m.acquire(0),Err(Error::Exhausted));
        assert_eq!(m,before);
    }
    #[test]
    fn independent_lanes_and_terminal_boundaries(){
        let mut m=Model::<8>::new();
        let mut handles=[Handle{lane:0,generation:0};8];
        for i in 0..8 {
            handles[i]=m.acquire(i).unwrap();
            m.read(handles[i]).unwrap();
            let before=m;
            assert_eq!(m.acquire(i),Err(Error::Lifetime));
            assert_eq!(m,before);
        }
        for h in handles {
            assert_eq!(m.boundary(),Err(Error::Lifetime));
            m.consume(h).unwrap();
        }
        assert_eq!(m.boundary(),Ok(()));
        let h=m.acquire(3).unwrap();
        assert_eq!(h.generation,2);
        let before=m;
        assert_eq!(m.consume(handles[3]),Err(Error::Identity));
        assert_eq!(m,before);
        m.read(h).unwrap();m.consume(h).unwrap();
        assert_eq!(m.boundary(),Ok(()));
    }
}
