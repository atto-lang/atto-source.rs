//! Standalone logical aggregate layout parity with Java #2767 / LLVM #1364.
#[derive(Clone, Copy, Debug)]
struct Life { begin:i32, end:i32, bytes:usize, align:usize }
#[derive(Debug,PartialEq,Eq)]
struct Layout { offsets:Vec<usize>, bytes:usize, align:usize }
fn rounded(n:usize,a:usize)->usize{(n+a-1)&!(a-1)}
fn concurrent(a:Life,b:Life)->bool{a.begin<b.end&&b.begin<a.end}
fn overlap(a:usize,an:usize,b:usize,bn:usize)->bool{a<b+bn&&b<a+an}
fn plan(v:&[Life],budget:usize)->Option<Layout>{
    if budget>65536||v.len()>256{return None}
    let mut r=Layout{offsets:vec![usize::MAX;v.len()],bytes:0,align:1};
    for x in v {
        if x.begin<0||x.end<=x.begin||x.bytes==0||x.bytes>65536||x.align>64||!x.align.is_power_of_two(){return None}
        r.align=r.align.max(x.align);
    }
    let mut order:Vec<_>=(0..v.len()).collect();order.sort_by_key(|&i|(v[i].begin,i));
    let mut active:Vec<usize>=Vec::new();
    for i in order {
        let x=v[i];active.retain(|&j|v[j].end>x.begin);active.sort_by_key(|&j|r.offsets[j]);
        let mut p=0;
        for &j in &active{
            p=rounded(p,x.align);
            if p<=r.offsets[j]&&x.bytes<=r.offsets[j]-p{break}
            p=p.max(r.offsets[j]+v[j].bytes);
        }
        p=rounded(p,x.align);
        if p>budget||x.bytes>budget-p{return None}
        r.bytes=r.bytes.max(p+x.bytes);
        if rounded(r.bytes,r.align)>budget{return None}
        r.offsets[i]=p;active.push(i);
    }
    r.bytes=rounded(r.bytes,r.align);Some(r)
}
fn oracle(v:&[Life],budget:usize)->Option<Layout>{
    let mut r=Layout{offsets:vec![usize::MAX;v.len()],bytes:0,align:v.iter().map(|x|x.align).max().unwrap_or(1)};
    let mut order:Vec<_>=(0..v.len()).collect();order.sort_by_key(|&i|(v[i].begin,i));
    for i in order{
        let x=v[i];let limit=budget.checked_sub(x.bytes)?;
        let p=(0..=limit).find(|&p|p%x.align==0&&v.iter().enumerate().all(|(j,&y)|r.offsets[j]==usize::MAX||!concurrent(x,y)||!overlap(p,x.bytes,r.offsets[j],y.bytes)))?;
        r.bytes=r.bytes.max(p+x.bytes);
        if r.bytes.div_ceil(r.align)*r.align>budget{return None}
        r.offsets[i]=p;
    }
    r.bytes=r.bytes.div_ceil(r.align)*r.align;Some(r)
}
#[test]
fn exact_java_and_cpp_layout_parity(){
    let mut options=Vec::new();
    for begin in 0..3{for end in begin+1..=3{for bytes in [1,3,8]{for align in [1,2,4]{options.push(Life{begin,end,bytes,align})}}}}
    let mut cases=0;let mut accepted=0;let mut rejected=0;
    for &a in &options{for &b in &options{for &c in &options{for budget in [0,8,16,32]{
        let v=[a,b,c];let p=plan(&v,budget);assert_eq!(p,oracle(&v,budget));
        cases+=1;
        if let Some(p)=p{
            accepted+=1;
            for i in 0..v.len(){
                assert_eq!(p.offsets[i]%v[i].align,0);assert!(p.offsets[i]+v[i].bytes<=p.bytes);
                for j in 0..i{if concurrent(v[i],v[j]){assert!(!overlap(p.offsets[i],v[i].bytes,p.offsets[j],v[j].bytes))}}
            }
        }else{rejected+=1}
    }}}}
    let x=|begin,end,bytes,align|Life{begin,end,bytes,align};
    assert_eq!(plan(&[x(0,1,65536,64)],65536).unwrap().bytes,65536);
    assert_eq!(plan(&[x(0,1,32,16),x(1,2,32,16)],32).unwrap().bytes,32);
    assert!(plan(&[x(0,2,32,16),x(1,2,32,16)],32).is_none());
    for bad in [x(0,0,1,1),x(-1,1,1,1),x(0,1,0,1),x(0,1,1,3),x(0,1,usize::MAX,1)]{assert!(plan(&[bad],65536).is_none())}
    assert!(plan(&[x(0,1,1,64)],63).is_none());assert!(plan(&[],65537).is_none());
    assert_eq!((cases,accepted,rejected),(629856,340722,289134));
    println!("AGGREGATE_STACK_LAYOUT_PASS cases={cases} accepted={accepted} rejected={rejected} negatives=8");
}
