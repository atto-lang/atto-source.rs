// Closed scalar profile. The two private markers cannot be source identifiers.
// Plans disappear before ordinary call checking and checked Wasm emission.
use super::*;
use crate::check::callable_ir::CallableSignature;
use std::collections::BTreeMap;
const HOLE:&str="$atto_slot";
const PREFIX:&str="$atto_virtual_";
fn err(pos:Pos)->Diagnostic{Diagnostic::new(pos,"E_VIRTUAL_CALL","invalid virtual invocation or unsupported callable shape")}
fn adjacent(a:&Token,b:&Token,width:u32)->bool{a.pos.line==b.pos.line&&a.pos.col+width==b.pos.col}
impl Parser {
    pub(super) fn virtual_root(&mut self,name:&str,group:bool)->R<Option<Expr>>{
        let i=self.i;
        let pos=self.pos();
        let spaced=self.word_at(1)==Some("do") && *self.peek_at(2)==Tok::Bang;
        let scoped=*self.peek_at(1)==Tok::ColonColon;
        let dot=*self.peek_at(1)==Tok::Dot;
        // Preserve declaration identity until the closed local alias pass.
        if name=="Fnc" && dot && self.word_at(2).is_some_and(library_name) {
            let op=self.word_at(2).unwrap().to_owned();
            let explicit=*self.peek_at(3)==Tok::ColonColon && self.word_at(4)==Some("ref");
            let end=if group {Tok::RParen} else {Tok::Semi};
            if explicit || *self.peek_at(3)==end {
                let t=&self.toks;
                if !adjacent(&t[i],&t[i+1],3) || !adjacent(&t[i+1],&t[i+2],1) ||
                    (explicit && (!adjacent(&t[i+2],&t[i+3],op.len() as u32) ||
                    !adjacent(&t[i+3],&t[i+4],2))) {return Err(err(pos))}
                self.i+=if explicit {5} else {3};
                if *self.peek()!=end {return Err(err(pos))}
                return Ok(Some(Expr{kind:ExprKind::Var(format!("$library_{op}")),pos}))
            }
        }
        // Ordinary dotted members can have the same names as intrinsics.
        if dot && *self.peek_at(3)==Tok::ColonColon && self.word_at(4)==Some("ref") &&
            !matches!(name,"pkg"|"imports") {
            let member=self.word_at(2).ok_or_else(||err(pos))?.to_owned();
            for (j,width) in [name.chars().count(),1,member.chars().count(),2].into_iter().enumerate(){
                if !adjacent(&self.toks[i+j],&self.toks[i+j+1],width as u32){return Err(err(pos))}
            }
            self.i+=5;
            if *self.peek()!=if group{Tok::RParen}else{Tok::Semi}{return Err(err(pos))}
            let root=Expr{kind:ExprKind::Var(name.into()),pos};
            let field=Expr{kind:ExprKind::Var(member),pos};
            let kind=ExprKind::MethodCall(Box::new(root),format!("{PREFIX}bound"),vec![field]);
            return Ok(Some(Expr{kind,pos}))
        }
        if !(scoped||spaced||dot){return Ok(None)}
        let mut op=if spaced||dot&&*self.peek_at(2)==Tok::Bang {"do".to_owned()}
            else if let Some(s)=self.word_at(2){s.to_owned()}else{return Ok(None)};
        if dot&&op=="do"&&*self.peek_at(3)==Tok::LParen{return Ok(None)}
        if !matches!(op.as_str(),"do"|"call"|"partial"|"curry"|"compose"|"and_then"|"arity"|"signature"|"ref")||
            dot&&op!="do"&&*self.peek_at(3)!=Tok::ColonColon{return Ok(None)}
        if scoped&&matches!(name,"pkg"|"imports"){return Ok(None)}
        let t=&self.toks;
        let attached=adjacent(&t[i],&t[i+1],name.chars().count() as u32);
        if attached==spaced||t[i+1].pos.line!=pos.line||!adjacent(&t[i+1],&t[i+2],if scoped||spaced{2}else{1}){return Err(err(pos))}
        let mut bang=spaced||dot&&*self.peek_at(2)==Tok::Bang;
        self.i+=3;
        let end=if group{Tok::RParen}else{Tok::Semi};
        // A standalone :: in a partial slot has no adjacent member name.
        // Keep namespace lookup above and real dotted method references separate.
        if scoped && *self.peek()==Tok::ColonColon && self.word_at(1).is_some() {
            if self.word_at(1)==Some("ref") {
                return Err(Diagnostic::new(self.pos(),"E_VIRTUAL_REFERENCE",
                    "an intrinsic cannot be referenced. Bind the completed callable instead"))
            }
            if matches!(op.as_str(),"ref"|"call"|"do") ||
                !matches!(self.word_at(1),Some("do"|"call")) {
                return Err(Diagnostic::new(self.pos(),"E_VIRTUAL_CHAIN",
                    "complete the operation before applying another intrinsic"))
            }
        }
        // Reference formation consumes no invocation marker or arguments.
        if op=="ref" {
            if !scoped || *self.peek()!=end {return Err(err(pos))}
            let root=Expr{kind:ExprKind::Var(name.into()),pos};
            let kind=ExprKind::MethodCall(Box::new(root),format!("{PREFIX}ref"),vec![]);
            return Ok(Some(Expr{kind,pos}))
        }
        let mut marker=op=="do";
        let mut via_call=false;
        if !marker&&*self.peek()==Tok::ColonColon&&matches!(self.word_at(1),Some("do"|"call")){
            if !adjacent(&self.toks[self.i-1],&self.toks[self.i],op.len() as u32)||
               !adjacent(&self.toks[self.i],&self.toks[self.i+1],2){return Err(err(pos))}
            via_call=self.word_at(1)==Some("call");
            self.i += 2; marker = !via_call;
        }
        if (via_call || marker) && *self.peek()==Tok::ColonColon && self.word_at(1).is_some() {
            return Err(Diagnostic::new(self.pos(),"E_VIRTUAL_CHAIN","invocation marker must be terminal"))
        }
        let mut width=if via_call{4}else if bang{1}else if marker{2}else{op.len() as u32};
        if !bang&&*self.peek()==Tok::Bang&&adjacent(&self.toks[self.i-1],&self.toks[self.i],width){
            self.advance();bang=true;width=1;
        }
        // A spaced group followed by another argument belongs to the first
        // operand. Preserve the existing parenthesized whole-list spelling.
        let grouped_operand = !marker && !bang && *self.peek() == Tok::LParen
            && !adjacent(&self.toks[self.i-1], self.toks.get(self.i).ok_or_else(||err(pos))?, width)
            && {
                let mut depth = 0usize;
                let mut grouped = false;
                for (n, token) in self.toks[self.i..].iter().enumerate() {
                    match token.tok {
                        Tok::LParen => depth += 1,
                        Tok::RParen => {
                            depth -= 1;
                            if depth == 0 {
                                grouped = *self.peek_at(n+1) == Tok::Comma;
                                break;
                            }
                        }
                        Tok::Semi | Tok::Eof => break,
                        _ => {}
                    }
                }
                grouped
            };
        let parens=!marker&&!bang&&!grouped_operand&&self.eat(&Tok::LParen);
        let invoke=matches!(op.as_str(),"do"|"call");
        let mut args=Vec::new();
        if (*self.peek()==end || invoke && *self.peek()==Tok::PipeGt) && !parens{
            if !bang{return Err(err(pos))}
        }else{
            if !parens&&(bang&&!marker||self.pos().line!=pos.line||
                self.pos().col<=self.toks[self.i-1].pos.col+width||*self.peek()==Tok::Bang){return Err(err(pos))}
            loop{
                if args.len()>=MAX_PARAMS||(!parens&&self.pos().line!=pos.line){return Err(err(self.pos()))}
                let at=self.pos();
                if (matches!(op.as_str(),"partial"|"curry")&&self.eat(&Tok::Dollar)) ||
                    (op=="partial"&&self.eat(&Tok::ColonColon)){
                    args.push(Expr{kind:ExprKind::Var(HOLE.into()),pos:at});
                }else{args.push(self.parse_bounded_expr(false,invoke && !parens)?);}
                if !self.eat(&Tok::Comma){break}
            }
            if parens{self.expect(Tok::RParen,"')'")?;}
        }
        let kind=if invoke{ExprKind::Call(name.into(),args)}
        else{op.insert_str(0,PREFIX);ExprKind::MethodCall(Box::new(Expr{kind:ExprKind::Var(name.into()),pos}),op,args)};
        let mut value=Expr{kind,pos};
        if invoke && *self.peek()==Tok::PipeGt {
            value=self.parse_forward_pipeline(value)?.0;
        }
        if *self.peek()!=end{return Err(err(self.pos()))}
        Ok(Some(value))
    }
}

