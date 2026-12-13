//! Replay portable expected results from the independent ordered-vector oracle.
//! Exercises the actual Rust host allocator, not compiler-generated guests.
use atto_compiler::generator_frame::{GuestStableArenaReference, GuestStableArenaReceipt};

#[test]
fn stable_arena_replays_independent_scan_oracle() {
    let corpus = include_str!("fixtures/stable-generator-arena-v1.trace");
    let mut arena: Option<GuestStableArenaReference> = None;
    let mut receipts: Vec<Option<GuestStableArenaReceipt>> = Vec::new();
    let mut foreign_arena = GuestStableArenaReference::new(64, 1).unwrap();
    let foreign = foreign_arena.allocate(0).unwrap();
    let (mut profiles, mut operations) = (0, 0);
    for (line_no, line) in corpus.lines().enumerate() {
        if line.starts_with('#') || line.is_empty() { continue; }
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields[0] == "arena" {
            if let Some(a) = &arena {
                assert_eq!(a.usage(), (0,0,0,0), "previous profile not drained");
                assert!(a.audit());
            }
            assert_eq!(fields.len(), 3);
            arena = Some(GuestStableArenaReference::new(
                fields[1].parse().unwrap(), fields[2].parse().unwrap()).unwrap());
            receipts.clear();
            profiles += 1;
            continue;
        }
        let a = arena.as_mut().expect("profile before operations");
        let n = fields.len();
        let expected = fields[n-5];
        let expected_usage: (u32,u32,u32,u32) = (
            fields[n-4].parse().unwrap(), fields[n-3].parse().unwrap(),
            fields[n-2].parse().unwrap(), fields[n-1].parse().unwrap());
        let receipt = |id: &str| receipts.get(id.parse::<usize>().unwrap()).copied().flatten();
        let bool_result = |ok: bool| if ok { "1".to_owned() } else { "0".to_owned() };
        let actual = match fields[0] {
            "alloc" => {
                assert_eq!(n, 8);
                let id: usize = fields[1].parse().unwrap();
                assert_eq!(id, receipts.len());
                let r = a.allocate(fields[2].parse().unwrap());
                receipts.push(r);
                bool_result(r.is_some())
            }
            "close" => {
                assert_eq!(n, 7);
                bool_result(receipt(fields[1]).and_then(|r| a.close(r)).is_some())
            }
            "read" => {
                assert_eq!(n, 8);
                let slot = fields[2].parse().unwrap();
                receipt(fields[1]).and_then(|r| a.read_slot(r, slot))
                    .map_or_else(|| "-".to_owned(), |v| v.to_string())
            }
            "write" => {
                assert_eq!(n, 9);
                let slot = fields[2].parse().unwrap();
                let value = fields[3].parse().unwrap();
                bool_result(receipt(fields[1]).and_then(|r| a.write_slot(r, slot, value)).is_some())
            }
            "trim" => { assert_eq!(n, 6); a.trim_one().to_string() }
            "foreign" => { assert_eq!(n, 6); bool_result(a.close(foreign).is_some()) }
            other => panic!("unknown operation {other}"),
        };
        assert_eq!(actual, expected, "line {}: {}", line_no+1, line);
        assert_eq!(a.usage(), expected_usage, "line {}: {}", line_no+1, line);
        assert!(a.audit(), "line {}: {}", line_no+1, line);
        operations += 1;
    }
    let a = arena.expect("at least one profile");
    assert_eq!(a.usage(), (0,0,0,0));
    assert!(a.audit());
    assert_eq!((profiles, operations), (5, 10421));
    foreign_arena.close(foreign).unwrap();
    assert_eq!(foreign_arena.trim_one(), 56);
    assert!(foreign_arena.audit());
}
