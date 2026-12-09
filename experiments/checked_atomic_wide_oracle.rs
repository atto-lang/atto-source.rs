//! Native host-only differential: real Rust atomic vs independent i128 oracle.
#[path = "checked_atomic_i64_v1.rs"]
mod atomic;
use atomic::{AtomicError, CheckedAtomicI64Cell, CompareExchange};
const VALUES: [i64; 11] = [i64::MIN,i64::MIN+1,i64::MIN/2,-2,-1,0,1,2,i64::MAX/2,i64::MAX-1,i64::MAX];
fn main() {
    let mut count=0;
    for a in VALUES { for b in VALUES { for order in -1..=5 { for sub in [false,true] {
        let c=CheckedAtomicI64Cell::new(a);
        let wide=if sub { i128::from(a)-i128::from(b) } else { i128::from(a)+i128::from(b) };
        let (expected,final_value)=if !(0..=4).contains(&order) { (Err(AtomicError::InvalidOrder),a) }
            else if wide<i128::from(i64::MIN)||wide>i128::from(i64::MAX) { (Err(AtomicError::Overflow),a) }
            else { (Ok(a),wide as i64) };
        let actual=if sub {c.fetch_sub(b,order)} else {c.fetch_add(b,order)};
        assert_eq!(actual,expected,"a={a} b={b} order={order} sub={sub}");
        assert_eq!(c.load(4),Ok(final_value));
        count+=1;
    }}}}
    // Exercise all other operations with actual receipts and state.
    let c=CheckedAtomicI64Cell::new(6);
    assert_eq!(c.fetch_and(3,4),Ok(6)); assert_eq!(c.fetch_or(4,4),Ok(2));
    assert_eq!(c.fetch_xor(3,4),Ok(6)); assert_eq!(c.swap(42,4),Ok(5));
    assert_eq!(c.compare_exchange(41,7,4,4),Ok(CompareExchange{exchanged:false,observed:42}));
    assert_eq!(c.compare_exchange(42,7,4,4),Ok(CompareExchange{exchanged:true,observed:42}));
    assert_eq!(c.store(9,4),Ok(())); assert_eq!(c.load(4),Ok(9));
    assert_eq!(count,1694);
    println!("RUST_ATOMIC_WIDE_ORACLE_PASS cases={count}");
}