// A stage names a scalar function or a method on a retained local. None marks an open input.
// Keep slots in declaration order even across multiple partial applications.
#[derive(Clone)]
struct Stage {
    receiver: Option<String>,
    target: String,
    slots: Vec<Option<Expr>>,
}
#[derive(Clone)]
struct Plan {
    signature: CallableSignature,
    stages: Vec<Stage>,
    curried: bool,
}
impl Plan {
    fn remaining(&self) -> usize {
        self.stages[0].slots.iter().filter(|x| x.is_none()).count()
    }
    fn arity(&self) -> usize {
        if self.curried { 1 } else { self.remaining() }
    }
    fn bind(&mut self, args: &[Expr], pos: Pos) -> R<()> {
        if self.stages.len()!=1 || self.remaining()!=args.len() { return Err(err(pos)) }
        for (slot,a) in self.stages[0].slots.iter_mut().filter(|x| x.is_none()).zip(args) {
            if var(a).ok()==Some(HOLE) { continue }
            *slot=Some(a.clone());
        }
        Ok(())
    }
    fn emit(self, mut args: Vec<Expr>, pos: Pos, steps: &mut Vec<Stmt>) -> R<Expr> {
        if self.curried || self.arity()!=args.len() {
            return Err(err(pos))
        }
        // Inputs were checked and snapshotted in source order by lower().
        // Keep compiler stack use independent of chain length. Each result
        // is evaluated exactly once and never escapes the owning function.
        let count = self.stages.len();
        for (index, stage) in self.stages.into_iter().enumerate() {
            let mut inputs=args.into_iter();
            let slots=stage.slots.into_iter().map(|x| x.or_else(||inputs.next()).ok_or_else(||err(pos)))
                .collect::<R<Vec<_>>>()?;
            if inputs.next().is_some() { return Err(err(pos)) }
            let kind=match stage.receiver {
                Some(name)=>ExprKind::MethodCall(Box::new(Expr{kind:ExprKind::Var(name),pos}),stage.target,slots),
                None=>ExprKind::Call(stage.target,slots)
            };
            let result = Expr { kind, pos };
            if index + 1 == count { return Ok(result); }
            // Keep short chains byte-identical to their direct nested calls.
            if (index + 1) % 4 != 0 {
                args = vec![result];
                continue;
            }
            let name = format!("$atto_stage_{index}");
            steps.push(Stmt::Bind {
                kind: BindKind::Val, name: name.clone(), ty: None, init: result, pos,
            });
            args = vec![Expr { kind: ExprKind::Var(name), pos }];
        }
        Err(err(pos))
    }
}
fn var(e:&Expr)->R<&str>{if let ExprKind::Var(s)=&e.kind{Ok(s)}else{Err(err(e.pos))}}
// Reordering a record must never reorder a trap. A signed literal is inert.
fn literal(e: &Expr) -> bool {
    scalar(e) || matches!(&e.kind,ExprKind::Unary(UnOp::Neg,x) if scalar(x))
}

