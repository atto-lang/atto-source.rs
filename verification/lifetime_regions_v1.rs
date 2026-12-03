//! Bounded host lifetime-region solver; checked facts only, no source or MIR integration.
#[derive(Debug, PartialEq, Eq)]
pub enum LifetimeError { InvalidInput, NonConvergent }
pub fn solve(points:u32, required:&[u64], allowed:&[u64], edges:&[(usize,usize)]) -> Result<Option<Vec<u64>>,LifetimeError> {
    let n=required.len();
    if !(1..=64).contains(&points)||!(1..=64).contains(&n)||allowed.len()!=n||edges.len()>4096{return Err(LifetimeError::InvalidInput)}
    let mask=if points==64{u64::MAX}else{(1u64<<points)-1};
    if required.iter().chain(allowed).any(|v|v&!mask!=0)||edges.iter().any(|&(a,b)|a>=n||b>=n){return Err(LifetimeError::InvalidInput)}
    let mut regions=required.to_vec();
    if regions.iter().zip(allowed).any(|(r,u)|r&!u!=0){return Ok(None)}
    for _ in 0..n {
        let mut changed=false;
        for &(longer,shorter) in edges {
            let next=regions[longer]|regions[shorter];
            if next&!allowed[longer]!=0{return Ok(None)}
            if next!=regions[longer]{regions[longer]=next;changed=true;}
        }
        if !changed{return Ok(Some(regions))}
    }
    Err(LifetimeError::NonConvergent)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sub(a:u64,b:u64)->bool{a&b==a}
    #[test]
    fn exhaustive_lifetime_regions(){
        let pairs=[(0,1),(0,2),(1,0),(1,2),(2,0),(2,1)];
        let masks:Vec<[u64;3]>=(0..64).map(|i|[i&3,(i>>2)&3,(i>>4)&3]).collect();
        let(mut cases,mut feasible,mut rejected,mut assignments)=(0,0,0,0);
        for g in 0..64 {
            let edges:Vec<_>=pairs.iter().enumerate().filter(|(i,_)|g&(1<<i)!=0).map(|(_,e)|*e).collect();
            let candidates:Vec<_>=masks.iter().filter(|a|edges.iter().all(|&(x,y)|sub(a[y],a[x]))).collect();
            for r in &masks {for u in &masks {
                let mut least:Option<[u64;3]>=None;
                for a in &candidates {
                    assignments+=1;
                    if (0..3).all(|i|sub(r[i],a[i])&&sub(a[i],u[i])){
                        least=Some(match least{None=>**a,Some(old)=>std::array::from_fn(|i|old[i]&a[i])});
                    }
                }
                let got=solve(2,r,u,&edges).unwrap();
                assert_eq!(got.as_deref(),least.as_ref().map(|x|x.as_slice()));
                cases+=1;if got.is_some(){feasible+=1}else{rejected+=1}
            }}
        }
        let mut r=vec![0;64];r[63]=1u64<<63;
        let mut u=vec![u64::MAX;64];let mut edges:Vec<_>=(0..63).map(|i|(i,i+1)).collect();
        assert_eq!(solve(64,&r,&u,&edges).unwrap().unwrap(),vec![1u64<<63;64]);
        edges.push((63,0));assert_eq!(solve(64,&r,&u,&edges).unwrap().unwrap(),vec![1u64<<63;64]);
        assert_eq!(r[0],0);u[0]=0;assert_eq!(solve(64,&r,&u,&edges),Ok(None));
        assert_eq!(solve(65,&r,&u,&edges),Err(LifetimeError::InvalidInput));
        assert_eq!(solve(1,&[2],&[3],&[]),Err(LifetimeError::InvalidInput));
        assert_eq!(solve(1,&[1],&[0],&[(0,1)]),Err(LifetimeError::InvalidInput));
        assert_eq!(solve(1,&[0],&[],&[]),Err(LifetimeError::InvalidInput));
        assert_eq!(solve(1,&[0],&[0],&vec![(0,0);4097]),Err(LifetimeError::InvalidInput));
        assert_eq!((cases,feasible,rejected,assignments),(262144,23094,239050,3702784));
        println!("LIFETIME_REGIONS_PASS cases={cases} feasible={feasible} rejected={rejected} assignments={assignments} malformed=5 chain=4");
    }
}
