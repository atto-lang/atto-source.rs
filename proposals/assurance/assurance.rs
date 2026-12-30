// Standalone Rust 2021 model for an already-resolved, immutable typed IR.
// Authority and binding come from compiler-owned symbol resolution.
mod checker {
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct Binding {
        pub value_ssa: u32, pub predicate: u32, pub source: u32,
        pub revision: u64, pub policy: u32,
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Origin { Prediction, Guard, Catalog, Cast, Generic, Wire, Foreign }
    pub struct Validated(Binding);
    pub struct Verified(Binding);
    pub struct Proven<const MASK:u8>(u8);
    pub fn validate(b:Binding, origin:Origin, guard:bool)->Option<Validated>{
        (origin==Origin::Guard && guard).then_some(Validated(b))
    }
    pub fn issue(v:Validated, issuer:Origin, observed:Binding)->Option<Verified>{
        (issuer==Origin::Catalog && observed==v.0).then_some(Verified(observed))
    }
    pub fn consume(v:Verified, required:Binding)->bool { v.0==required }
    // Finite proposition: every accepted 3-bit input has the required bits.
    // The certificate enumerates ALL accepted inputs of the supplied truth table.
    pub fn prove<const MASK:u8>(table:u8, cases:&[u8])->Option<Proven<MASK>>{
        if MASK==0 || MASK>7 || cases.len()>8 {return None;}
        let mut seen=0u8;
        for &x in cases {
            if x>7 || x & MASK != MASK || seen & (1u8<<x)!=0 {return None;}
            seen |= 1u8<<x;
        }
        (seen==table).then_some(Proven(table))
    }
    impl<const MASK:u8> Proven<MASK> { pub fn applies(&self,table:u8)->bool{self.0==table} }
    pub struct Pending(pub Binding);
    pub struct Closed;
    impl Pending {
        pub fn finish(self,v:Verified)->Option<Closed>{
            consume(v,self.0).then_some(Closed)
        }
    }
}
use checker::*;
fn main(){
    let b=Binding{value_ssa:1,predicate:2,source:3,revision:4,policy:5};
    let checked=||validate(b,Origin::Guard,true).unwrap();
    for o in [Origin::Prediction,Origin::Cast,Origin::Generic,Origin::Wire,Origin::Foreign] {
        assert!(validate(b,o,true).is_none());
        assert!(issue(checked(),o,b).is_none());
    }
    assert!(validate(b,Origin::Guard,false).is_none());
    for other in [Binding{value_ssa:0,..b},Binding{predicate:0,..b},Binding{source:0,..b},
                  Binding{revision:0,..b},Binding{policy:0,..b}]{
        assert!(issue(checked(),Origin::Catalog,other).is_none());
        assert!(!consume(issue(checked(),Origin::Catalog,b).unwrap(),other));
    }
    assert!(Pending(b).finish(issue(checked(),Origin::Catalog,b).unwrap()).is_some());
    for table in 0u8..=255 {
        let witness:Vec<u8>=(0u8..8).filter(|&x|table&(1u8<<x)!=0).collect();
        assert_eq!(prove::<7>(table,&witness).is_some(), table==0 || table==128);
    }
    assert!(!prove::<7>(128,&[7]).unwrap().applies(129));
    assert!(prove::<7>(128,&[]).is_none());
    assert!(prove::<7>(128,&[7,7]).is_none());
    assert!(prove::<7>(128,&[8]).is_none());
    #[cfg(forge)] let _=Verified(b);
    #[cfg(reuse)] {
        let p=Pending(b);
        let _=p.finish(issue(checked(),Origin::Catalog,b).unwrap());
        let _=p.finish(issue(checked(),Origin::Catalog,b).unwrap());
    }
}
