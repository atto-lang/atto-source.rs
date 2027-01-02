//! A tightly bounded source-to-Wasm List<int> match profile.
//! Actual List elements live in guest linear memory; matching uses checked
//! typed CollectionLoad, If and Return IR, NOT a host interpreter or a
//! compile-time synthesized numeric result. General List/Array, runtime
//! fragment objects and arbitrary guards remain E_UNSUPPORTED.

use crate::ast::{BinOp, Type};
use crate::check::{TExpr, TFunc, TProgram, TStmt, TE};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};
use std::collections::BTreeSet;

const MAX_VALUES: usize = 32;
const MAX_FIXED: usize = 16;
type R<T> = Result<T, Diagnostic>;

fn err(pos: Pos, code: &'static str, message: &'static str) -> Diagnostic {
    Diagnostic::new(pos, code, message)
}
fn unsupported(pos: Pos) -> Diagnostic {
    err(pos, "E_UNSUPPORTED", "List<int> guest profile cannot lower this construct")
}
struct Cursor<'a> { tokens: &'a [Token], at: usize }
impl<'a> Cursor<'a> {
    fn new(tokens: &'a [Token]) -> Self { Self { tokens, at: 0 } }
    fn pos(&self) -> Pos {
        self.tokens.get(self.at).map_or(Pos::default(), |t| t.pos)
    }
    fn peek(&self) -> &Tok { &self.tokens[self.at.min(self.tokens.len()-1)].tok }
    fn eat(&mut self, tok: Tok) -> bool {
        if *self.peek() != tok { return false; }
        if tok != Tok::Eof { self.at += 1; }
        true
    }
    fn word(&mut self, expected: &str) -> bool {
        match self.peek() {
            Tok::Ident(name) if name == expected => { self.at += 1; true }
            _ => false
        }
    }
    fn expect(&mut self, tok: Tok) -> R<()> {
        if self.eat(tok) { Ok(()) } else { Err(unsupported(self.pos())) }
    }
    fn expect_word(&mut self, text: &str) -> R<()> {
        if self.word(text) { Ok(()) } else { Err(unsupported(self.pos())) }
    }
    fn ident(&mut self) -> R<String> {
        match self.peek().clone() {
            Tok::Ident(name) if name != "_" => {
                if crate::parser::is_reserved(&name) {
                    return Err(err(self.pos(), "E_RESERVED", "reserved identifier in List pattern profile"));
                }
                self.at += 1;
                Ok(name)
            }
            _ => Err(unsupported(self.pos()))
        }
    }
    fn i64_literal(&mut self) -> R<i64> {
        let pos = self.pos();
        let negative = self.eat(Tok::Minus);
        match self.peek().clone() {
            Tok::Int(Some(value)) if value <= i64::MAX as u64 => {
                self.at += 1;
                if negative { Ok(-(value as i64)) } else { Ok(value as i64) }
            }
            Tok::Int(None) if negative => {
                self.at += 1;
                Ok(i64::MIN)
            }
            _ => Err(err(pos,"E_INTEGER_RANGE","invalid signed i64 literal"))
        }
    }
}
#[derive(Clone,Copy,Debug)]
enum Scalar { Int(i64), Bool(bool) }
impl Scalar {
    fn ty(self)->Type { match self { Self::Int(_)=>Type::Int,Self::Bool(_)=>Type::Bool } }
    fn expr(self)->TE { match self { Self::Int(v)=>num(v),Self::Bool(v)=>truth(v) } }
}
#[derive(Clone,Debug)]
enum Fixed { Any, Literal(i64), Capture(String), Typed(Type), BoolLiteral(bool), BoolCapture(String) }
impl Fixed {
    fn capture(&self)->Option<(&str,Type)> {
        match self {
            Self::Capture(name)=>Some((name,Type::Int)),
            Self::BoolCapture(name)=>Some((name,Type::Bool)),
            _=>None,
        }
    }
    fn required_type(&self)->Option<Type> {
        match self {
            Self::Any=>None,
            Self::Literal(_) | Self::Capture(_)=>Some(Type::Int),
            Self::BoolLiteral(_) | Self::BoolCapture(_)=>Some(Type::Bool),
            Self::Typed(ty)=>Some(*ty),
        }
    }
}
fn scalar_literal(p:&mut Cursor<'_>,tuple:bool)->R<Scalar> {
    if tuple && p.word("true") { return Ok(Scalar::Bool(true)); }
    if tuple && p.word("false") { return Ok(Scalar::Bool(false)); }
    Ok(Scalar::Int(p.i64_literal()?))
}
fn pattern_type(p:&mut Cursor<'_>,tuple:bool)->R<Type> {
    if p.word("int") {return Ok(Type::Int);}
    if tuple && p.word("bool") {return Ok(Type::Bool);}
    Err(unsupported(p.pos()))
}
fn type_atom(ty:Type,tuple:bool)->Fixed {
    if tuple {Fixed::Typed(ty)} else {Fixed::Any}
}
#[derive(Clone,Debug)]
enum Term { Capture(String), Literal(i64) }
#[derive(Clone)]
struct Arm {
    leading: bool, trailing: bool, items: Vec<Fixed>,
    sequence: Vec<Option<Fixed>>,
    terms: Vec<Term>, guard: Option<(String,BinOp,Scalar)>, fallback: i64,
}
type Sequence = Vec<Option<Fixed>>;
fn match_pattern(p: &mut Cursor<'_>, tuple: bool) -> R<(bool,bool,Vec<Fixed>,Sequence)> {
    p.expect_word(if tuple { "Tuple" } else { "List" })?;
    p.expect(Tok::Dot)?;
    p.expect_word("of")?;
    p.expect(Tok::LParen)?;
    let mut seq: Vec<Option<Fixed>> = Vec::new();
    let mut source_items = 0usize;
    if !p.eat(Tok::RParen) {
        loop {
            source_items += 1;
            if source_items > MAX_FIXED + 2 || seq.len() >= MAX_FIXED + 2 {
                return Err(err(p.pos(),"E_PATTERN_BUDGET","too many pattern items"));
            }
            let token = if p.eat(Tok::Ellipsis) {
                if p.eat(Tok::LParen) {
                    // Expand only closed scalar atoms; zero counts still
                    // validate the complete atom. The ordinary fixed-width
                    // lowering remains responsible for anchoring and loads.
                    let mut segments = 0usize;
                    loop {
                        segments += 1;
                        if segments > MAX_FIXED {
                            return Err(err(p.pos(),"E_PATTERN_BUDGET","too many counted segments"));
                        }
                        let count = match p.peek().clone() {
                            Tok::Int(Some(value)) if value <= MAX_FIXED as u64 => {
                                p.at += 1;
                                value as usize
                            }
                            Tok::Int(_) => return Err(err(p.pos(),"E_PATTERN_BUDGET","count exceeds fixed atom budget")),
                            _ => return Err(err(p.pos(),"E_PATTERN_SOURCE","expected nonnegative repeat count")),
                        };
                        p.expect_word("of")?;
                        let atom = if p.word("_") {
                            Fixed::Any
                        } else if p.word("int") {
                            type_atom(Type::Int,tuple)
                        } else if tuple && p.word("bool") {
                            Fixed::Typed(Type::Bool)
                        } else if p.word("is") {
                            type_atom(pattern_type(p,tuple)?,tuple)
                        } else if tuple && p.word("true") {
                            Fixed::BoolLiteral(true)
                        } else if tuple && p.word("false") {
                            Fixed::BoolLiteral(false)
                        } else if matches!(p.peek(), Tok::Int(_) | Tok::Minus) {
                            Fixed::Literal(p.i64_literal()?)
                        } else {
                            return Err(unsupported(p.pos()));
                        };
                        if p.word("as") {
                            return Err(err(p.pos(),"E_PATTERN_BINDING","repetition cannot capture a name"));
                        }
                        let fixed_count = seq.iter().filter(|item| item.is_some()).count();
                        if count > MAX_FIXED.saturating_sub(fixed_count) {
                            return Err(err(p.pos(),"E_PATTERN_BUDGET","expanded repeat exceeds fixed atom budget"));
                        }
                        for _ in 0..count { seq.push(Some(atom.clone())); }
                        if p.eat(Tok::RParen) { break; }
                        p.expect(Tok::Comma)?;
                    }
                    if p.eat(Tok::RParen) { break; }
                    p.expect(Tok::Comma)?;
                    if p.peek() == &Tok::RParen {
                        return Err(err(p.pos(),"E_PATTERN_SOURCE","trailing pattern comma"));
                    }
                    continue;
                }
                None
            } else if p.word("_") {
                Some(Fixed::Any)
            } else if p.word("is") {
                let ty=pattern_type(p,tuple)?;
                if p.word("as") {
                    p.expect_word("val")?;
                    let name=p.ident()?;
                    Some(if ty==Type::Bool {Fixed::BoolCapture(name)} else {Fixed::Capture(name)})
                } else { Some(type_atom(ty,tuple)) }
            } else if tuple && p.word("true") {
                Some(Fixed::BoolLiteral(true))
            } else if tuple && p.word("false") {
                Some(Fixed::BoolLiteral(false))
            } else if matches!(p.peek(),Tok::Int(_) | Tok::Minus) {
                Some(Fixed::Literal(p.i64_literal()?))
            } else { return Err(unsupported(p.pos())); };
            seq.push(token);
            if p.eat(Tok::RParen) { break; }
            p.expect(Tok::Comma)?;
            if p.peek() == &Tok::RParen {
                return Err(err(p.pos(),"E_PATTERN_SOURCE","trailing pattern comma"));
            }
        }
    }
    if tuple && seq.iter().any(Option::is_none) {
        return Err(err(p.pos(),"E_PATTERN_SOURCE","Tuple.of requires exact arity; unbounded rest forbidden"));
    }
    let leading = seq.first().is_some_and(Option::is_none);
    // A lone rest spans the entire input, including an empty List.
    // It is both an unanchored prefix and an unanchored suffix.
    let trailing = seq.last().is_some_and(Option::is_none);
    // Adjacent rest operators cannot define a unique decomposition.
    // Reject them with the specification's syntax diagnostic, not a
    // misleading "feature not implemented" marker.
    if seq.windows(2).any(|pair| pair[0].is_none() && pair[1].is_none()) {
        return Err(err(p.pos(), "E_PATTERN_SOURCE", "adjacent sequence rests"));
    }
    if seq.len() > MAX_FIXED + 2 {
        return Err(err(p.pos(), "E_PATTERN_BUDGET", "expanded sequence exceeds item budget"));
    }
    let items: Vec<Fixed> = seq.iter().flatten().cloned().collect();
    if items.len() > MAX_FIXED {
        return Err(err(p.pos(), "E_PATTERN_BUDGET", "too many fixed sequence atoms"));
    }
    let mut names = BTreeSet::new();
    for item in &items {
        if let Some((name,_)) = item.capture() {
            if !names.insert(name) {
                return Err(err(p.pos(),"E_PATTERN_BINDING","duplicate pattern capture"));
            }
        }
    }
    Ok((leading,trailing,items,seq))
}
fn terms(p: &mut Cursor<'_>, allowed: &BTreeSet<String>) -> R<Vec<Term>> {
    let mut result = Vec::new();
    loop {
        if result.len() == MAX_FIXED {
            return Err(err(p.pos(),"E_PATTERN_BUDGET","too many result operands"));
        }
        match p.peek().clone() {
            Tok::Ident(name) if allowed.contains(&name) => {
                p.at += 1; result.push(Term::Capture(name));
            }
            Tok::Ident(_) => {
                return Err(err(p.pos(),"E_PATTERN_BINDING","unbound arm variable"));
            }
            Tok::Int(_) | Tok::Minus => result.push(Term::Literal(p.i64_literal()?)),
            _ => return Err(unsupported(p.pos())),
        }
        if !p.eat(Tok::Plus) { break; }
    }
    Ok(result)
}
fn parse(p: &mut Cursor<'_>, tuple: bool) -> R<(Vec<Scalar>,Arm)> {
    p.word("pub");
    p.expect_word("fnc")?;
    p.expect_word("main")?;
    p.expect(Tok::LParen)?;
    p.expect(Tok::RParen)?;
    if !p.eat(Tok::Colon) { p.expect(Tok::Arrow)?; }
    p.expect_word("int")?;
    p.expect(Tok::LBrace)?;
    p.expect_word("val")?;
    let name = p.ident()?;
    p.expect(Tok::Colon)?;
    let declared_types = if tuple {
        p.expect_word("Tuple")?;
        p.expect(Tok::Lt)?;
        let mut types=Vec::new();
        if !p.eat(Tok::Gt) {
            loop {
                types.push(pattern_type(p,true)?);
                if types.len() > MAX_FIXED {
                    return Err(err(p.pos(),"E_PATTERN_BUDGET","tuple arity exceeds restricted profile"));
                }
                if p.eat(Tok::Gt) { break; }
                p.expect(Tok::Comma)?;
            }
        }
        Some(types)
    } else {
        p.expect_word("List")?;
        p.expect(Tok::Lt)?;
        p.expect_word("int")?;
        p.expect(Tok::Gt)?;
        None
    };
    p.expect(Tok::Assign)?;
    if !tuple {
        p.expect_word("List")?;
        p.expect(Tok::Dot)?;
        p.expect_word("of")?;
    }
    p.expect(Tok::LParen)?;
    let mut values=Vec::new();
    let mut tuple_comma = false;
    if !p.eat(Tok::RParen) {
        loop {
            if values.len() >= MAX_VALUES {
                return Err(err(p.pos(),"E_PATTERN_BUDGET","too many List elements"));
            }
            values.push(scalar_literal(p,tuple)?);
            if p.eat(Tok::RParen) { break; }
            p.expect(Tok::Comma)?;
            tuple_comma = true;
            if p.peek() == &Tok::RParen {
                if tuple { p.expect(Tok::RParen)?; break; }
                return Err(err(p.pos(),"E_PATTERN_SOURCE","trailing constructor comma"));
            }
        }
    }
    if let Some(types) = declared_types {
        if types.len() != values.len() || (types.len() == 1 && !tuple_comma) {
            return Err(err(p.pos(),"E_PATTERN_SOURCE","tuple constructor must match declared arity and singleton comma"));
        }
        if types.iter().zip(&values).any(|(ty,value)|*ty!=value.ty()) {
            return Err(err(p.pos(),"E_TYPE","tuple literal element does not match its declared type"));
        }
    }
    p.expect(Tok::Semi)?;
    p.expect_word("return")?;
    p.expect_word("match")?;
    p.expect(Tok::Lt)?;
    p.expect_word("int")?;
    p.expect(Tok::Gt)?;
    p.expect_word(&name)?;
    p.expect_word("over")?;
    p.expect_word("on")?;
    let (leading,trailing,items,sequence) = match_pattern(p,tuple)?;
    let capture_types:std::collections::BTreeMap<String,Type>=items.iter()
        .filter_map(|item|item.capture().map(|(name,ty)|(name.to_owned(),ty))).collect();
    let names:BTreeSet<String>=capture_types.keys().cloned().collect();
    let guard=if p.word("when") {
        let variable=p.ident()?;
        if !names.contains(&variable) {
            return Err(err(p.pos(),"E_PATTERN_BINDING","guard capture not bound"));
        }
        let op=if tuple && p.word("eq") {BinOp::Eq}
        else if tuple && p.word("neq") {BinOp::Ne}
        else {
            let op=match p.peek() {
                Tok::Gt => BinOp::Gt, Tok::Ge => BinOp::Ge,
                Tok::Lt => BinOp::Lt, Tok::Le => BinOp::Le,
                Tok::EqEq => BinOp::Eq, Tok::NotEq => BinOp::Ne,
                _ => return Err(unsupported(p.pos()))
            };
            p.at+=1;
            op
        };
        let value=scalar_literal(p,tuple)?;
        let ty=capture_types[&variable];
        if ty!=value.ty() || (ty==Type::Bool && !matches!(op,BinOp::Eq|BinOp::Ne)) {
            return Err(err(p.pos(),"E_TYPE","guard requires matching scalar types and Boolean equality"));
        }
        Some((variable,op,value))
    } else {None};
    p.expect(Tok::Arrow)?;
    let terms=terms(p,&names)?;
    for term in &terms {
        if let Term::Capture(name)=term {
            if capture_types[name]!=Type::Int {
                return Err(err(p.pos(),"E_TYPE","int result cannot consume a Boolean capture"));
            }
        }
    }
    p.expect(Tok::Comma)?;
    p.expect_word("on")?;
    p.expect_word("_")?;
    p.expect(Tok::Arrow)?;
    // A named capture belongs to the preceding arm's lexical scope.
    // It is never visible in the independent wildcard fallback arm.
    if let Tok::Ident(candidate) = p.peek() {
        if names.contains(candidate) {
            return Err(err(p.pos(), "E_PATTERN_BINDING", "capture escapes its match arm"));
        }
        return Err(unsupported(p.pos()));
    }
    let fallback=p.i64_literal()?;
    p.expect_word("end")?;
    p.expect(Tok::Semi)?;
    p.expect(Tok::RBrace)?;
    p.expect(Tok::Eof)?;
    Ok((values,Arm {leading,trailing,items,sequence,terms,guard,fallback}))
}
fn num(v: i64) -> TE { TE {e:TExpr::I64(v),ty:Type::Int} }
fn truth(v:bool) -> TE { TE {e:TExpr::Bool(v),ty:Type::Bool} }
fn owner() -> TE { TE {e:TExpr::Local(0),ty:Type::Array(0)} }
fn cell(i: usize) -> TE {
    TE {e:TExpr::CollectionLoad {
        array:Box::new(owner()),offset:((i+1)*8) as u32
    },ty:Type::Int}
}
fn binary(op:BinOp,left:TE,right:TE,ty:Type)->TE{
    TE{e:TExpr::Bin(op,Box::new(left),Box::new(right)),ty}
}
fn captured(term:&Term, items:&[Fixed],start:usize)->TE{
    match term{
        Term::Literal(v)=>num(*v),
        Term::Capture(name)=>{
            let index=items.iter().position(|a|
                matches!(a,Fixed::Capture(other) if other==name))
                .expect("parser validates every capture");
            cell(start+index)
        }
    }
}

fn local(slot:u32,ty:Type)->TE { TE{e:TExpr::Local(slot),ty} }
fn scratch(locals:&mut Vec<Type>,ty:Type)->u32 {
    let slot=locals.len() as u32;
    locals.push(ty);
    slot
}
/// Build a guest-executed suffix-feasibility table and reconstruct exactly
/// one witness. Subject length and pattern width are statically bounded,
/// but literal comparisons read the owned guest List at runtime.
/// No compile-time evaluation of the subject values or host matcher.
fn interior_dp(n:usize,arm:&Arm,body:&mut Vec<TStmt>,locals:&mut Vec<Type>)->R<()> {
    let m=arm.sequence.len();
    let width=n+1;
    let cells=(m+1)*width;
    // One bool per suffix state, plus cursor/found and at most MAX_FIXED
    // capture slots. Check against the ordinary compiler local bound.
    if locals.len()+cells+2+MAX_FIXED>crate::check::MAX_LOCALS {
        return Err(err(Pos::default(),"E_PATTERN_BUDGET","matcher local budget exceeded"));
    }
    let base=locals.len() as u32;
    locals.resize(locals.len()+cells,Type::Bool);
    let slot=|i:usize,j:usize|base+(i*width+j) as u32;
    let dp=|i:usize,j:usize|local(slot(i,j),Type::Bool);
    for j in 0..=n {
        body.push(TStmt::Set(slot(m,j),truth(j==n)));
    }
    for i in (0..m).rev() {
        for j in (0..=n).rev() {
            let feasible=match &arm.sequence[i] {
                None if j<n=>binary(BinOp::Or,dp(i+1,j),dp(i,j+1),Type::Bool),
                None=>dp(i+1,j),
                Some(_) if j==n=>truth(false),
                Some(Fixed::Literal(value))=>binary(BinOp::And,
                    binary(BinOp::Eq,cell(j),num(*value),Type::Bool),
                    dp(i+1,j+1),Type::Bool),
                Some(_)=>dp(i+1,j+1),
            };
            body.push(TStmt::Set(slot(i,j),feasible));
        }
    }
    let cursor=scratch(locals,Type::Int);
    let found=scratch(locals,Type::Bool);
    let mut captures=std::collections::BTreeMap::new();
    let mut selected=vec![TStmt::Set(cursor,num(0))];
    for (i,atom) in arm.sequence.iter().enumerate() {
        match atom {
            None=>{
                selected.push(TStmt::Set(found,truth(false)));
                // Scan left-to-right; only the first feasible suffix at
                // or after the current cursor is admitted. A later match
                // cannot overwrite the chosen index.
                for j in 0..=n {
                    let not_found=TE{e:TExpr::Not(Box::new(local(found,Type::Bool))),ty:Type::Bool};
                    let after=binary(BinOp::Le,local(cursor,Type::Int),num(j as i64),Type::Bool);
                    let feasible=binary(BinOp::And,after,dp(i+1,j),Type::Bool);
                    let condition=binary(BinOp::And,not_found,feasible,Type::Bool);
                    selected.push(TStmt::If(vec![(condition,vec![
                        TStmt::Set(cursor,num(j as i64)),TStmt::Set(found,truth(true))
                    ])],None));
                }
            },
            Some(fixed)=>{
                if let Fixed::Capture(name)=fixed {
                    let capture=scratch(locals,Type::Int);
                    captures.insert(name.clone(),capture);
                    // Every emitted load has a static in-bounds offset.
                    // Only the selected cursor branch reads its value.
                    for j in 0..n {
                        let condition=binary(BinOp::Eq,local(cursor,Type::Int),num(j as i64),Type::Bool);
                        selected.push(TStmt::If(vec![(condition,vec![TStmt::Set(capture,cell(j))])],None));
                    }
                }
                selected.push(TStmt::Set(cursor,binary(BinOp::Add,local(cursor,Type::Int),num(1),Type::Int)));
            }
        }
    }
    let load_term=|term:&Term|match term {
        Term::Literal(value)=>num(*value),
        Term::Capture(name)=>local(captures[name],Type::Int),
    };
    let mut sum=None;
    for term in &arm.terms {
        let value=load_term(term);
        sum=Some(match sum {
            Some(previous)=>binary(BinOp::Add,previous,value,Type::Int),
            None=>value,
        });
    }
    let success=vec![TStmt::Return(Some(sum.unwrap_or_else(||num(0))))];
    let default=||vec![TStmt::Return(Some(num(arm.fallback)))];
    if let Some((name,op,value))=&arm.guard {
        let condition=binary(*op,local(captures[name],Type::Int),value.expr(),Type::Bool);
        selected.push(TStmt::If(vec![(condition,success)],Some(default())));
    } else {
        selected.extend(success);
    }
    body.push(TStmt::If(vec![(dp(0,0),selected)],Some(default())));
    Ok(())
}


