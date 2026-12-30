// Standalone reference only. Not a production Atto compiler or foreign ABI proof.
fn combine(a: i64, b: i64, out: &mut i64) -> bool {
    let Some(p) = a.checked_mul(3) else { return false; };
    let Some(v) = p.checked_add(b) else { return false; };
    *out = v;
    true
}
const DOMAIN: [i64; 12] = [
    i64::MIN, i64::MIN / 3 - 1, i64::MIN / 3, -42, -1, 0, 1, 7, 42,
    i64::MAX / 3, i64::MAX / 3 + 1, i64::MAX,
];
const SENTINEL: i64 = 0x123456789abcdef;

fn check(a: i64, b: i64, ok: &mut u64, overflow: &mut u64) {
    let p = i128::from(a) * 3;
    let s = p + i128::from(b);
    let expected = i64::try_from(p).is_ok() && i64::try_from(s).is_ok();
    let mut out = SENTINEL;
    let actual = combine(a, b, &mut out);
    assert_eq!(actual, expected, "admission a={a} b={b}");
    if actual {
        assert_eq!(i128::from(out), s, "result a={a} b={b}");
        *ok += 1;
    } else {
        assert_eq!(out, SENTINEL, "failure atomicity a={a} b={b}");
        *overflow += 1;
    }
}
fn main() {
    let (mut ok, mut overflow) = (0, 0);
    for a in DOMAIN { for b in DOMAIN { check(a, b, &mut ok, &mut overflow); } }
    assert_eq!((ok, overflow), (82, 62));
    println!("SHARED_BOUNDARY_PASS valid={ok} overflow={overflow}");
    for a in i16::MIN..=i16::MAX {
        for b in DOMAIN { check(i64::from(a), b, &mut ok, &mut overflow); }
    }
    assert_eq!((ok, overflow), (720_979, 65_597));
    let mut out = 0;
    assert!(combine(11, 9, &mut out));
    assert_eq!(out, 42);
    println!("NATIVE_REFERENCE_PASS total={} valid={ok} overflow={overflow} result={out}", ok+overflow);
}
