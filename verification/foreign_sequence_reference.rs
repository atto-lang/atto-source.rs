// Standalone Rust reference: sequential checked foreign calls, not Atto lowering.
// The trace records actual closure invocations; output is only written on success.
fn sequence<F>(a: i64, b: i64, out: &mut i64, mut abs: F) -> bool
where F: FnMut(i64) -> Option<i64>
{
    let Some(x) = abs(a) else { return false; };
    let Some(y) = abs(b) else { return false; };
    *out = x.max(y);
    true
}

fn main() {
    const LO: i64 = i64::MIN;
    const HI: i64 = i64::MAX;
    const V: [i64; 11] = [LO, LO+1, -65536, -42, -1, 0, 1, 42, 65536, HI-1, HI];
    let (mut count, mut failures, mut early, mut late) = (0, 0, 0, 0);
    for a in V {
        for b in V {
            for prior in [LO, 12345, HI] {
                let mut out = prior;
                let mut trace = [0i64; 2];
                let mut calls = 0;
                let ok = sequence(a, b, &mut out, |x| {
                    assert!(calls < 2);
                    trace[calls] = x;
                    calls += 1;
                    x.checked_abs()
                });
                let x = i128::from(a).abs();
                let y = i128::from(b).abs();
                let expected_ok = x <= i128::from(HI) && y <= i128::from(HI);
                let expected_out = if expected_ok { i64::try_from(x.max(y)).unwrap() } else { prior };
                let expected_calls = if a == LO { 1 } else { 2 };
                assert_eq!((ok, out, calls), (expected_ok, expected_out, expected_calls));
                assert_eq!(trace[0], a);
                if calls == 2 { assert_eq!(trace[1], b); }
                let encoded_trace = if calls == 1 { 1 } else { 12 };
                // The last column is the successful-commit indicator, not a store count.
                println!("{a},{b},{prior},{},{out},{encoded_trace},{}", u8::from(ok), u8::from(ok));
                count += 1;
                if !ok {
                    failures += 1;
                    if a == LO { early += 1; } else { late += 1; }
                }
            }
        }
    }
    assert_eq!((count, failures, early, late), (363, 63, 33, 30));
    eprintln!("cases={count} failures={failures} early={early} late={late}");
}
