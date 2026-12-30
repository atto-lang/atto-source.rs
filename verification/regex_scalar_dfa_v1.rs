//! Standalone host kernel; not guest lowering.
#[derive(Debug, PartialEq, Eq)]
enum Outcome { Match, NoMatch, Budget }
struct Dfa { intervals: Vec<(u32,u32)>, rows: Vec<usize>, accept: Vec<bool>, start: usize }
impl Dfa {
    fn new(c: &[(u32,u32)], r: &[usize], a: &[bool], s: usize) -> Option<Self> {
        if a.is_empty() || a.len()>4096 || c.len()<2 || c.len()>4096 ||
            a.len().checked_mul(c.len())? > 1048576 || r.len()!=a.len()*c.len() || s>=a.len() { return None; }
        let mut next=0;
        for &(lo,hi) in c {
            if lo!=next || hi<lo || char::from_u32(lo).is_none() || char::from_u32(hi).is_none() ||
                (lo<0xd800 && hi>=0xe000) { return None; }
            next=if hi==0xd7ff {0xe000} else {hi+1};
        }
        if next!=0x110000 || r.iter().any(|&q| q>=a.len()) { return None; }
        Some(Self { intervals:c.to_vec(), rows:r.to_vec(), accept:a.to_vec(), start:s })
    }
    fn run(&self, input: &str, limit: u64) -> (Outcome,u64) {
        let mut q=self.start;
        let mut used=0;
        for ch in input.chars() {
            if used==limit { return (Outcome::Budget,used); }
            used+=1;
            let i=self.intervals.partition_point(|&(_,hi)| hi<(ch as u32));
            q=self.rows[q*self.intervals.len()+i];
        }
        (if self.accept[q] {Outcome::Match} else {Outcome::NoMatch},used)
    }
}
fn main() {
    let c=[(0,96),(97,97),(98,0xd7ff),(0xe000,0x10ffff)];
    let mut words=vec![String::new()];
    for n in 0..3 {
        let old=words.clone();
        for w in old.iter().filter(|w| w.chars().count()==n) {
            for ch in ['a','b','😀'] { let mut v=w.clone(); v.push(ch); words.push(v); }
        }
    }
    let (mut cases,mut budgets)=(0,0);
    for m in 0usize..16 { for f in 0usize..4 {
        let d=[[m&1,(m>>1)&1],[(m>>2)&1,(m>>3)&1]];
        let a=[f&1!=0,f&2!=0];
        let r=[d[0][1],d[0][0],d[0][1],d[0][1],d[1][1],d[1][0],d[1][1],d[1][1]];
        let p=Dfa::new(&c,&r,&a,0).unwrap();
        for w in &words {
            let mut q=0; for ch in w.chars() { q=d[q][usize::from(ch!='a')]; }
            let n=w.chars().count() as u64;
            assert_eq!(p.run(w,n),(if a[q] {Outcome::Match} else {Outcome::NoMatch},n)); cases+=1;
            for b in 0..n { assert_eq!(p.run(w,b),(Outcome::Budget,b)); budgets+=1; }
        }
    }}
    let mut r=[0,1,0,0,1,1,1,1]; let mut a=[false,true];
    let p=Dfa::new(&c,&r,&a,0).unwrap(); r[1]=0; a[1]=false;
    assert_eq!(p.run("a",1),(Outcome::Match,1));
    assert!(Dfa::new(&c,&r,&a,2).is_none());
    assert!(Dfa::new(&c,&r[..7],&a,0).is_none());
    let mut bad=c; bad[0].0=1; assert!(Dfa::new(&bad,&r,&a,0).is_none());
    bad=c; bad[1].0=96; assert!(Dfa::new(&bad,&r,&a,0).is_none());
    bad=c; bad[2].1=0xe000; assert!(Dfa::new(&bad,&r,&a,0).is_none());
    assert!(Dfa::new(&c[..3],&r[..6],&a,0).is_none());
    r[0]=2; assert!(Dfa::new(&c,&r,&a,0).is_none());
    assert_eq!((cases,budgets),(2560,6528));
    println!("cases={cases} budgets={budgets} malformed=7");
}