// Literal captures have no mutable receiver, lifetime or evaluation effects.
fn literal_type(e: &Expr) -> R<Type> {
    match &e.kind {
        _ if literal(e) => Ok(Type::Int),
        ExprKind::Bool(_) => Ok(Type::Bool),
        ExprKind::Float(_) => Ok(Type::Float),
        ExprKind::Str(_) => Ok(Type::Str),
        _ => Err(err(e.pos)),
    }
}

// A copy environment exists only during lowering. Its names are in scope
// before any plan, and remain live through the single terminal expression.
type Copies = BTreeMap<String, Type>;
fn copy_type(ty: Type) -> bool {
    matches!(ty, Type::Int | Type::Bool | Type::Float)
}
fn operand_type(value: &Expr, signatures: &BTreeMap<String, Option<CallableSignature>>,
                copies: &Copies) -> R<Type> {
    match &value.kind {
        ExprKind::Var(name) => copies.get(name).copied().ok_or_else(||err(value.pos)),
        ExprKind::Call(name, _) => signatures.get(name).and_then(Option::as_ref)
            .map(|s|s.result).ok_or_else(||err(value.pos)),
        ExprKind::Binary(..) | ExprKind::Unary(..) => Ok(Type::Int),
        _ => literal_type(value),
    }
}

