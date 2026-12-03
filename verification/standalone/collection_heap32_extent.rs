// Actual production arithmetic module, isolated from cargo dependencies.
#[path = "../../src/collection_storage_placement.rs"]
mod production;
use production::{heap32_cell_span, plan, Error, Facts, Lifetime, Storage, OFFSET32_END};

#[test]
fn independent_wide_extent_oracle() {
    let caps = [0, 8, 16, 127, 128, 4096, OFFSET32_END-1, OFFSET32_END, OFFSET32_END+1, u64::MAX];
    let starts = [0, 1, 7, 8, 16, 120, 4088, 0x7ffffff8, 0x80000000, 0xfffffff0, 0xfffffff8, u32::MAX];
    let extents = [0, 1, 7, 8, 9, 16, 64, 128, OFFSET32_END-8, OFFSET32_END, u64::MAX];
    let lengths = [0, 1, 2, 8, 16, (OFFSET32_END/8)-1, OFFSET32_END/8, u64::MAX/8, u64::MAX/8+1, u64::MAX];
    let indexes = [i64::MIN,-4294967296,-1,0,1,7,8,15,16,536870910,536870911,2147483648,4294967296,i64::MAX];
    let mut n = 0u64;
    let mut admitted = 0u64;
    for cap in caps { for start in starts { for extent in extents { for len in lengths { for index in indexes {
        let s = u128::from(start);
        let logical = u128::from(len)*8;
        let cap128 = u128::from(cap);
        let extent128 = u128::from(extent);
        let expected = cap<=OFFSET32_END && start!=0 && start%8==0 && s<cap128 &&
            len>0 && logical<=extent128 && s+extent128<=cap128 &&
            index>=0 && (index as u128)<u128::from(len);
        let actual = heap32_cell_span(cap,start,extent,len,index);
        if expected {
            let offset = s+(index as u128)*8;
            assert_eq!(actual,Ok((u32::try_from(offset).unwrap(),u64::try_from(offset+8).unwrap())));
            admitted+=1;
        } else { assert!(actual.is_err(),"unexpected admission: {cap} {start} {extent} {len} {index}"); }
        n+=1;
    }}}}}
    assert_eq!(n,184_800);
    assert!(admitted>0 && admitted<n);
    println!("HEAP32_WIDE_EXTENT_PASS cases={n} admitted={admitted} rejected={}",n-admitted);
}
#[test]
fn last_cell_and_failure_controls() {
    assert_eq!(heap32_cell_span(OFFSET32_END,0xfffffff8,8,1,0),Ok((0xfffffff8,OFFSET32_END)));
    assert_eq!(heap32_cell_span(OFFSET32_END,8,OFFSET32_END-8,536870911,536870910),Ok((0xfffffff8,OFFSET32_END)));
    assert_eq!(heap32_cell_span(OFFSET32_END,8,OFFSET32_END-8,536870911,536870911),Err(Error::IndexOutOfBounds));
    assert_eq!(heap32_cell_span(OFFSET32_END,8,OFFSET32_END-8,536870912,0),Err(Error::InvalidExtent));
    assert_eq!(heap32_cell_span(OFFSET32_END,0,8,1,0),Err(Error::InvalidRegion));
    assert_eq!(heap32_cell_span(OFFSET32_END+1,8,8,1,0),Err(Error::InvalidRegion));
    assert_eq!(heap32_cell_span(128,8,120,u64::MAX/8+1,0),Err(Error::Overflow));
    assert_eq!(heap32_cell_span(128,8,121,1,0),Err(Error::InvalidExtent));
}
#[test]
fn placement_budget_and_lifetime_boundaries() {
    let mut f=Facts{static_len:Some(1),len:1,lifetime:Lifetime::Frame,ownership_proved:true,identity_observable:false,stack_remaining:8,heap_remaining:0};
    assert_eq!(plan(f),Ok(Storage::Stack{bytes:8}));
    f.stack_remaining=7;
    assert_eq!(plan(f),Err(Error::HeapBudget));
    f.heap_remaining=8;
    assert_eq!(plan(f),Ok(Storage::Heap32{bytes:8}));
    f.stack_remaining=8; f.lifetime=Lifetime::OwnerRegion;
    assert_eq!(plan(f),Ok(Storage::Heap32{bytes:8}));
    f.lifetime=Lifetime::Frame; f.identity_observable=true;
    assert_eq!(plan(f),Ok(Storage::Heap32{bytes:8}));
    f.identity_observable=false; f.static_len=None;
    assert_eq!(plan(f),Ok(Storage::Heap32{bytes:8}));
    f.lifetime=Lifetime::DestinationRegion;
    assert_eq!(plan(f),Ok(Storage::Heap32{bytes:8}));
    f.ownership_proved=false;
    assert_eq!(plan(f),Err(Error::MissingOwnershipProof));
    f.ownership_proved=true; f.lifetime=Lifetime::Unknown;
    assert_eq!(plan(f),Err(Error::UnknownLifetime));
    f.lifetime=Lifetime::OwnerRegion; f.heap_remaining=u64::MAX; f.len=536870911;
    assert_eq!(plan(f),Ok(Storage::Heap32{bytes:OFFSET32_END-8}));
    f.len=536870912;
    assert_eq!(plan(f),Err(Error::HeapBudget));
    f.len=u64::MAX/8+1;
    assert_eq!(plan(f),Err(Error::Overflow));
}
