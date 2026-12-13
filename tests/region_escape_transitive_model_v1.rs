//! MODEL_ONLY: forward-port the transitive arena escape oracle from #1440.
//! No compiler integration or unbounded proof is claimed.
fn walk(mask: u16, ranks: u8, domains: u8, root: usize) -> bool {
    let mut seen = 0_u8;
    let mut todo = vec![root];
    while let Some(i) = todo.pop() {
        let bit = 1_u8 << i;
        if seen & bit != 0 { continue; }
        seen |= bit;
        if ranks & bit == 0 || domains & bit == 0 { return false; }
        for j in 0..3 {
            if mask & (1_u16 << (3 * i + j)) != 0 { todo.push(j); }
        }
    }
    true
}

fn closure(mask: u16, root: usize) -> u8 {
    let mut reach = 1_u8 << root;
    for _ in 0..3 {
        for i in 0..3 {
            if reach & (1_u8 << i) != 0 {
                reach |= ((mask >> (3 * i)) & 7) as u8;
            }
        }
    }
    reach
}

#[test]
fn region_escape_transitive_and_domain_census() {
    let (mut cases, mut allowed) = (0, 0);
    for mask in 0..512 {
        for ranks in 0..8 {
            for domains in 0..8 {
                for root in 0..3 {
                    let expected = closure(mask, root) & !(ranks & domains) == 0;
                    let actual = walk(mask, ranks, domains, root);
                    assert_eq!(actual, expected, "mask={mask} ranks={ranks} domains={domains} root={root}");
                    cases += 1;
                    allowed += usize::from(actual);
                }
            }
        }
    }
    assert_eq!((cases, allowed), (98304, 8448));
    // 0 -> 1 -> 2: rejecting a hidden short lifetime or foreign domain.
    let chain = (1 << 1) | (1 << 5);
    assert!(walk(chain, 7, 7, 0));
    assert!(!walk(chain, 3, 7, 0));
    assert!(!walk(chain, 7, 3, 0));
    assert!(walk(1 << 1, 3, 3, 0)); // unrelated node need not outlive root.
}
