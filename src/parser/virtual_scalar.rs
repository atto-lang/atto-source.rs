// Closed scalar profile. The two private markers cannot be source identifiers.
// Plans disappear before ordinary call checking and checked Wasm emission.
use super::*;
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
        if !(scoped||spaced||dot){return Ok(None)}
        let mut op=if spaced||dot&&*self.peek_at(2)==Tok::Bang {"do".to_owned()}
            else if let Some(s)=self.word_at(2){s.to_owned()}else{return Ok(None)};
        if dot&&op=="do"&&*self.peek_at(3)==Tok::LParen{return Ok(None)}
        if !matches!(op.as_str(),"do"|"call"|"partial"|"curry"|"compose"|"and_then"|"arity")||
            dot&&op!="do"&&*self.peek_at(3)!=Tok::ColonColon{return Ok(None)}
        if scoped&&matches!(name,"pkg"|"imports"){return Ok(None)}
        let t=&self.toks;
        let attached=adjacent(&t[i],&t[i+1],name.chars().count() as u32);
        if attached==spaced||t[i+1].pos.line!=pos.line||!adjacent(&t[i+1],&t[i+2],if scoped||spaced{2}else{1}){return Err(err(pos))}
        let mut bang=spaced||dot&&*self.peek_at(2)==Tok::Bang;
        self.i+=3;
        let mut marker=op=="do";
        if !marker&&*self.peek()==Tok::ColonColon&&self.word_at(1)==Some("do"){
            if !adjacent(&self.toks[self.i-1],&self.toks[self.i],op.len() as u32)||
               !adjacent(&self.toks[self.i],&self.toks[self.i+1],2){return Err(err(pos))}
            self.i+=2;marker=true;
        }
        let mut width=if bang{1}else if marker{2}else{op.len() as u32};
        if !bang&&*self.peek()==Tok::Bang&&adjacent(&self.toks[self.i-1],&self.toks[self.i],width){
            self.advance();bang=true;width=1;
        }
        let end=if group{Tok::RParen}else{Tok::Semi};
        let parens=!marker&&!bang&&self.eat(&Tok::LParen);
        let mut args=Vec::new();
        if *self.peek()==end&&!parens{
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
                }else{args.push(self.parse_expr()?);}
                if !self.eat(&Tok::Comma){break}
            }
            if parens{self.expect(Tok::RParen,"')'")?;}
            if *self.peek()!=end{return Err(err(self.pos()))}
        }
        let kind=if matches!(op.as_str(),"do"|"call"){ExprKind::Call(name.into(),args)}
        else{op.insert_str(0,PREFIX);ExprKind::MethodCall(Box::new(Expr{kind:ExprKind::Var(name.into()),pos}),op,args)};
        Ok(Some(Expr{kind,pos}))
    }
}

