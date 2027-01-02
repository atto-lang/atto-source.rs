//! Host-only projection of the actual checked guest TProgram at emission.
use crate::{ast::{BinOp,Type},check::{TProgram,TFunc,TStmt,TExpr,TE},Diagnostic,Pos};
use std::collections::{HashMap,HashSet,BTreeSet,BTreeMap};
use std::fmt::Write;
use crate::gradual_scalar_audit as audit;

pub(crate) fn denied(message: &str) -> Diagnostic {
    Diagnostic::new(Pos { line: 1, col: 1 }, "E_INDEX_CFG_UNSUPPORTED", message)
}
type R<T> = Result<T, Diagnostic>;
fn name(s:&str)->bool {
    !s.is_empty() && s.len()<=128 && s.bytes().enumerate().all(|(i,c)|c.is_ascii_alphabetic()||c==b'_'||(i>0&&c.is_ascii_digit()))
}
fn ty(t:Type)->R<&'static str> {
    match t {Type::Int=>Ok("int"),Type::Bool=>Ok("bool"),_=>Err(denied("non-scalar type"))}
}
pub(crate) fn valid_unit(s:&str)->bool {
    !s.is_empty() && !s.contains(':') && !s.contains('\\') && !s.chars().any(char::is_control)
        && s.split('/').all(|p|!p.is_empty()&&p!="."&&p!="..")
}
// Receipt transport admission, not a restriction on canonical logical identity.
// Valid units contain neither controls nor backslashes; quote escapes add one
// byte per ASCII double quote. Include the two enclosing JSON quotes.
pub(crate) const RECEIPT_BYTE_LIMIT: usize = 1_048_576;
pub(crate) fn fits_unit_receipt_budget(unit: &str) -> bool {
    if unit.len() > RECEIPT_BYTE_LIMIT - 2 { return false; }
    let extra = unit.bytes().filter(|&b| b == b'"').count();
    extra <= RECEIPT_BYTE_LIMIT - 2 - unit.len()
}
fn quote(s:&str)->String {
    let mut out=String::from("\"");
    for c in s.chars(){match c {'"'=>out.push_str("\\\""),'\\'=>out.push_str("\\\\"),c if c.is_control()=>{write!(out,"\\u{:04x}",c as u32).unwrap();},_=>out.push(c)}}
    out.push('"');out
}
fn ids(values:&[u32])->String { format!("[{}]",values.iter().map(u32::to_string).collect::<Vec<_>>().join(",")) }
fn edge_args(target:usize,args:&[u32])->String {format!(r#"{{"target":"b{target}","args":{}}}"#,ids(args))}
fn edge(target:usize)->String {edge_args(target,&[])}
struct Block { params:Vec<String>, ops:Vec<String>, term:Option<String>, audit:audit::Block }
struct Builder<'a> { p:&'a TProgram, f:&'a TFunc, blocks:Vec<Block>, next:u32, fuel:&'a mut usize, calls:Vec<(usize,u32,String)>, arithmetic:usize, loops:usize, returns:Vec<usize> }
impl Builder<'_> {
    fn tick(&mut self)->R<()> { if *self.fuel==0 {return Err(denied("CFG work budget"));} *self.fuel-=1; Ok(()) }
    fn block(&mut self)->R<usize> { if self.blocks.len()>=128{return Err(denied("block budget"));} let i=self.blocks.len();self.blocks.push(Block{params:vec![],ops:vec![],term:None,audit:audit::Block::default()});Ok(i) }
    fn op(&mut self,b:usize,t:Type,op:&str,extra:String,audit_op:audit::Op)->R<u32> {
        self.tick()?;if self.next>=65536{return Err(denied("definition budget"));}
        let id=self.next;self.next+=1;
        if matches!(audit_op,audit::Op::Arithmetic(..)){self.arithmetic+=1;}
        self.blocks[b].ops.push(format!(r#"{{"id":{id},"type":"{}","op":"{op}"{extra}}}"#,ty(t)?));self.blocks[b].audit.ops.push((id,audit_op));Ok(id)
    }
    fn expr(&mut self,b:usize,e:&TE,env:&HashMap<u32,u32>,depth:usize)->R<u32> {
        self.tick()?;if depth>=128{return Err(denied("expression depth"));}
        ty(e.ty)?;
        match &e.e {
            TExpr::I64(n) if e.ty==Type::Int=>self.op(b,e.ty,"ConstantI64",format!(r#","integer":"{n}""#),audit::Op::Int(*n)),
            TExpr::Bool(n) if e.ty==Type::Bool=>self.op(b,e.ty,"ConstantBool",format!(r#","boolean":{n}"#),audit::Op::Bool),
            TExpr::Local(slot)=>{
                if self.f.params.iter().chain(&self.f.locals).nth(*slot as usize)!=Some(&e.ty){return Err(denied("local type"));}
                env.get(slot).copied().ok_or_else(||denied("uninitialized local"))
            },
            TExpr::Neg(v) if e.ty==Type::Int&&v.ty==Type::Int=>{
                let right=self.expr(b,v,env,depth+1)?;
                let left=self.op(b,Type::Int,"ConstantI64",r#","integer":"0""#.into(),audit::Op::Int(0))?;
                self.op(b,e.ty,"CheckedSubtract",format!(r#","left":{left},"right":{right}"#),audit::Op::Arithmetic(audit::Arith::Subtract,left,right))
            },
            TExpr::Not(v) if e.ty==Type::Bool&&v.ty==Type::Bool=>{
                let left=self.expr(b,v,env,depth+1)?;
                self.op(b,e.ty,"BoolNot",format!(r#","left":{left}"#),audit::Op::Bool)
            },
            TExpr::Bin(op,l,r)=>{
                if l.ty!=r.ty{return Err(denied("operand types"));}
                let opcode=match (op,l.ty,e.ty){
                    (BinOp::Add,Type::Int,Type::Int)=>"CheckedAdd",
                    (BinOp::Sub,Type::Int,Type::Int)=>"CheckedSubtract",
                    (BinOp::Mul,Type::Int,Type::Int)=>"CheckedMultiply",
                    (BinOp::Div,Type::Int,Type::Int)=>"CheckedDivide",
                    (BinOp::Eq,Type::Int,Type::Bool)=>"EqualI64",
                    (BinOp::Ne,Type::Int,Type::Bool)=>"NotEqualI64",
                    (BinOp::Lt,Type::Int,Type::Bool)=>"LessThanI64",
                    (BinOp::Le,Type::Int,Type::Bool)=>"LessThanOrEqualI64",
                    (BinOp::Gt,Type::Int,Type::Bool)=>"GreaterThanI64",
                    (BinOp::Ge,Type::Int,Type::Bool)=>"GreaterThanOrEqualI64",
                    (BinOp::Eq,Type::Bool,Type::Bool)=>"EqualBool",
                    (BinOp::Ne,Type::Bool,Type::Bool)=>"NotEqualBool",
                    _=>return Err(denied("unsupported binary operator")),
                };
                let left=self.expr(b,l,env,depth+1)?;let right=self.expr(b,r,env,depth+1)?;
                let audit_op=match opcode {
                    "CheckedAdd"=>audit::Op::Arithmetic(audit::Arith::Add,left,right),
                    "CheckedSubtract"=>audit::Op::Arithmetic(audit::Arith::Subtract,left,right),
                    "CheckedMultiply"=>audit::Op::Arithmetic(audit::Arith::Multiply,left,right),
                    "CheckedDivide"=>audit::Op::Arithmetic(audit::Arith::Divide,left,right),
                    "EqualI64"=>audit::Op::Compare(audit::Cmp::Eq,left,right),
                    "NotEqualI64"=>audit::Op::Compare(audit::Cmp::Ne,left,right),
                    "LessThanI64"=>audit::Op::Compare(audit::Cmp::Lt,left,right),
                    "LessThanOrEqualI64"=>audit::Op::Compare(audit::Cmp::Le,left,right),
                    "GreaterThanI64"=>audit::Op::Compare(audit::Cmp::Gt,left,right),
                    "GreaterThanOrEqualI64"=>audit::Op::Compare(audit::Cmp::Ge,left,right),
                    _=>audit::Op::Bool,
                };
                self.op(b,e.ty,opcode,format!(r#","left":{left},"right":{right}"#),audit_op)
            },
            TExpr::Call(index,args)=>{
                let target=self.p.funcs.get(*index as usize).ok_or_else(||denied("unknown call target"))?;
                if target.ret!=e.ty||args.len()!=target.params.len()||args.iter().zip(&target.params).any(|(a,t)|a.ty!=*t){return Err(denied("call signature"));}
                let target_name=target.name.clone();
                let target=quote(&target_name);
                let mut values=Vec::new();for arg in args{values.push(self.expr(b,arg,env,depth+1)?);}
                let id=self.op(b,e.ty,"Call",format!(r#","target":{target},"args":{}"#,ids(&values)),audit::Op::Call)?;
                self.calls.push((b,id,target_name));Ok(id)
            },
            _=>Err(denied("unsupported typed expression")),
        }
    }
    // A terminal typed conditional has no continuation that needs a phi.
    // Keep both arms separate, so only the selected arm executes.
    // Other expression positions remain outside this narrow profile.
    fn return_value(&mut self,b:usize,value:&TE,env:&HashMap<u32,u32>,depth:usize)->R<()> {
        self.tick()?;
        if depth>=128 || value.ty!=self.f.ret {return Err(denied("return depth or type"));}
        if let TExpr::Ternary(cond,yes,no)=&value.e {
            if cond.ty!=Type::Bool || yes.ty!=value.ty || no.ty!=value.ty {
                return Err(denied("conditional operand types"));
            }
            let id=self.expr(b,cond,env,0)?;
            let y=self.block()?;let n=self.block()?;
            self.blocks[b].term=Some(format!(r#"{{"op":"branch","condition":{id},"yes":{},"no":{}}}"#,edge(y),edge(n)));
            self.blocks[b].audit.term=Some(audit::Term::Branch(id,y,n));
            self.return_value(y,yes,env,depth+1)?;
            self.return_value(n,no,env,depth+1)?;
        } else {
            let id=self.expr(b,value,env,0)?;
            self.returns.push(b);
            self.blocks[b].term=Some(format!(r#"{{"op":"return","value":{id}}}"#));
            self.blocks[b].audit.term=Some(audit::Term::Return);
        }
        Ok(())
    }
    fn slot_type(&self,slot:u32)->R<Type>{
        self.f.params.iter().chain(&self.f.locals).nth(slot as usize).copied().ok_or_else(||denied("invalid local slot"))
    }
    fn parameter(&mut self,b:usize,t:Type)->R<u32>{
        self.tick()?;if self.next>=65536{return Err(denied("definition budget"));}
        let id=self.next;self.next+=1;
        self.blocks[b].params.push(format!(r#"{{"id":{id},"type":"{}"}}"#,ty(t)?));self.blocks[b].audit.has_params=true;Ok(id)
    }
    fn jump(&mut self,b:usize,target:usize,args:&[u32]){
        self.blocks[b].term=Some(format!(r#"{{"op":"jump","edge":{}}}"#,edge_args(target,args)));self.blocks[b].audit.term=Some(audit::Term::Jump);
    }
    // Loop bodies admit only normal-fallthrough scalar statements. Explicit
    // control transfers, nested loops and exceptional effects fail closed.
    fn loop_steps(&mut self,b:usize,body:&[TStmt],env:&mut HashMap<u32,u32>,depth:usize)->R<()>{
        if depth>=128{return Err(denied("loop body depth"));}
        for stmt in body{
            self.tick()?;
            match stmt{
                TStmt::Set(slot,value)=>{
                    if self.slot_type(*slot)?!=value.ty{return Err(denied("assignment type"));}
                    let id=self.expr(b,value,env,0)?;env.insert(*slot,id);
                },
                TStmt::Expr(value)=>{self.expr(b,value,env,0)?;},
                TStmt::Block(inner)=>self.loop_steps(b,inner,env,depth+1)?,
                _=>return Err(denied("unsupported loop body control transfer")),
            }
        }Ok(())
    }
    // Carry all definitely initialized incoming slots in numeric slot order.
    // Loop-only locals never escape a zero-trip loop. Backedge arguments
    // are read simultaneously by the independent SSA evaluator.
    fn body(&mut self,mut b:usize,body:&[TStmt],mut env:HashMap<u32,u32>,depth:usize)->R<()> {
        if depth>=128{return Err(denied("statement depth"));}
        for (i,stmt) in body.iter().enumerate(){
            self.tick()?;let last=i+1==body.len();
            match stmt {
                TStmt::Set(slot,value)=>{
                    if self.f.params.iter().chain(&self.f.locals).nth(*slot as usize)!=Some(&value.ty){return Err(denied("assignment type"));}
                    let id=self.expr(b,value,&env,0)?;env.insert(*slot,id);
                },
                TStmt::Expr(value)=>{self.expr(b,value,&env,0)?;},
                TStmt::Loop{cond:Some(cond),body:steps,update} if !last=>{
                    if cond.ty!=Type::Bool{return Err(denied("loop condition type"));}
                    self.loops+=1;
                    let mut slots=env.keys().copied().collect::<Vec<_>>();slots.sort_unstable();
                    let header=self.block()?;let work=self.block()?;let done=self.block()?;
                    let incoming=slots.iter().map(|slot|env[slot]).collect::<Vec<_>>();
                    self.jump(b,header,&incoming);
                    let mut carried=HashMap::new();
                    for slot in &slots{let t=self.slot_type(*slot)?;let id=self.parameter(header,t)?;carried.insert(*slot,id);}
                    let id=self.expr(header,cond,&carried,0)?;
                    self.blocks[header].term=Some(format!(r#"{{"op":"branch","condition":{id},"yes":{},"no":{}}}"#,edge(work),edge(done)));self.blocks[header].audit.term=Some(audit::Term::Branch(id,work,done));
                    let mut after=carried.clone();self.loop_steps(work,steps,&mut after,0)?;self.loop_steps(work,update,&mut after,0)?;
                    let back=slots.iter().map(|slot|after[slot]).collect::<Vec<_>>();
                    self.jump(work,header,&back);
                    b=done;env=carried;
                },
                TStmt::Return(Some(value)) if last&&value.ty==self.f.ret=>{
                    return self.return_value(b,value,&env,depth+1);
                },
                TStmt::If(arms,Some(other)) if last&&arms.len()==1=>{
                    let (cond,yes)=&arms[0];if cond.ty!=Type::Bool{return Err(denied("branch type"));}
                    let id=self.expr(b,cond,&env,0)?;let y=self.block()?;let n=self.block()?;
                    self.blocks[b].term=Some(format!(r#"{{"op":"branch","condition":{id},"yes":{},"no":{}}}"#,edge(y),edge(n)));self.blocks[b].audit.term=Some(audit::Term::Branch(id,y,n));
                    self.body(y,yes,env.clone(),depth+1)?;self.body(n,other,env,depth+1)?;return Ok(());
                },
                TStmt::Block(inner) if last=>return self.body(b,inner,env,depth+1),
                _=>return Err(denied("unsupported statement or nonterminal branch")),
            }
        }
        Err(denied("missing explicit terminal return"))
    }
}
fn emit_inner(p:&TProgram,source:&str,unit:&str,selected:Option<&str>,footprint:bool)->R<(String,Option<String>,Option<String>)>{
    if !fits_unit_receipt_budget(unit) {return Err(denied("receipt byte budget"));}
    if !valid_unit(unit)||p.heap||p.strings||!p.data.is_empty()||!p.globals.is_empty()||!p.imports.is_empty()||
        !p.actors.is_empty()||!p.generators.is_empty()||!p.tasks.is_empty()||p.task_main||p.guest_eh||p.raise_tag||p.catch_depth||
        p.funcs.is_empty()||p.funcs.len()>65{return Err(denied("outside closed scalar CFG profile"));}
    let main=p.funcs.get(p.main as usize).ok_or_else(||denied("missing entry"))?;
    if main.name!="main"||main.ret!=Type::Int||!main.params.is_empty(){return Err(denied("main signature"));}
    let mut seen=HashSet::new();
    for f in &p.funcs {
        if !name(&f.name)||!seen.insert(f.name.as_str())||f.params.len()>16||f.locals.len()>4096{return Err(denied("function identity or budget"));}
        ty(f.ret)?;for t in f.params.iter().chain(&f.locals){ty(*t)?;}
    }
    let mut functions=Vec::new();let mut fuel=16384;let mut report=None;let mut footprints=BTreeMap::new();
    for f in &p.funcs{
        let mut b=Builder{p,f,blocks:vec![],next:0,fuel:&mut fuel,calls:vec![],arithmetic:0,loops:0,returns:vec![]};let entry=b.block()?;let mut env=HashMap::new();
        for (i,t) in f.params.iter().enumerate(){let id=b.op(entry,*t,"Argument",format!(r#","integer":"{i}""#),if *t==Type::Int {audit::Op::IntArgument} else {audit::Op::Bool})?;env.insert(i as u32,id);}
        b.body(entry,&f.body,env,0)?;
        if selected==Some(f.name.as_str()) {
            let blocks=b.blocks.iter_mut().map(|block|std::mem::take(&mut block.audit)).collect::<Vec<_>>();
            report=Some(audit::render(&blocks));
        }
        let params=f.params.iter().map(|t|ty(*t).map(quote)).collect::<R<Vec<_>>>()?.join(",");
        if footprint { footprints.insert(f.name.clone(), Footprint {params:params.clone(),ret:ty(f.ret)?,calls:std::mem::take(&mut b.calls),arithmetic:b.arithmetic,loops:b.loops,returns:std::mem::take(&mut b.returns)}); }
        let blocks=b.blocks.into_iter().enumerate().map(|(i,block)|Ok(format!(r#"{{"id":"b{i}","params":[{}],"ops":[{}],"term":{}}}"#,block.params.join(","),block.ops.join(","),block.term.ok_or_else(||denied("unterminated block"))?))).collect::<R<Vec<_>>>()?.join(",");
        functions.push(format!(r#"{{"name":{},"ret":"{}","entry":"b0","params":[{params}],"blocks":[{blocks}]}}"#,quote(&f.name),ty(f.ret)?));
    }
    let out=format!(r#"{{"schema":"atto-index-scalar-cfg-v1","producer":"atto-source.rs","unit":{},"source_sha256":"{}","scope":"normal-flow-scalar-ssa","functions":[{}]}}"#,quote(unit),crate::sha256::hex_digest(source.as_bytes()),functions.join(","));
    if out.len()>RECEIPT_BYTE_LIMIT{return Err(denied("receipt byte budget"));}let effects=if footprint {Some(render_footprints(&footprints)?)}else{None};Ok((out,report,effects))
}

pub(crate) fn emit(p:&TProgram,source:&str,unit:&str)->R<String>{
    emit_inner(p,source,unit,None,false).map(|(cfg,_,_)|cfg)
}

/// A diagnostic, not an admission or check-elision API.
pub(crate) fn emit_audit(p:&TProgram,source:&str,unit:&str,selected:&str,guest:&[u8])->R<String>{
    if !name(selected) { return Err(denied("invalid selected callable")); }
    let (cfg,report,_)=emit_inner(p,source,unit,Some(selected),false)?;
    let report=report.ok_or_else(||denied("selected callable not found"))?;
    Ok(format!(r#"{{"schema":"atto-gradual-scalar-audit-v1","producer":"atto-source.rs","unit":{},"source_sha256":"{}","cfg_sha256":"{}","guest_sha256":"{}","callable":{},"policy":"audit_only","evidence":"model_only","analysis":{}}}"#,
        quote(unit),crate::sha256::hex_digest(source.as_bytes()),crate::sha256::hex_digest(cfg.as_bytes()),crate::sha256::hex_digest(guest),quote(selected),report))
}

/// Conservative comparison of two accepted closed scalar programs.
/// Equality of the compiler projection AND emitted Wasm bytes, not a general
/// equivalence proof. No edit, execution, or authorization.
pub fn compare_rewrite_v1(before: &str, after: &str, unit: &str, git: &str) -> R<(bool,String)> {
    if before == after || unit.len()>512 || !valid_unit(unit) ||
        !matches!(git.len(),40|64) || !git.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))
        || git.bytes().all(|b|b==b'0') {
        return Err(denied("invalid scalar rewrite comparison identity"));
    }
    crate::library::with_target_os(crate::library::TargetOs::Posix, || {
        let (old_guest,old_cfg)=crate::compile_with_scalar_cfg(before,unit)?;
        let (new_guest,new_cfg)=crate::compile_with_scalar_cfg(after,unit)?;
        let digest=crate::sha256::hex_digest;
        let old_source=digest(before.as_bytes());
        let new_source=digest(after.as_bytes());
        // Strip only the exact producer-owned envelope; retain the entire
        // ordered function/CFG projection. No token-based source inference.
        let prefix=|sha:&str|format!(r#"{{"schema":"atto-index-scalar-cfg-v1","producer":"atto-source.rs","unit":{},"source_sha256":"{}","scope":"normal-flow-scalar-ssa","functions":"#,quote(unit),sha);
        let old_body=old_cfg.strip_prefix(&prefix(&old_source)).ok_or_else(||denied("unexpected CFG envelope"))?;
        let new_body=new_cfg.strip_prefix(&prefix(&new_source)).ok_or_else(||denied("unexpected CFG envelope"))?;
        let cfg_equal=old_body==new_body;
        let guest_equal=old_guest==new_guest;
        let matched=cfg_equal&&guest_equal;
        Ok((matched,format!(r#"{{"schema":"atto-scalar-rewrite-comparison-v1","mode":"closed-browser-posix-v1","unit":{},"compiler":"atto-source.rs","compiler_version":{},"compiler_git_sha":{},"backend":"wasm","target":"wasm32-browser","before_source_sha256":"{old_source}","after_source_sha256":"{new_source}","before_cfg_sha256":"{}","after_cfg_sha256":"{}","before_guest_sha256":"{}","after_guest_sha256":"{}","cfg_equal":{cfg_equal},"guest_equal":{guest_equal},"state":"{}","compliance":"NOT_VERIFIED","can_apply_fixes":false,"can_skip_tests":false,"merge_eligible":false}}"#,
            quote(unit),quote(crate::COMPILER_VERSION),quote(git),digest(old_body.as_bytes()),digest(new_body.as_bytes()),
            digest(&old_guest),digest(&new_guest),if matched{"IDENTICAL_PROJECTION_AND_GUEST"}else{"DIFFERENT_PROJECTION_OR_GUEST"})))
    })
}


struct Footprint {
    params:String,ret:&'static str,calls:Vec<(usize,u32,String)>,arithmetic:usize,loops:usize,returns:Vec<usize>,
}

// Syntactic reachability of resolved typed calls, not path feasibility.
// At most 65 functions; each discovered name is expanded at most once.
fn render_footprints(rows:&BTreeMap<String,Footprint>)->R<String>{
    let mut records=Vec::new();
    for (name,f) in rows {
        let mut reached=BTreeSet::new();
        let mut pending=f.calls.iter().map(|(_,_,target)|target.as_str()).collect::<Vec<_>>();
        while let Some(target)=pending.pop(){
            if reached.insert(target){
                let callee=rows.get(target).ok_or_else(||denied("missing resolved callee"))?;
                pending.extend(callee.calls.iter().map(|(_,_,t)|t.as_str()));
            }
        }
        let transitive_arithmetic=f.arithmetic>0||reached.iter().any(|t|rows[*t].arithmetic>0);
        let transitive_loop=f.loops>0||reached.iter().any(|t|rows[*t].loops>0);
        let recursive=reached.contains(name.as_str());
        // A downstream cycle may not include the current callable; do not
        // infer termination from a false self-reachability flag.
        let mut calls=f.calls.clone();calls.sort_by_key(|(block,id,_)|(*block,*id));
        let sites=calls.iter().map(|(block,id,target)|format!(r#"{{"block":"b{block}","value":{id},"target":{}}}"#,quote(target))).collect::<Vec<_>>().join(",");
        let targets=reached.iter().map(|t|quote(t)).collect::<Vec<_>>().join(",");
        let mut returns=f.returns.clone();returns.sort_unstable();
        let returns=returns.iter().map(|b|format!(r#"{{"block":"b{b}","destination":{}}}"#,quote(name))).collect::<Vec<_>>().join(",");
        records.push(format!(r#"{{"name":{},"params":[{}],"ret":{},"calls":[{sites}],"reachable_callables":[{targets}],"checked_arithmetic_sites":{},"loop_sites":{},"transitive_checked_arithmetic":{transitive_arithmetic},"transitive_loop":{transitive_loop},"self_reachable":{recursive},"returns":[{returns}]}}"#,quote(name),f.params,quote(f.ret),f.arithmetic,f.loops));
    }
    let result=format!("[{}]",records.join(","));
    if result.len()>262144{return Err(denied("footprint byte budget"));}
    Ok(result)
}

pub(crate) fn emit_footprint(p:&TProgram,source:&str,unit:&str,guest:&[u8],git:&str)->R<String>{
    let (cfg,_,rows)=emit_inner(p,source,unit,None,true)?;
    Ok(format!(r#"{{"schema":"atto-scalar-call-footprint-v1","mode":"closed-browser-posix-v1","unit":{},"compiler":"atto-source.rs","compiler_version":{},"compiler_git_sha":{},"backend":"wasm","target":"wasm32-browser","source_sha256":"{}","cfg_sha256":"{}","guest_sha256":"{}","callables":{},"compliance":"NOT_VERIFIED","can_apply_fixes":false,"can_skip_tests":false,"merge_eligible":false}}"#,
        quote(unit),quote(crate::COMPILER_VERSION),quote(git),crate::sha256::hex_digest(source.as_bytes()),crate::sha256::hex_digest(cfg.as_bytes()),crate::sha256::hex_digest(guest),rows.ok_or_else(||denied("missing footprint"))?))
}
