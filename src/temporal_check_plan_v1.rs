//! Restricted compiler-host must analysis for one authenticated immutable
//! affine lease identity, fixed type/range. Normal edges only; failure exits.
//! No source/MIR integration, runtime authority or guest support implied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op { Read, Write, AcquireR, AcquireW, Release, Unknown, Suspend, Stop, Pure }
#[derive(Clone, Debug)]
pub struct Node { pub op: Op, pub next: Vec<usize> }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision { pub facts: Option<u8>, pub omit: bool }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Input, Nonconvergent }
fn transfer(f:u8,op:Op)->u8 {
    match op {
        Op::AcquireR=>1, Op::AcquireW|Op::Write=>3, Op::Read=>f|1,
        Op::Release|Op::Unknown|Op::Suspend=>0, _=>f,
    }
}
pub fn temporal_check_plan_v1(nodes:&[Node])->Result<Vec<Decision>,Error>{
    let n=nodes.len();
    if n==0||n>64{return Err(Error::Input)}
    for v in nodes {
        if v.next.len()>n{return Err(Error::Input)}
        let mut seen=0u64;
        for &x in &v.next {
            if x>=n||seen&(1u64<<x)!=0{return Err(Error::Input)}
            seen|=1u64<<x;
        }
    }
    let mut facts=vec![None;n];facts[0]=Some(0);
    let mut queued=1u64;let mut queue=vec![0usize];let mut cursor=0;
    while cursor<queue.len(){
        let p=queue[cursor];cursor+=1;queued&=!(1u64<<p);
        let out=transfer(facts[p].ok_or(Error::Nonconvergent)?,nodes[p].op);
        for &v in &nodes[p].next {
            let next=facts[v].map_or(out,|old|old&out);
            if facts[v]!=Some(next){
                facts[v]=Some(next);
                if queued&(1u64<<v)==0{queued|=1u64<<v;queue.push(v);}
            }
        }
        if queue.len()>3*n+1{return Err(Error::Nonconvergent)}
    }
    Ok(facts.into_iter().zip(nodes).map(|(f,v)|Decision{facts:f,omit:f.is_some_and(|m|match v.op{Op::Read=>m&1!=0,Op::Write=>m&2!=0,_=>false})}).collect())
}
#[cfg(test)]
mod tests {
    use super::*;
    const OPS:[Op;9]=[Op::Read,Op::Write,Op::AcquireR,Op::AcquireW,Op::Release,Op::Unknown,Op::Suspend,Op::Stop,Op::Pure];
    fn node(op:Op,next:&[usize])->Node{Node{op,next:next.to_vec()}}
    #[test] fn controls(){
        use Op::*;
        assert!(!temporal_check_plan_v1(&[node(Read,&[0])]).unwrap()[0].omit);
        let a=temporal_check_plan_v1(&[node(AcquireW,&[1,2]),node(Release,&[3]),node(Pure,&[3]),node(Read,&[])]).unwrap();assert!(!a[3].omit);
        let b=temporal_check_plan_v1(&[node(AcquireR,&[1]),node(Stop,&[2]),node(Read,&[3]),node(Write,&[4]),node(Read,&[])]).unwrap();
        assert!(b[2].omit&&!b[3].omit&&b[4].omit);
        let c=temporal_check_plan_v1(&[node(AcquireW,&[1]),node(Suspend,&[2]),node(Write,&[]),node(Read,&[])]).unwrap();
        assert!(!c[2].omit&&c[3].facts.is_none()&&!c[3].omit);
        assert_eq!(temporal_check_plan_v1(&[]),Err(Error::Input));
        assert_eq!(temporal_check_plan_v1(&[node(Pure,&[1])]),Err(Error::Input));
        assert_eq!(temporal_check_plan_v1(&[node(Pure,&[0,0])]),Err(Error::Input));
        assert_eq!(temporal_check_plan_v1(&vec![node(Pure,&[]);65]),Err(Error::Input));
    }
    #[test] fn exhaustive_normal_path_oracle(){
        use Op::*;
        let (mut graphs,mut states,mut checks,mut omitted,mut retained)=(0,0,0,0,0);
        for mask in 0u32..512 {
            let mut nodes:Vec<Node>=(0..3).map(|i|Node{op:Pure,next:(0..3).filter(|&j|mask&(1<<(i*3+j))!=0).collect()}).collect();
            for a in OPS {for b in OPS {for c in OPS {
                for (v,op) in nodes.iter_mut().zip([a,b,c]){v.op=op;}
                let result=temporal_check_plan_v1(&nodes).unwrap();graphs+=1;
                let mut q=vec![3usize,4,5];let mut seen=(1u32<<3)|(1<<4)|(1<<5);let mut k=0;
                while k<q.len(){
                    let code=q[k];k+=1;let v=code/6;let open=(code%6)/3;let loan=code%3;let op=nodes[v].op;states+=1;
                    if op==Read||op==Write{
                        checks+=1;if result[v].omit{omitted+=1;assert!(if op==Read{loan!=0}else{loan==2});}else{retained+=1}
                    }
                    let (values,count)=match op {
                        Read if loan==0 =>([0,0,0],0),
                        Write if loan!=2 =>([0,0,0],0),
                        AcquireR|AcquireW if open==0||loan!=0 =>([0,0,0],0),
                        AcquireR =>([4,0,0],1), AcquireW =>([5,0,0],1),
                        Release =>([open*3,0,0],1),
                        Unknown|Suspend =>([open*3+loan,open*3,0],3),
                        Stop =>([loan,0,0],1),
                        _ =>([open*3+loan,0,0],1)
                    };
                    for &s in &values[..count]{for &t in &nodes[v].next{
                        let x=t*6+s;if seen&(1u32<<x)==0{seen|=1u32<<x;q.push(x);}
                    }}
                }
            }}}
        }
        assert_eq!((graphs,states,checks,omitted,retained),(373248,2513496,505248,36608,468640));
        println!("TEMPORAL_CFG_PASS graphs={graphs} states={states} checks={checks} omitted={omitted} retained={retained}");
    }
}
