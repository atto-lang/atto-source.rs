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
