//! Shared geometry vectors, not allocation authority or guest certification.
//! Exact source: atto-platform-conformance#971, corpus blob 40219396754deaf70f11c830a96b3dd149dc67ec.
use atto_compiler::{actor_slab_heap::Ref32, collection_storage_placement::heap32_cell_span};
use std::collections::BTreeSet;

#[test]
fn shared_reference_encoding_vectors() {
    let corpus = include_str!("fixtures/heap-reference-encoding-v1/cases.tsv");
    let mut lines = corpus.lines();
    assert_eq!(lines.next(), Some("encoding\tword\tregion_bytes\taccess_bytes\texpected\toffset_decimal"));
    let mut seen = BTreeSet::new();
    let mut scaled = 0;
    let mut direct = 0;
    let mut direct_outside_profile = 0;
    for row in lines {
        let fields: Vec<_> = row.split('\t').collect();
        let [encoding, word, region, width, verdict, offset] = fields.as_slice() else { panic!("invalid row: {row}") };
        assert!(seen.insert((*encoding,*word,*region,*width)), "duplicate: {row}");
        let w: i128 = word.parse().unwrap();
        let region: u64 = region.parse().unwrap();
        let width: u64 = width.parse().unwrap();
        let expected = match *verdict {
            "GEOMETRY_OK" => Some(offset.parse::<u64>().unwrap()),
            "REJECT" => { assert_eq!(*offset, "-"); None }
            _ => panic!("invalid verdict: {row}"),
        };
        match *encoding {
            "scaled8-plus1-ref32" => {
                let actual = u32::try_from(w).ok().and_then(Ref32::from_word)
                    .and_then(|r| r.checked_region_offset(region, width));
                assert_eq!(actual, expected, "{row}");
                scaled += 1;
            }
            "direct-byte-offset32" if w % 8 == 0 && width == 8 => {
                // The existing direct helper is an aligned i64 cell profile, not a generic byte-span ABI.
                let actual = u32::try_from(w).ok()
                    .and_then(|start| heap32_cell_span(region, start, 8, 1, 0).ok())
                    .map(|(start, end)| { assert_eq!(end, u64::from(start) + 8); u64::from(start) });
                assert_eq!(actual, expected, "{row}");
                direct += 1;
            }
            "direct-byte-offset32" => direct_outside_profile += 1,
            _ => panic!("unknown encoding: {row}"),
        }
    }
    assert_eq!(seen.len(), 2496);
    assert_eq!((scaled, direct, direct_outside_profile), (1248, 52, 1196));
    println!("SHARED_REFERENCE_ENCODING_PASS scaled={scaled} direct_i64={direct} outside_direct_profile={direct_outside_profile}");
}