#[derive(Clone)]
enum Plan { Slots(String,Vec<Option<Expr>>), Curry(String,usize,Vec<Expr>), Chain(Vec<String>) }
fn var(e:&Expr)->R<&str>{if let ExprKind::Var(s)=&e.kind{Ok(s)}else{Err(err(e.pos))}}
fn scalar(e:&Expr)->bool{matches!(e.kind,ExprKind::Int(Some(n)) if n<=i64::MAX as u64)}
fn selection(e:&Expr)->Option<(&Expr,&str,&[Expr])>{
    if let ExprKind::MethodCall(r,m,a)=&e.kind{Some((r,m.strip_prefix(PREFIX)?,a))}else{None}
}
pub(super) fn lower(p:&mut Program)->R<()>{
    let mut sig=BTreeMap::new();
    for f in &p.funcs{
        let ok=!f.is_generator&&!f.is_suspending&&f.declared_effects.is_none()&&f.ret==Type::Int&&
            f.params.iter().all(|a|a.ty==Type::Int&&!a.mutable&&!a.omittable&&a.none_default.is_none()&&a.omission_default.is_none());
        sig.entry(f.name.clone()).and_modify(|n|*n=None).or_insert(ok.then_some(f.params.len()));
    }
    for f in &mut p.funcs{
        if let [Stmt::Return(Some(e),_)]=f.body.as_mut_slice(){
            if let Some((r,"arity",args))=selection(e){
                let name=var(r)?;
                if !args.is_empty()||f.params.iter().any(|a|a.name==name){return Err(err(e.pos))}
                let n=sig.get(name).copied().flatten().ok_or_else(||err(e.pos))?;
                e.kind=ExprKind::Int(Some(n as u64));
            }
        }
        let Some(Stmt::Bind{init,..})=f.body.first() else{continue};
        if selection(init).is_none(){continue}
        let pos=f.pos;
        if sig.get(&f.name)!=Some(&Some(0))||f.body.len()>65{return Err(err(pos))}
        let mut plans=BTreeMap::<String,Plan>::new();
        let arity=|s:&str|sig.get(s).copied().flatten().ok_or_else(||err(pos));
        let Some((Stmt::Return(Some(result),_),bindings))=f.body.split_last() else{return Err(err(pos))};
        for b in bindings{
            let Stmt::Bind{kind:BindKind::Const,name,ty:None,init,..}=b else{return Err(err(pos))};
            if sig.contains_key(name)||plans.contains_key(name)||name=="_"{return Err(err(init.pos))}
            let plan=if let Some((receiver,op,args))=selection(init){
                let target=var(receiver)?;
                match op{
                    "partial"|"curry"=>{
                        let n=arity(target)?;
                        let mut slots=vec![];
                        for a in args{
                            slots.push(if var(a).ok()==Some(HOLE){None}else if scalar(a){Some(a.clone())}else{return Err(err(a.pos))});
                        }
                        let holes=slots.iter().filter(|s|s.is_none()).count();
                        if n<2{return Err(err(init.pos))}
                        if op=="partial"&&slots.len()==n&&holes>0&&holes<n{Plan::Slots(target.into(),slots)}
                        else if op=="curry"&&(slots.is_empty()||holes==n&&slots.len()==n){Plan::Curry(target.into(),n,vec![])}
                        else{return Err(err(init.pos))}
                    }
                    "compose"|"and_then" if args.len()==1=>{
                        let stages=|s:&str|->R<Vec<String>>{
                            if let Some(Plan::Chain(c))=plans.get(s){return Ok(c.clone())}
                            if arity(s)?!=1{return Err(err(pos))}
                            Ok(vec![s.to_owned()])
                        };
                        let mut a=stages(target)?;
                        let mut b=stages(var(&args[0])?)?;
                        if a.len()+b.len()>64{return Err(err(pos))}
                        if op=="compose"{std::mem::swap(&mut a,&mut b)}
                        a.extend(b);Plan::Chain(a)
                    }
                    _=>return Err(err(init.pos))
                }
            }else if let ExprKind::Call(prev,args)=&init.kind{
                let Some(Plan::Curry(target,n,values))=plans.get(prev) else{return Err(err(pos))};
                if args.len()!=1||!scalar(&args[0])||values.len()+1>=*n{return Err(err(pos))}
                let mut next=values.clone();next.push(args[0].clone());Plan::Curry(target.clone(),*n,next)
            }else{return Err(err(init.pos))};
            plans.insert(name.clone(),plan);
        }
        let ExprKind::Call(id,args)=&result.kind else{return Err(err(pos))};
        if !args.iter().all(scalar){return Err(err(pos))}
        let call=|s:String,a:Vec<Expr>|Expr{kind:ExprKind::Call(s,a),pos:result.pos};
        let body=match plans.remove(id){
            Some(Plan::Slots(s,slots)) if args.len()==slots.iter().filter(|x|x.is_none()).count()=>{
                let mut values=args.iter();
                let ordered=slots.into_iter().map(|x|x.or_else(||values.next().cloned()).ok_or_else(||err(pos))).collect::<R<Vec<_>>>()?;
                call(s,ordered)
            }
            Some(Plan::Curry(s,n,mut v)) if args.len()==1&&v.len()+1==n=>{v.extend_from_slice(args);call(s,v)}
            Some(Plan::Chain(c)) if args.len()==1=>c.into_iter().fold(args[0].clone(),|x,s|call(s,vec![x])),
            _=>return Err(err(pos))
        };
        f.body=vec![Stmt::Return(Some(body),result.pos)];
    }
    Ok(())
}