 // Exact-width scalar tuple values need no collection heap. The checked
 // declaration determines each local's Wasm type; never reinterpret bool as
 // int or manufacture a typed read of a statically mismatching subject.
fn build_tuple(values:&[Scalar],arm:&Arm)->R<TProgram> {
    let locals=values.iter().map(|v|v.ty()).collect::<Vec<_>>();
    let mut body=values.iter().enumerate().map(|(i,v)|TStmt::Set(i as u32,v.expr())).collect::<Vec<_>>();
    let fallback=||vec![TStmt::Return(Some(num(arm.fallback)))];
    let compatible=arm.items.len()==values.len() && arm.items.iter().zip(values)
        .all(|(atom,value)|atom.required_type().is_none_or(|ty|ty==value.ty()));
    if compatible {
        let mut matched=truth(true);
        let mut captures=std::collections::BTreeMap::new();
        for (i,atom) in arm.items.iter().enumerate() {
            let ty=locals[i];
            if let Some((name,_))=atom.capture() { captures.insert(name,i as u32); }
            let literal=match atom {
                Fixed::Literal(v)=>Some(num(*v)),
                Fixed::BoolLiteral(v)=>Some(truth(*v)),
                _=>None,
            };
            if let Some(value)=literal {
                matched=binary(BinOp::And,matched,binary(BinOp::Eq,local(i as u32,ty),value,Type::Bool),Type::Bool);
            }
        }
        let read=|name:&str| {
            let slot=captures[name];
            local(slot,locals[slot as usize])
        };
        let mut sum=None;
        for term in &arm.terms {
            let value=match term {Term::Literal(v)=>num(*v),Term::Capture(name)=>read(name)};
            sum=Some(match sum {Some(previous)=>binary(BinOp::Add,previous,value,Type::Int),None=>value});
        }
        let success=vec![TStmt::Return(Some(sum.unwrap_or_else(||num(0))))];
        let selected=if let Some((name,op,value))=&arm.guard {
            vec![TStmt::If(vec![(binary(*op,read(name),value.expr(),Type::Bool),success)],Some(fallback()))]
        } else { success };
        body.push(TStmt::If(vec![(matched,selected)],Some(fallback())));
    } else {
        body.extend(fallback());
    }
    Ok(TProgram {
        funcs:vec![TFunc{name:"main".into(),params:vec![],ret:Type::Int,locals,body}],
        generators:vec![],tasks:vec![],task_main:false,main:0,imports:vec![],data:vec![],
        heap:false,globals:vec![], state_records: Default::default(),actors:vec![],strings:false,guest_eh:false,raise_tag:false,catch_depth:false, arith_errors:None
    })
}

fn build(values:&[i64],arm:&Arm)->R<TProgram>{
    let n=values.len();
    let mut body=vec![TStmt::Set(0,TE{
        e:TExpr::CollectionAlloc(((n+1)*8) as u32),ty:Type::Array(0)
    })];
    body.push(TStmt::CollectionStore {array:owner(),offset:0,value:num(n as i64)});
    for (i,v) in values.iter().enumerate(){
        body.push(TStmt::CollectionStore{
            array:owner(),offset:((i+1)*8) as u32,value:num(*v)
        });
    }
    let mut locals=vec![Type::Array(0)];
    let interior=arm.sequence.iter().enumerate().any(|(i,atom)|
        i>0 && i+1<arm.sequence.len() && atom.is_none());
    if interior {
        interior_dp(n,arm,&mut body,&mut locals)?;
    } else {
    let m=arm.items.len();
    let mut starts=Vec::new();
    if m<=n {
        if m==0 && arm.leading && arm.trailing {
            // One unbound rest has one semantic witness, independent
            // of subject length. Enumerating n+1 equivalent positions
            // wastes code and rejects valid 32-element Lists.
            starts.push(0);
        } else {
            for start in 0..=n-m {
                if !arm.leading && start!=0 {continue;}
                if !arm.trailing && start+m!=n {continue;}
                starts.push(start);
            }
        }
    }
    if starts.len()>MAX_VALUES{
        return Err(err(Pos::default(),"E_PATTERN_BUDGET","matcher branch budget exceeded"));
    }
    let default=||vec![TStmt::Return(Some(num(arm.fallback)))];
    let mut next=default();
    // Reverse construction means first matching start always wins.
    // Once a witness is selected a failed guard exits to default,
    // never searches a later decomposition.
    for start in starts.into_iter().rev(){
        let mut matched=truth(true);
        for (offset,item) in arm.items.iter().enumerate(){
            if let Fixed::Literal(value)=item {
                let check=binary(BinOp::Eq,cell(start+offset),num(*value),Type::Bool);
                matched=binary(BinOp::And,matched,check,Type::Bool);
            }
        }
        let mut sum:Option<TE>=None;
        for term in &arm.terms{
            let value=captured(term,&arm.items,start);
            sum=Some(match sum{
                Some(previous)=>binary(BinOp::Add,previous,value,Type::Int),
                None=>value
            });
        }
        let success=vec![TStmt::Return(Some(sum.unwrap_or_else(||num(0))))];
        let selected=if let Some((name,op,value))=&arm.guard{
            let condition=binary(*op,captured(&Term::Capture(name.clone()),
                &arm.items,start),value.expr(),Type::Bool);
            vec![TStmt::If(vec![(condition,success)],Some(default()))]
        } else {success};
        next=vec![TStmt::If(vec![(matched,selected)],Some(next))];
    }
    body.extend(next);
    }
    Ok(TProgram {
        funcs:vec![TFunc{name:"main".into(),params:vec![],ret:Type::Int,
            locals,body}],
        generators:vec![],tasks:vec![],task_main:false,main:0,imports:vec![],data:vec![],
        heap:true,globals:vec![], state_records: Default::default(),actors:vec![],
        strings:false,guest_eh:false,raise_tag:false,catch_depth:false, arith_errors:None
    })
}
/// Admit only an explicitly typed List<int> owned local, with the List.of
/// constructor. The pre-existing scalar compiler and array layout guest
/// profiles stay independent and unchanged.
pub fn try_lower(tokens:&[Token])->R<Option<TProgram>>{
    let typed=tokens.windows(4).any(|v|matches!(
        (&v[0].tok,&v[1].tok,&v[2].tok,&v[3].tok),
        (Tok::Ident(a),Tok::Lt,Tok::Ident(b),Tok::Gt)
        if a=="List" && b=="int"));
    let ctor=tokens.windows(3).any(|v|matches!(
        (&v[0].tok,&v[1].tok,&v[2].tok),
        (Tok::Ident(a),Tok::Dot,Tok::Ident(b))
        if a=="List" && b=="of"));
    // Narrow dispatch: require an actual on Tuple.of arm as well as
    // an explicit tuple type. Ordinary tuple construction/destructuring
    // remains on the existing independent compiler path.
    let tuple_pattern=tokens.windows(4).any(|v|matches!(
        (&v[0].tok,&v[1].tok,&v[2].tok,&v[3].tok),
        (Tok::Ident(on),Tok::Ident(ty),Tok::Dot,Tok::Ident(of))
        if on=="on" && ty=="Tuple" && of=="of"));
    let tuple_type=tokens.windows(2).any(|v|matches!(
        (&v[0].tok,&v[1].tok),
        (Tok::Ident(ty),Tok::Lt) if ty=="Tuple"));
    let tuple=tuple_type && tuple_pattern;
    if !tuple && (!typed||!ctor) {return Ok(None);}
    let (values,arm)=parse(&mut Cursor::new(tokens),tuple)?;
    if tuple {return build_tuple(&values,&arm).map(Some);}
    let ints=values.into_iter().map(|v|match v {
        Scalar::Int(n)=>Ok(n),
        Scalar::Bool(_)=>Err(unsupported(Pos::default())),
    }).collect::<R<Vec<_>>>()?;
    build(&ints,&arm).map(Some)
}
