// Source-free reference; not an Atto compiler or guest. NOT_EXECUTED.
fn apply(b: i64, a: i64, c: i64) -> i64 {
    if b < 0 || a < 0 || c < 0 || a > b { return -1; }
    let r = b - a;
    if c > r { -1 } else { r - c }
}
fn main() {
    let (mut valid, mut invalid) = (0u64, 0u64);
    for b in -128i64..=127 {
        for a in -128i64..=127 {
            for c in -128i64..=127 {
                let ok = b >= 0 && a >= 0 && c >= 0 && a+c <= b;
                assert_eq!(apply(b,a,c), if ok {b-a-c} else {-1});
                if ok { valid += 1; } else { invalid += 1; }
            }
        }
    }
    let m = i64::MAX;
    for (b,a,c,e) in [(m,m,0,0),(m,0,m,0),(m,m,1,-1),(m,m,m,-1),
        (m,i64::MIN,0,-1),(100,40,30,30),(100,70,70,-1),(0,0,0,0)] {
        assert_eq!(apply(b,a,c),e);
    }
    assert_eq!((valid, invalid),(357760,16419456));
    println!("valid={valid} invalid={invalid} edges=8");
}
