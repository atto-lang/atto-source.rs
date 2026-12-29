//! Restricted, standalone scalar block slot planner parity candidate.
//! Logical payload cells only, not a physical stack or source compiler claim.
#[derive(Clone, Copy, Debug)]
enum Value { Lit, Ref(usize) }
#[derive(Clone, Debug)]
struct Edge { target: usize, args: Vec<Value> }
#[derive(Clone, Debug)]
enum Term { Ret(Value), Jump(Edge), Branch(Value,Value,Edge,Edge) }
#[derive(Clone, Debug)]
struct Block { arity: usize, ops: Vec<(Value,Value)>, term: Term }
#[derive(Debug)]
struct BlockPlan { slots: Vec<usize>, cells: usize }
#[derive(Debug)]
struct Plan { blocks: Vec<BlockPlan>, payload: usize, scratch: usize }

fn checked_value(v:Value,limit:usize)->Result<(),&'static str>{
    match v {Value::Ref(i) if i>=limit=>Err("undefined value"),_=>Ok(())}
}
fn check_edge(e:&Edge,id:usize,limit:usize,blocks:&[Block])->Result<(),&'static str>{
    if e.target<=id||e.target>=blocks.len(){return Err("forward edge required")}
    if e.args.len()!=blocks[e.target].arity{return Err("edge arity")}
    for &v in &e.args {checked_value(v,limit)?;} Ok(())
}
fn verify(blocks:&[Block],arity:usize)->Result<(),&'static str>{
    if blocks.is_empty()||blocks.len()>64||arity>8||blocks[0].arity!=arity{return Err("entry inventory")}
    let mut inventory=0;
    for b in blocks{
        if b.arity>8||b.ops.len()>256{return Err("block inventory")}
        inventory+=b.ops.len()+1;
        if inventory>256{return Err("instruction inventory")}
    }
    let mut reachable=vec![false;blocks.len()];reachable[0]=true;
    for (id,b) in blocks.iter().enumerate(){
        if !reachable[id]{return Err("unreachable block")}
        for (i,&(a,c)) in b.ops.iter().enumerate(){checked_value(a,b.arity+i)?;checked_value(c,b.arity+i)?;}
        let limit=b.arity+b.ops.len();
        match &b.term{
            Term::Ret(v)=>checked_value(*v,limit)?,
            Term::Jump(e)=>{check_edge(e,id,limit,blocks)?;reachable[e.target]=true;}
            Term::Branch(a,c,y,n)=>{
                checked_value(*a,limit)?;checked_value(*c,limit)?;
                for e in [y,n]{check_edge(e,id,limit,blocks)?;reachable[e.target]=true;}
            }
        }
    } Ok(())
}
fn plan(blocks:&[Block],arity:usize)->Result<Plan,&'static str>{
    verify(blocks,arity)?;
    let mut result=Plan{blocks:Vec::new(),payload:0,scratch:0};
    for b in blocks{
        let n=b.arity+b.ops.len();let end=b.ops.len();
        let mut last=vec![None::<usize>;n];
        let mut record=|v:Value,i:usize|if let Value::Ref(id)=v{last[id]=Some(last[id].map_or(i,|p|p.max(i)));};
        for (i,&(a,c)) in b.ops.iter().enumerate(){record(a,i);record(c,i);}
        match &b.term{
            Term::Ret(v)=>record(*v,end),
            Term::Jump(e)=>{for &v in &e.args{record(v,end)}result.scratch=result.scratch.max(e.args.len());}
            Term::Branch(a,c,y,n)=>{record(*a,end);record(*c,end);for e in [y,n]{for &v in &e.args{record(v,end)}result.scratch=result.scratch.max(e.args.len());}}
        }
        let mut slots=Vec::with_capacity(n);
        let mut owners=Vec::with_capacity(n);
        for i in 0..b.arity{slots.push(i);owners.push(i);}
        for i in 0..end{
            let slot=owners.iter().position(|&o|last[o].map_or(true,|l|l<=i)).unwrap_or(owners.len());
            let value=b.arity+i;
            if slot==owners.len(){owners.push(value)}else{owners[slot]=value}
            slots.push(slot);
        }
        result.payload=result.payload.max(owners.len());
        result.blocks.push(BlockPlan{slots,cells:owners.len()});
    }
    Ok(result)
}
fn check_block(b:&Block,p:&BlockPlan){
    let mut storage=vec![None;p.cells];
    for i in 0..b.arity{storage[p.slots[i]]=Some(i)}
    let read=|v:Value,s:&[Option<usize>]|if let Value::Ref(i)=v{assert_eq!(s[p.slots[i]],Some(i))};
    for (i,&(a,c)) in b.ops.iter().enumerate(){
        read(a,&storage);read(c,&storage);let v=b.arity+i;storage[p.slots[v]]=Some(v);
    }
    match &b.term{
        Term::Ret(v)=>read(*v,&storage),
        Term::Jump(e)=>{for &v in &e.args{read(v,&storage)}}
        Term::Branch(a,c,y,n)=>{read(*a,&storage);read(*c,&storage);for e in [y,n]{for &v in &e.args{read(v,&storage)}}}
    }
}
fn value(i:usize)->Value{if i==0{Value::Lit}else{Value::Ref(i-1)}}
fn enumerate(arity:usize,count:usize,ops:&mut Vec<(Value,Value)>,tally:&mut (usize,usize)){
    let n=arity+ops.len();
    if ops.len()==count{
        for i in 0..=n{
            let b=Block{arity,ops:ops.clone(),term:Term::Ret(value(i))};
            let p=plan(std::slice::from_ref(&b),arity).unwrap();
            check_block(&b,&p.blocks[0]);assert_eq!(p.scratch,0);assert!(p.payload<=n);
            tally.0+=1;if p.payload<n{tally.1+=1}
        }
        return
    }
    for a in 0..=n{for c in 0..=n{ops.push((value(a),value(c)));enumerate(arity,count,ops,tally);ops.pop();}}
}
#[test]
fn exact_java_slot_history_parity(){
    let mut tally=(0,0);
    for arity in 0..=3{for n in 0..=3{enumerate(arity,n,&mut Vec::new(),&mut tally)}}
    assert_eq!(tally,(128840,128820));
    let r=Value::Ref;
    let b0=Block{arity:2,ops:vec![(r(0),r(1))],term:Term::Branch(r(0),r(1),Edge{target:1,args:vec![r(1),r(0)]},Edge{target:1,args:vec![r(2),r(1)]})};
    let b1=Block{arity:2,ops:vec![(r(0),r(1))],term:Term::Ret(r(2))};
    let blocks=vec![b0,b1];let p=plan(&blocks,2).unwrap();
    for (b,p) in blocks.iter().zip(&p.blocks){check_block(b,p)}
    assert_eq!((p.payload,p.scratch),(3,2));
    let chain=Block{arity:1,ops:(0..255).map(|i|(r(i),Value::Lit)).collect(),term:Term::Ret(r(255))};
    assert_eq!(plan(&[chain],1).unwrap().payload,1);
    let invalid=Block{arity:1,ops:vec![],term:Term::Ret(r(1))};
    assert!(plan(&[invalid],1).is_err());
    let jump=Block{arity:1,ops:vec![],term:Term::Jump(Edge{target:1,args:vec![r(0)]})};
    let ret=Block{arity:1,ops:vec![],term:Term::Ret(r(0))};
    assert_eq!(plan(&[jump,ret],1).unwrap().scratch,1);
    println!("RUST_SCALAR_STACK_PLAN_PASS cases=128840 reused=128820 branch=1 chain=255 negative=1");
}