// Calls still go through ordinary effect, argument, and ownership checking.
// Never inline an effectful operand into a reusable stage or metadata query.
fn snapshot(
    value: &Expr, expected: Type, signatures: &BTreeMap<String, Option<CallableSignature>>,
    arities: &BTreeMap<String, Option<usize>>, copies: &Copies, steps: &mut Vec<Stmt>,
) -> R<Expr> {
    if let Ok(actual) = literal_type(value) {
        return if actual == expected { Ok(value.clone()) } else { Err(err(value.pos)) };
    }
    // An explicit transfer is a whole operand of a plan, never an
    // arbitrary subtree. Keep the ownership node on the generated binding:
    // the ordinary checker must see the move even for an unused plan.
    // Reuse reads the scalar snapshot, never the original owner.
    let actual = match &value.kind {
        ExprKind::Ownership(OwnershipOp::Copy | OwnershipOp::Take, false, source) => {
            let name = var(source)?;
            copies.get(name).copied().ok_or_else(||err(source.pos))?
        }
        _ => {
            if !safe_argument(value, arities, copies, 0) { return Err(err(value.pos)); }
            operand_type(value, signatures, copies)?
        }
    };
    if actual != expected { return Err(err(value.pos)); }
    let name = format!("$atto_capture_{}", steps.len());
    steps.push(Stmt::Bind {
        kind: BindKind::Val, name: name.clone(), ty: Some(expected),
        init: value.clone(), pos: value.pos,
    });
    Ok(Expr { kind: ExprKind::Var(name), pos: value.pos })
}

// Direct invocation through an erased alias can keep checked arithmetic in
// source order. Only proven scalar reads are admitted.
fn safe_argument(e:&Expr, sig:&BTreeMap<String,Option<usize>>, copies:&Copies, depth:u32)->bool {
    if depth>MAX_DEPTH { return false }
    let child=|x:&Expr|safe_argument(x,sig,copies,depth+1);
    match &e.kind {
        ExprKind::Binary(BinOp::Add|BinOp::Sub|BinOp::Mul,a,b)=>child(a)&&child(b),
        ExprKind::Unary(UnOp::Neg,x)=>child(x),
        ExprKind::Call(id,args)=>sig.get(id)==Some(&Some(args.len())) && args.iter().all(child),
        ExprKind::Var(name)=>copies.contains_key(name),
        _=>literal_type(e).is_ok(),
    }
}
fn scalar(e:&Expr)->bool{matches!(e.kind,ExprKind::Int(Some(n)) if n<=i64::MAX as u64)}
fn selection(e:&Expr)->Option<(&Expr,&str,&[Expr])>{
    if let ExprKind::MethodCall(r,m,a)=&e.kind{Some((r,m.strip_prefix(PREFIX)?,a))}else{None}
}
include!("fnc_names.rs");

// Resolve only local aliases of the unshadowed prelude. No runtime function
// object is required for this subset. All calls re-enter normal checked lowering.
fn normalize_library(body: &mut [Stmt], labels: &BTreeMap<String,Vec<String>>) -> R<()> {
    let mut aliases=BTreeMap::<String,String>::new();
    // An explicit local named Fnc always wins, including typed and mutable
    // bindings. Leave that entire body to ordinary receiver resolution.
    if body.iter().any(|s| matches!(s,Stmt::Bind{name,..} if name=="Fnc")) {
        return Ok(());
    }
    for stmt in body {
        let (binding,e)=match stmt {
            Stmt::Bind{kind:BindKind::Const,name,ty:None,init,..}=>(Some(name.clone()),init),
            Stmt::Return(Some(e),_)=>(None,e),
            _=>continue,
        };
        {
            let decl=var(e).ok().and_then(|s|s.strip_prefix("$library_").or_else(||aliases.get(s).map(String::as_str)));
            if let (Some(name),Some(op))=(binding.as_ref(),decl) {
                let op=op.to_owned();
                aliases.insert(name.clone(),op);
                e.kind=ExprKind::Var("$library_binding".into());
            } else {
                let call=match &e.kind {
                    ExprKind::Call(name,args)=>aliases.get(name).map(|op|(op.as_str(),args)),
                    ExprKind::MethodCall(base,op,args) if var(base).ok()==Some("Fnc")&&library_name(op)=>Some((op.as_str(),args)),
                    _=>None,
                };
                if let Some((op,args))=call {
                    let (first,rest)=args.split_first().ok_or_else(||err(e.pos))?;
                    let target=var(first)?;
                    e.kind=if op=="apply" {
                        let [Expr{kind:ExprKind::Call(marker,fields),..}]=rest else{return Err(err(e.pos))};
                        let values=if marker==APPLY_TUPLE_LITERAL_NAME {
                            fields.clone()
                        } else if marker==APPLY_RECORD_LITERAL_NAME {
                            let names=labels.get(target).ok_or_else(||err(e.pos))?;
                            let mut by_name=BTreeMap::new();
                            for pair in fields.chunks_exact(2) {
                                let ExprKind::Str(key)=&pair[0].kind else{return Err(err(e.pos))};
                                // Only inert literals can safely change evaluation order.
                                if literal_type(&pair[1]).is_err() || by_name.insert(key,&pair[1]).is_some(){return Err(err(e.pos))}
                            }
                            if fields.len()!=names.len()*2{return Err(err(e.pos))}
                            names.iter().map(|k|by_name.remove(k).cloned().ok_or_else(||err(e.pos))).collect::<R<Vec<_>>>()?
                        } else {return Err(err(e.pos))};
                        ExprKind::Call(target.into(),values)
                    } else if op=="call" {
                        ExprKind::Call(target.into(),rest.to_vec())
                    } else {
                        ExprKind::MethodCall(Box::new(first.clone()),format!("{PREFIX}{op}"),rest.to_vec())
                    };
                }
            }
        }
    }
    Ok(())
}
// This profile exposes declared effects only. Absence of an annotation is
// not evidence of purity. Never inspect bound values to build the descriptor.
fn metadata(op:&str,s:&CallableSignature,curried:bool)->ExprKind {
    if op=="arity" {return ExprKind::Int(Some(if curried {1} else {s.params.len() as u64}))}
    let inputs=s.params.iter().map(|ty|format!("value {}",ty.name())).collect::<Vec<_>>();
    let result=s.result.name();
    let text=if curried {
        inputs.iter().rev().fold(result.to_owned(),|tail,a|format!("fnc({a})->{tail}"))
    }else{format!("fnc({})->{result}",inputs.join(","))};
    ExprKind::Str(format!("{text};effects=undeclared"))
}
fn bound_plan(class:&ClassDecl,receiver:&str,member:&str,pos:Pos)->R<Plan>{
    let mut family=class.methods.iter().filter(|m|m.name==member);
    let m=family.next().ok_or_else(||err(pos))?;
    if family.next().is_some() || !m.public || m.is_static || m.override_member ||
        class.state_container || !class.bases.is_empty() || !class.implements.is_empty() ||
        m.ret==Type::Void || m.params.iter().any(|a|a.mutable || a.omittable ||
            a.none_default.is_some() || a.omission_default.is_some()) {return Err(err(pos))}
    let signature=CallableSignature::scalar(m.params.iter().map(|a|a.ty).collect(),m.ret,pos)?;
    let stage=Stage{receiver:Some(receiver.into()),target:member.into(),slots:vec![None;m.params.len()]};
    Ok(Plan{signature,stages:vec![stage],curried:false})
}
pub(super) fn lower(p:&mut Program)->R<()>{
    let mut signatures=BTreeMap::new();
    for f in &p.funcs {
        let eligible=!f.is_generator && !f.is_suspending && f.declared_effects.is_none()
            && f.ret!=Type::Void && f.params.iter().all(|a| !a.mutable && !a.omittable
                && a.none_default.is_none() && a.omission_default.is_none());
        let signature=if eligible {
            CallableSignature::scalar(f.params.iter().map(|a|a.ty).collect(),f.ret,f.pos).ok()
        } else {None};
        signatures.entry(f.name.clone()).and_modify(|v|*v=None).or_insert(signature);
    }
    let sig:BTreeMap<_,_>=signatures.iter()
        .map(|(k,s)|(k.clone(),s.as_ref().map(|v|v.params.len()))).collect();
    let prelude=!sig.contains_key("Fnc") && !p.classes.iter().any(|c|c.name=="Fnc") &&
        !p.actors.iter().any(|a|a.name=="Fnc") && !p.enums.iter().any(|e|e.name=="Fnc") && p.actor_interface.is_none();
    let labels=p.funcs.iter().filter(|f|sig[&f.name].is_some())
        .map(|f|(f.name.clone(),f.params.iter().map(|a|a.name.clone()).collect())).collect();
    for f in &mut p.funcs{
        if prelude && f.params.is_empty() && f.body.len()<=65 {
            normalize_library(&mut f.body,&labels)?;
        }
        if let [Stmt::Return(Some(e),_)]=f.body.as_mut_slice(){
            if let Some((r,op @ ("arity"|"signature"),args))=selection(e){
                let name=var(r)?;
                if !args.is_empty()||f.params.iter().any(|a|a.name==name){return Err(err(e.pos))}
                let signature=signatures.get(name).and_then(Option::as_ref).ok_or_else(||err(e.pos))?;
                e.kind=metadata(op,signature,false);
            }
        }
        // Retain initializers in source order. Stop at the first operation
        // so a later local cannot be read by an earlier capture.
        let prefix=f.body.iter().take_while(|b|matches!(b,
            Stmt::Bind{kind:BindKind::Val|BindKind::Const,init,..}
            if selection(init).is_none() && var(init).ok()!=Some("$library_binding"))).count();
        let Some(Stmt::Bind{init,..})=f.body.get(prefix) else{continue};
        if selection(init).is_none() && var(init).ok()!=Some("$library_binding"){continue}
        let pos=f.pos;
        if sig.get(&f.name)!=Some(&Some(f.params.len()))||f.body.len()>65{return Err(err(pos))}
        let mut plans=BTreeMap::<String,Plan>::new();
        let arity=|s:&str|sig.get(s).copied().flatten().ok_or_else(||err(pos));
        let Some((Stmt::Return(Some(result),_),bindings))=f.body.split_last() else{return Err(err(pos))};
        let mut seen=std::collections::BTreeSet::new();
        let mut receivers=BTreeMap::new();
        let mut copies = Copies::new();
        for param in &f.params {
            let name = &param.name;
            if !copy_type(param.ty) || !seen.insert(name) || sig.contains_key(name)
                || name=="_" || name=="Fnc" { return Err(err(param.pos)); }
            copies.insert(name.clone(), param.ty);
        }
        for b in &bindings[..prefix] {
            let Stmt::Bind{name,ty,init,..}=b else{return Err(err(pos))};
            if !seen.insert(name)||sig.contains_key(name)||name=="_"||name=="Fnc" {
                return Err(err(init.pos));
            }
            if let ExprKind::New(id,args)=&init.kind {
                if ty.is_some() || args.iter().any(|a|literal_type(a).is_err()) {return Err(err(pos))}
                let c=p.classes.iter().find(|c|c.name==*id).ok_or_else(||err(pos))?;
                receivers.insert(name.as_str(),c);
            } else {
                if !safe_argument(init,&sig,&copies,0) {return Err(err(init.pos))}
                let actual=operand_type(init,&signatures,&copies)?;
                if !copy_type(actual) || ty.is_some_and(|declared|declared!=actual) {
                    return Err(err(init.pos));
                }
                copies.insert(name.clone(),actual);
            }
        }
        let mut steps = Vec::new();
        let freeze = |args: &[Expr], params: &[Type], holes: bool, steps: &mut Vec<Stmt>| -> R<Vec<Expr>> {
            if args.len() != params.len() { return Err(err(pos)); }
            args.iter().zip(params).map(|(arg, ty)| {
                if holes && var(arg).ok()==Some(HOLE) { Ok(arg.clone()) }
                else { snapshot(arg, *ty, &signatures, &sig, &copies, steps) }
            }).collect()
        };
        for b in &bindings[prefix..]{
            let Stmt::Bind{kind:BindKind::Const,name,ty:None,init,..}=b else{return Err(err(pos))};
            if sig.contains_key(name)||!seen.insert(name)||name=="_"{return Err(err(init.pos))}
            if var(init).ok()==Some("$library_binding"){continue}
            let plan=if let Some((receiver,op,args))=selection(init){
                let target=var(receiver)?;
                let resolve=|s:&str| -> R<Plan> {
                    if let Some(plan)=plans.get(s) { return Ok(plan.clone()) }
                    let stage=Stage{receiver:None,target:s.into(),slots:vec![None;arity(s)?]};
                    let signature=signatures[s].clone().ok_or_else(||err(init.pos))?;
                    Ok(Plan{signature,stages:vec![stage],curried:false})
                };
                if let ("bound",[member])=(op,args) {
                    let class=receivers.get(target).ok_or_else(||err(init.pos))?;
                    plans.insert(name.clone(),bound_plan(class,target,var(member)?,init.pos)?);
                    continue
                }
                let mut left=resolve(target)?;
                match op {
                    "ref" if args.is_empty() => left,
                    "partial" if !left.curried => {
                        let args = freeze(args, &left.signature.params, true, &mut steps)?;
                        let slots = args.iter().zip(&left.signature.params).map(|(arg, ty)|
                            (var(arg).ok()!=Some(HOLE)).then_some(*ty)).collect::<Vec<_>>();
                        let reduced=left.signature.partial(&slots,init.pos).map_err(|_|err(init.pos))?;
                        left.bind(&args,init.pos)?;
                        debug_assert_eq!(left.remaining(),reduced.params.len());
                        left.signature=reduced;
                        left
                    }
                    "curry" if !left.curried && left.remaining()>=2 => {
                        if !args.is_empty() && (args.len()!=left.remaining() ||
                            args.iter().any(|a|var(a).ok()!=Some(HOLE))) {return Err(err(init.pos))}
                        left.curried=true;
                        left
                    }
                    "compose"|"and_then" if args.len()==1 => {
                        let mut right=resolve(var(&args[0])?)?;
                        if left.curried || right.curried || left.arity()!=1 || right.arity()!=1 ||
                            left.stages.len()+right.stages.len()>64 { return Err(err(init.pos)) }
                        if op=="compose" { std::mem::swap(&mut left,&mut right) }
                        left.signature=left.signature.and_then(&right.signature,init.pos)?;
                        left.stages.extend(right.stages);
                        left
                    }
                    _=>return Err(err(init.pos))
                }
            } else if let ExprKind::Call(prev,args)=&init.kind {
                let mut next=plans.get(prev).cloned().ok_or_else(||err(pos))?;
                if !next.curried || args.len()!=1 {return Err(err(init.pos))}
                let expected = *next.signature.params.first().ok_or_else(||err(init.pos))?;
                let value = snapshot(&args[0], expected, &signatures, &sig, &copies, &mut steps)?;
                next.signature.params.remove(0);
                let slot=next.stages[0].slots.iter_mut().find(|x|x.is_none()).ok_or_else(||err(pos))?;
                *slot=Some(value);
                next.curried=next.remaining()>1;
                next
            } else {return Err(err(init.pos))};
            plans.insert(name.clone(),plan);
        }
        let body=if let Some((r,op @ ("arity"|"signature"),[]))=selection(result) {
            let name=var(r)?;
            let kind=match plans.get(name){
                Some(plan)=>metadata(op,&plan.signature,plan.curried),
                None=>metadata(op,signatures.get(name).and_then(Option::as_ref).ok_or_else(||err(pos))?,false)
            };
            Expr{kind,pos:result.pos}
        } else if let ExprKind::Call(id,args)=&result.kind {
            if let Some(plan)=plans.remove(id) {
                let values = freeze(args, &plan.signature.params, false, &mut steps)?;
                plan.emit(values,result.pos,&mut steps)?
            }
            else if arity(id)?==args.len() && args.iter().all(|a|safe_argument(a,&sig,&copies,0)) { result.clone() }
            else { return Err(err(result.pos)) }
        } else {return Err(err(result.pos))};
        let at=result.pos;
        f.body.truncate(prefix);
        f.body.extend(steps);
        f.body.push(Stmt::Return(Some(body),at));
    }
    Ok(())
}
