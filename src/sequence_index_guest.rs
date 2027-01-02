//! Bounded, nonescaping scalar sequence guest profile.
//! Complete closed-source admission; no host interpretation, aggregate
//! escape, alias, dynamic length, or general collection ABI. Cells are
//! scalarized into independent Wasm locals. Index operands remain signed
//! i64 and are checked at runtime before dispatch.
use crate::ast::{BinOp, Type};
use crate::check::{Import, TE, TExpr, TFunc, TProgram, TStmt};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};
use crate::sequence_index_plan::checked_slot;

type R<T> = Result<T, Diagnostic>;
const MAX_CELLS: usize = 16;
const MAX_OPS: usize = 32;
// Profile-local code. Cross-backend canonical IndexError identity is pending.
pub const INDEX_PANIC: i32 = 10;

fn denial(pos: Pos) -> Diagnostic {
    Diagnostic::new(pos, "E_UNSUPPORTED", "bounded scalar sequence guest: unsupported source shape")
}
struct Cursor<'a> { tokens: &'a [Token], at: usize }
impl Cursor<'_> {
    fn pos(&self) -> Pos { self.tokens.get(self.at).map_or(Pos::default(), |t| t.pos) }
    fn peek(&self) -> &Tok { &self.tokens[self.at.min(self.tokens.len()-1)].tok }
    fn eat(&mut self, tok: Tok) -> bool {
        if *self.peek() != tok { return false; }
        if tok != Tok::Eof { self.at += 1; }
        true
    }
    fn expect(&mut self, tok: Tok) -> R<()> {
        if self.eat(tok) { Ok(()) } else { Err(denial(self.pos())) }
    }
    fn word(&mut self, word: &str) -> bool {
        if matches!(self.peek(), Tok::Ident(s) if s == word) {
            self.at += 1; true
        } else { false }
    }
    fn need(&mut self, word: &str) -> R<()> {
        if self.word(word) { Ok(()) } else { Err(denial(self.pos())) }
    }
    fn name(&mut self) -> R<String> {
        match self.peek().clone() {
            Tok::Ident(name) if !crate::parser::is_reserved(&name)
                && !matches!(name.as_str(), "main"|"int"|"Array"|"Tuple"|"tuple"|"stdio"|"_")
                && !name.starts_with("__") => {
                self.at += 1; Ok(name)
            }
            _ => Err(denial(self.pos()))
        }
    }
    fn integer(&mut self) -> R<i64> {
        let pos = self.pos();
        let neg = self.eat(Tok::Minus);
        match self.peek().clone() {
            Tok::Int(Some(v)) if v <= i64::MAX as u64 => {
                self.at += 1;
                Ok(if neg { -(v as i64) } else { v as i64 })
            }
            Tok::Int(None) if neg => { self.at += 1; Ok(i64::MIN) }
            _ => Err(Diagnostic::new(pos, "E_INTEGER_RANGE", "expected signed i64 literal")),
        }
    }
    fn cell(&mut self, boolean_cells: bool) -> R<i64> {
        if !boolean_cells { return self.integer(); }
        if self.word("false") { Ok(0) } else if self.word("true") { Ok(1) } else { Err(denial(self.pos())) }
    }
    fn result(&mut self, ty: &str) -> R<()> {
        if !self.eat(Tok::Colon) { self.expect(Tok::Arrow)?; }
        self.need(ty)
    }
    fn index(&mut self, index_name: &str) -> R<Index> {
        self.expect(Tok::LBracket)?;
        let i = if self.word(index_name) { Index::Local } else { Index::Literal(self.integer()?) };
        self.expect(Tok::RBracket)?;
        Ok(i)
    }
}
#[derive(Clone,Copy)]
enum Index { Local, Literal(i64) }
enum Op { Read(Index), Write(Index,i64), Sort { descending: bool } }
struct Closed {
    selector: String, selected: i64, cells: Vec<i64>, ops: Vec<Op>, boolean_cells: bool
}
fn parse(p: &mut Cursor<'_>) -> R<Closed> {
    // An ordinary private zero-argument selector; source main calls it once.
    p.need("fnc")?;
    let selector_pos = p.pos();
    let selector = p.name()?;
    if crate::check::reserved_top_level_function_name(&selector) {
        return Err(Diagnostic::new(selector_pos, "E_DUPLICATE",
            format!("'{selector}' is a builtin and cannot be redefined")));
    }
    p.expect(Tok::LParen)?; p.expect(Tok::RParen)?; p.result("int")?;
    p.expect(Tok::LBrace)?; p.need("return")?;
    let selected = p.integer()?;
    p.expect(Tok::Semi)?; p.expect(Tok::RBrace)?;
    p.need("pub")?; p.need("fnc")?; p.need("main")?;
    p.expect(Tok::LParen)?; p.expect(Tok::RParen)?; p.result("void")?;
    p.expect(Tok::LBrace)?;
    let mut boolean_cells=false;
    let array = if p.word("val") {
        p.need("Array")?; p.expect(Tok::Lt)?; boolean_cells=p.word("bool");
        if !boolean_cells { p.need("int")?; } p.expect(Tok::Gt)?;
        true
    } else { p.need("const")?; false };
    let root = p.name()?;
    if root == selector { return Err(denial(p.pos())); }
    p.expect(Tok::Assign)?;
    let close = if array { p.expect(Tok::LBracket)?; Tok::RBracket }
        else { p.need("tuple")?; p.expect(Tok::LParen)?; Tok::RParen };
    let mut cells = Vec::new();
    loop {
        if cells.len() == MAX_CELLS { return Err(denial(p.pos())); }
        cells.push(p.cell(boolean_cells)?);
        if p.eat(close.clone()) { break; }
        p.expect(Tok::Comma)?;
    }
    p.expect(Tok::Semi)?;
    p.need("val")?; p.need("int")?;
    let index = p.name()?;
    if index == root || index == selector { return Err(denial(p.pos())); }
    p.expect(Tok::Assign)?; p.need(&selector)?;
    p.expect(Tok::LParen)?; p.expect(Tok::RParen)?; p.expect(Tok::Semi)?;
    let namespace=if boolean_cells { "Boolean" } else { "Integer" };
    let mut ops = Vec::new();
    while !p.word("return") {
        if ops.len() == MAX_OPS { return Err(denial(p.pos())); }
        if p.word("stdio") {
            p.expect(Tok::Dot)?; p.need("println")?;
            p.expect(Tok::LParen)?; p.need(&root)?;
            let i = p.index(&index)?;
            p.expect(Tok::RParen)?; p.expect(Tok::Semi)?;
            ops.push(Op::Read(i));
        } else if array && selector != namespace && root != namespace && index != namespace && p.word(namespace) {
            p.expect(Tok::Dot)?; p.need("sort")?; p.expect(Tok::LParen)?; p.need(&root)?;
            p.expect(Tok::RParen)?; p.expect(Tok::Semi)?; ops.push(Op::Sort{descending:false});
        } else if array && p.word(&root) {
            if p.eat(Tok::Dot) {
                let descending=if p.word("sort") {false} else if p.word("sort_desc") {true} else {return Err(denial(p.pos()));};
                p.expect(Tok::LParen)?; p.expect(Tok::RParen)?; p.expect(Tok::Semi)?;
                ops.push(Op::Sort{descending});
            } else {
                let i=p.index(&index)?; p.expect(Tok::Assign)?; let v=p.cell(boolean_cells)?;
                p.expect(Tok::Semi)?; ops.push(Op::Write(i,v));
            }
        } else { return Err(denial(p.pos())); }
    }
    p.expect(Tok::Semi)?; p.expect(Tok::RBrace)?; p.expect(Tok::Eof)?;
    if ops.is_empty() { return Err(denial(p.pos())); }
    Ok(Closed{selector,selected,cells,ops,boolean_cells})
}
fn num(v:i64)->TE { TE{e:TExpr::I64(v),ty:Type::Int} }
fn local(i:u32)->TE { TE{e:TExpr::Local(i),ty:Type::Int} }
fn eq(a:TE,b:TE)->TE { TE{e:TExpr::Bin(BinOp::Eq,Box::new(a),Box::new(b)),ty:Type::Bool} }
fn checked(index:Index,n:usize,selector_slot:u32)->TE {
    let raw=match index { Index::Local=>local(selector_slot), Index::Literal(v)=>num(v) };
    TE{e:TExpr::RefinementCheck(Box::new(raw),0,n as i64-1,INDEX_PANIC),ty:Type::Int}
}
fn print(value:TE)->TStmt {
    TStmt::Expr(TE{e:TExpr::Print{value:Box::new(value),newline:true},ty:Type::Void})
}
// Profile-local logical scalar-local budget, NOT a native machine-stack bound.
// Includes the selector parameter and checked-index scratch. Closed parser
// excludes escaping aliases, suspension and arbitrary calls; those shapes
// must go through a different compiler profile with its own lifetime proof.
const LOGICAL_FRAME_BYTES: u64 = (MAX_CELLS as u64 + 2) * 8;
fn admit_scalar_frame(n: usize, budget: u64) -> R<usize> {
    use crate::collection_storage_placement::{
        plan_strict, Facts, Lifetime, StrictFacts, StrictKind, StrictPlacement,
    };
    let rejected = || Diagnostic::new(Pos::default(), "E_SEQUENCE_PLACEMENT",
        "bounded scalar sequence exceeds its logical local budget");
    if checked_slot(0,n).is_err() { return Err(denial(Pos::default())); }
    let len = u64::try_from(n).map_err(|_| rejected())?;
    let remaining = budget.checked_sub(16).ok_or_else(rejected)?;
    let plan = plan_strict(StrictFacts {
        kind: StrictKind::Inline,
        facts: Facts { static_len: Some(len), len, lifetime: Lifetime::Frame,
            ownership_proved: true, identity_observable: false,
            stack_remaining: remaining, heap_remaining: 0 },
        provided_inline: None, region_proved: false, allocation_allowed: false,
    }).map_err(|_| rejected())?;
    match plan {
        StrictPlacement::Frame { bytes } if bytes == len * 8 => Ok(n),
        _ => Err(rejected()),
    }
}
fn build(c:Closed)->R<TProgram> {
    let n=admit_scalar_frame(c.cells.len(), LOGICAL_FRAME_BYTES)?;
    let selector_slot=0;
    let scratch=n as u32+1;
    let boolean_cells=c.boolean_cells;
    let cell_ty=if boolean_cells {Type::Bool} else {Type::Int};
    let cell=|v:i64| if boolean_cells {TE{e:TExpr::Bool(v!=0),ty:Type::Bool}} else {num(v)};
    let cell_local=|i:u32| TE{e:TExpr::Local(i),ty:cell_ty};
    let mut body:Vec<TStmt>=c.cells.iter().enumerate()
        .map(|(i,v)|TStmt::Set(i as u32+1,cell(*v))).collect();
    let mut prints=false;
    for op in c.ops {
        let (index,write)=match op {
            Op::Read(i)=>{prints=true;(i,None)},
            Op::Write(i,v)=>(i,Some(v)),
            Op::Sort{descending}=>{
                for pass in 1..n { for j in 0..n-pass {
                    let l=j as u32+1; let r=l+1;
                    let (cond,actions)=if boolean_cells {
                        // A strict Boolean inversion uniquely determines both output values.
                        // No Boolean scratch or mixed-type local is needed.
                        let a=eq(cell_local(l),cell(if descending {0}else{1}));
                        let b=eq(cell_local(r),cell(if descending {1}else{0}));
                        (TE{e:TExpr::Bin(BinOp::And,Box::new(a),Box::new(b)),ty:Type::Bool},
                         vec![TStmt::Set(l,cell(if descending {1}else{0})),TStmt::Set(r,cell(if descending {0}else{1}))])
                    } else {
                        (TE{e:TExpr::Bin(if descending {BinOp::Lt}else{BinOp::Gt},Box::new(local(l)),Box::new(local(r))),ty:Type::Bool},
                         vec![TStmt::Set(scratch,local(l)),TStmt::Set(l,local(r)),TStmt::Set(r,local(scratch))])
                    };
                    body.push(TStmt::If(vec![(cond,actions)],None));
                }}
                continue;
            }
        };
        // Check once, before any observable output or write. Do not narrow
        // the original i64, and never select an unguarded default cell.
        body.push(TStmt::Set(scratch,checked(index,n,selector_slot)));
        let arms=(0..n).map(|i|{
            let action=match write {
                Some(v)=>TStmt::Set(i as u32+1,cell(v)),
                None=>print(cell_local(i as u32+1)),
            };
            (eq(local(scratch),num(i as i64)),vec![action])
        }).collect();
        body.push(TStmt::If(arms,Some(vec![TStmt::Unreachable])));
    }
    body.push(TStmt::Return(None));
    Ok(TProgram{
        funcs:vec![
            TFunc{name:c.selector,params:vec![],ret:Type::Int,locals:vec![],
                body:vec![TStmt::Return(Some(num(c.selected)))]},
            TFunc{name:"main".into(),params:vec![],ret:Type::Void,locals:vec![],
                body:vec![TStmt::Expr(TE{e:TExpr::Call(2,vec![TE{e:TExpr::Call(0,vec![]),ty:Type::Int}]),ty:Type::Void}),TStmt::Return(None)]},
            TFunc{name:"__atto_sequence_run".into(),params:vec![Type::Int],ret:Type::Void,locals:{let mut l=vec![cell_ty;n];l.push(Type::Int);l},body}
        ],
        generators:vec![],tasks:vec![],task_main:false,main:1,
        imports:if prints{vec![if boolean_cells {Import::PrintBool}else{Import::PrintI64},Import::PrintNewline]}else{vec![]},
        data:vec![],heap:false,globals:vec![], state_records: Default::default(),actors:vec![],
        strings:false,guest_eh:false,raise_tag:false,catch_depth:false, arith_errors:None
    })
}

// First empty-owned-array profile. The entire file is a closed two-function
// scalar program, so length is determined by the ordered source operations.
// No field storage, aliases, escaping identity, growth allocation or calls
// are implied. Reserve all 16 scalar cells before any guest side effect.
fn empty_array_candidate(t: &[Token]) -> bool {
    // Only the explicit empty-constructor spelling; preserve existing
    // literal, recovery and unrelated collection profiles.
    t.windows(16).any(|w| matches!(
        (&w[0].tok,&w[1].tok,&w[2].tok,&w[3].tok,&w[4].tok,&w[5].tok,&w[6].tok,&w[7].tok,
         &w[8].tok,&w[9].tok,&w[10].tok,&w[11].tok,&w[12].tok,&w[13].tok,&w[14].tok,&w[15].tok),
        (Tok::Ident(a),Tok::Ident(b),Tok::Ident(c),Tok::Lt,Tok::Ident(d),Tok::Gt,Tok::Ident(_),Tok::Assign,
         Tok::Ident(e),Tok::Ident(f),Tok::Lt,Tok::Ident(_),Tok::Gt,Tok::LParen,Tok::RParen,Tok::Semi)
        if a=="let" && b=="mut" && c=="Array" && d=="int" && e=="new" && f=="Array"))
    && matches!(t.first().map(|x| &x.tok),Some(Tok::Ident(w)) if w=="fnc")
}
fn parse_empty_array(p: &mut Cursor<'_>) -> R<TProgram> {
    p.need("fnc")?;
    let selector = p.name()?;
    if crate::check::reserved_top_level_function_name(&selector) { return Err(denial(p.pos())); }
    p.expect(Tok::LParen)?; p.expect(Tok::RParen)?; p.result("int")?;
    p.expect(Tok::LBrace)?; p.need("return")?;
    let selected = p.integer()?;
    p.expect(Tok::Semi)?; p.expect(Tok::RBrace)?;
    p.need("pub")?; p.need("fnc")?; p.need("main")?;
    p.expect(Tok::LParen)?; p.expect(Tok::RParen)?; p.result("void")?;
    p.expect(Tok::LBrace)?;
    p.need("let")?; p.need("mut")?; p.need("Array")?;
    p.expect(Tok::Lt)?; p.need("int")?; p.expect(Tok::Gt)?;
    let root = p.name()?;
    if root == selector { return Err(denial(p.pos())); }
    p.expect(Tok::Assign)?; p.need("new")?; p.need("Array")?;
    p.expect(Tok::Lt)?; p.need("int")?; p.expect(Tok::Gt)?;
    p.expect(Tok::LParen)?; p.expect(Tok::RParen)?; p.expect(Tok::Semi)?;
    p.need("val")?; p.need("int")?;
    let index_name = p.name()?;
    if index_name == root || index_name == selector { return Err(denial(p.pos())); }
    p.expect(Tok::Assign)?; p.need(&selector)?;
    p.expect(Tok::LParen)?; p.expect(Tok::RParen)?; p.expect(Tok::Semi)?;
    // This source grammar has no control-flow or aliases, so a compile-time
    // live-prefix count describes every reached operation (unless a prior
    // operation traps). The runtime index is still checked in original i64.
    let mut n = 0usize;
    let mut operations = 0usize;
    let mut prints = false;
    let scratch = MAX_CELLS as u32+1;
    let mut body = Vec::new();
    while !p.word("return") {
        if operations == MAX_OPS { return Err(denial(p.pos())); }
        operations += 1;
        if p.word("stdio") {
            p.expect(Tok::Dot)?; p.need("println")?; p.expect(Tok::LParen)?;
            p.need(&root)?; p.expect(Tok::Dot)?;
            if p.word("size") {
                body.push(print(num(n as i64)));
            } else {
                p.need("get")?; p.expect(Tok::LParen)?;
                let index = if p.word(&index_name) { Index::Local } else { Index::Literal(p.integer()?) };
                p.expect(Tok::RParen)?;
                body.push(TStmt::Set(scratch,checked(index,n,0)));
                let arms=(0..n).map(|i|(eq(local(scratch),num(i as i64)),vec![print(local(i as u32+1))])).collect::<Vec<_>>();
                if arms.is_empty() { body.push(TStmt::Unreachable); }
                else { body.push(TStmt::If(arms,Some(vec![TStmt::Unreachable]))); }
            }
            p.expect(Tok::RParen)?; p.expect(Tok::Semi)?;
            prints = true;
        } else if p.word(&root) {
            p.expect(Tok::Dot)?;
            if p.word("add") {
                p.expect(Tok::LParen)?;
                let value=p.integer()?;
                p.expect(Tok::RParen)?; p.expect(Tok::Semi)?;
                if n==MAX_CELLS {
                    return Err(Diagnostic::new(p.pos(),"E_SEQUENCE_PLACEMENT",
                        "empty owned scalar Array exceeds its 16-cell closed profile"));
                }
                body.push(TStmt::Set(n as u32+1,num(value)));
                n+=1;
            } else {
                p.need("set")?; p.expect(Tok::LParen)?;
                let index = if p.word(&index_name) { Index::Local } else { Index::Literal(p.integer()?) };
                p.expect(Tok::Comma)?; let value=p.integer()?;
                p.expect(Tok::RParen)?; p.expect(Tok::Semi)?;
                body.push(TStmt::Set(scratch,checked(index,n,0)));
                let arms=(0..n).map(|i|(eq(local(scratch),num(i as i64)),vec![TStmt::Set(i as u32+1,num(value))])).collect::<Vec<_>>();
                if arms.is_empty() { body.push(TStmt::Unreachable); }
                else { body.push(TStmt::If(arms,Some(vec![TStmt::Unreachable]))); }
            }
        } else { return Err(denial(p.pos())); }
    }
    p.expect(Tok::Semi)?; p.expect(Tok::RBrace)?; p.expect(Tok::Eof)?;
    if operations == 0 { return Err(denial(p.pos())); }
    body.push(TStmt::Return(None));
    let mut result=build(Closed{selector,selected,cells:vec![0;MAX_CELLS],ops:vec![],boolean_cells:false})?;
    result.funcs[2].body=body;
    result.imports=if prints {vec![Import::PrintI64,Import::PrintNewline]} else {vec![]};
    Ok(result)
}

pub fn try_lower(tokens:&[Token])->R<Option<TProgram>> {
    if empty_array_candidate(tokens) { return parse_empty_array(&mut Cursor{tokens,at:0}).map(Some); }
    let has_index=tokens.windows(2).any(|w|matches!((&w[0].tok,&w[1].tok),
        (Tok::Ident(_),Tok::LBracket)));
    let has_sequence=tokens.windows(2).any(|w|matches!((&w[0].tok,&w[1].tok),
        (Tok::Ident(s),Tok::Lt) if s=="Array") ||
        matches!((&w[0].tok,&w[1].tok),(Tok::Ident(s),Tok::LParen) if s=="tuple"));
    // Only the closed two-function, void-main lane is a candidate. A broader
    // shape must retain the ordinary compiler's existing diagnostics.
    let void_main=tokens.windows(6).any(|w|matches!(
        (&w[0].tok,&w[1].tok,&w[2].tok,&w[3].tok,&w[4].tok,&w[5].tok),
        (Tok::Ident(a),Tok::Ident(b),Tok::LParen,Tok::RParen,Tok::Colon|Tok::Arrow,Tok::Ident(c))
        if a=="fnc"&&b=="main"&&c=="void"));
    // Recovery is an independently checked existing Array profile. Reserve
    // its explicit control-flow tokens before choosing the closed scalar lane.
    // Never retry an invalid closed sequence after its parser has rejected it.
    let recovery = tokens.iter().any(|t| matches!(&t.tok,
        Tok::Ident(w) if matches!(w.as_str(), "try"|"catch"|"finally")));
    if recovery || !has_index||!has_sequence||!void_main { return Ok(None); }
    build(parse(&mut Cursor{tokens,at:0})?).map(Some)
}

// Explicit closed profile: one pre-admitted private linear-memory slot.
// No exported pointer, no memory growth, no general slab allocator claim.
// The immutable host budget is an admission ceiling, not ownership authority.
pub(crate) fn emit_heap32(tokens:&[Token])->R<Vec<u8>> {
    use crate::wasm::{name,section,sleb,uleb};
    use crate::collection_storage_placement::{plan_strict,Facts,Lifetime,StrictFacts,StrictKind,StrictPlacement};
    let c=parse(&mut Cursor{tokens,at:0})?;
    if c.boolean_cells || c.ops.iter().any(|op|matches!(op,Op::Sort{..})) {return Err(denial(Pos::default()));}
    let n=c.cells.len();
    let bytes=(n*8) as u64;
    let placement=plan_strict(StrictFacts{
        kind:StrictKind::Inline,
        facts:Facts{static_len:Some(n as u64),len:n as u64,lifetime:Lifetime::Frame,
            ownership_proved:true,identity_observable:false,stack_remaining:0,heap_remaining:0},
        provided_inline:Some(128),region_proved:false,allocation_allowed:false,
    });
    if placement!=Ok(StrictPlacement::ProvidedInline{bytes}){
        return Err(Diagnostic::new(Pos::default(),"E_SEQUENCE_PLACEMENT","invalid provided linear slot"));
    }
    fn i32c(out:&mut Vec<u8>,n:i32){out.push(0x41);sleb(out,i64::from(n));}
    fn i64c(out:&mut Vec<u8>,n:i64){out.push(0x42);sleb(out,n);}
    fn call(out:&mut Vec<u8>,f:u64){out.push(0x10);uleb(out,f);}
    fn scrub(out:&mut Vec<u8>,n:usize){
        for j in 0..n {
            i32c(out,(8+j*8) as i32);i64c(out,0);out.extend([0x37,3,0]);
        }
        i32c(out,0);out.extend([0x24,1]); // clear busy only after scrub
    }
    fn body(code:&mut Vec<u8>,b:Vec<u8>){uleb(code,b.len() as u64);code.extend(b);}
    let mut module=b"\0asm\x01\0\0\0".to_vec();
    // Types: printer, newline, external runner, closed runner.
    section(&mut module,1,vec![4,0x60,1,0x7e,0,0x60,0,0,0x60,1,0x7e,1,0x7f,0x60,0,1,0x7f]);
    let mut imports=vec![3];
    for (symbol,ty) in [("print_i64",0u64),("print_newline",1)]{
        name(&mut imports,"atto");name(&mut imports,symbol);imports.push(0);uleb(&mut imports,ty);
    }
    name(&mut imports,"atto");name(&mut imports,"sequence_heap32_budget");
    imports.extend([3,0x7f,0]); // immutable i32 import
    section(&mut module,2,imports);
    section(&mut module,3,vec![2,2,3]);
    section(&mut module,5,vec![1,1,1,1]); // exactly one private 64 KiB page
    section(&mut module,6,vec![1,0x7f,1,0x41,0,0x0b]); // busy, global index 1
    let mut exports=vec![2];
    name(&mut exports,"main");exports.extend([0,3]);
    name(&mut exports,"__atto_sequence_run");exports.extend([0,2]);
    section(&mut module,7,exports);
    let mut run=vec![1,1,0x7e]; // one i64 scratch local
    // Deny reentry or insufficient/invalid host budget without modifying memory.
    run.extend([0x23,1,0x23,0]);i32c(&mut run,bytes as i32);run.push(0x48); // signed lt
    run.extend([0x23,0]);i32c(&mut run,128);run.extend([0x4a,0x72,0x72,0x04,0x40]);
    i32c(&mut run,12);run.extend([0x0f,0x0b]);
    i32c(&mut run,1);run.extend([0x24,1]);
    for (j,v) in c.cells.iter().enumerate(){
        i32c(&mut run,(8+j*8) as i32);i64c(&mut run,*v);run.extend([0x37,3,0]);
    }
    for op in c.ops {
        let (idx,value)=match op{Op::Read(i)=>(i,None),Op::Write(i,v)=>(i,Some(v)),Op::Sort{..}=>return Err(denial(Pos::default()))};
        match idx{Index::Local=>run.extend([0x20,0]),Index::Literal(v)=>i64c(&mut run,v)}
        run.extend([0x21,1,0x20,1]);i64c(&mut run,0);run.push(0x53);
        run.extend([0x20,1]);i64c(&mut run,n as i64);run.extend([0x59,0x72,0x04,0x40]);
        scrub(&mut run,n);i32c(&mut run,10);run.extend([0x0f,0x0b]);
        // Only after signed i64 admission: lossless wrap, bounded byte offset.
        i32c(&mut run,8);run.extend([0x20,1,0xa7]);i32c(&mut run,3);run.extend([0x74,0x6a]);
        if let Some(v)=value{i64c(&mut run,v);run.extend([0x37,3,0]);}
        else{run.extend([0x29,3,0]);call(&mut run,0);call(&mut run,1);}
    }
    scrub(&mut run,n);i32c(&mut run,0);run.push(0x0b);
    let mut main=vec![0];i64c(&mut main,c.selected);call(&mut main,2);main.push(0x0b);
    let mut code=vec![2];body(&mut code,run);body(&mut code,main);section(&mut module,10,code);
    Ok(module)
}


// Explicit private-page growable Array profile. Unlike scalar locals, guest
// length/capacity/base/charge are live Wasm locals. No memory export, host
// allocator, arbitrary calls, aliases or general class field lowering.
// All replaced bump regions remain charged until synchronous runner exit.
enum GrowOp { Add(i64), Read(Index), Write(Index,i64), Size }
fn parse_growing(p:&mut Cursor<'_>)->R<(i64,Vec<GrowOp>)>{
    p.need("fnc")?;
    let selector=p.name()?;
    if crate::check::reserved_top_level_function_name(&selector){return Err(denial(p.pos()));}
    p.expect(Tok::LParen)?;p.expect(Tok::RParen)?;p.result("int")?;
    p.expect(Tok::LBrace)?;p.need("return")?;let selected=p.integer()?;
    p.expect(Tok::Semi)?;p.expect(Tok::RBrace)?;
    p.need("pub")?;p.need("fnc")?;p.need("main")?;
    p.expect(Tok::LParen)?;p.expect(Tok::RParen)?;p.result("void")?;p.expect(Tok::LBrace)?;
    p.need("let")?;p.need("mut")?;p.need("Array")?;p.expect(Tok::Lt)?;p.need("int")?;p.expect(Tok::Gt)?;
    let root=p.name()?;if root==selector{return Err(denial(p.pos()));}
    p.expect(Tok::Assign)?;p.need("new")?;p.need("Array")?;p.expect(Tok::Lt)?;p.need("int")?;p.expect(Tok::Gt)?;
    p.expect(Tok::LParen)?;p.expect(Tok::RParen)?;p.expect(Tok::Semi)?;
    p.need("val")?;p.need("int")?;let index=p.name()?;
    if index==root||index==selector{return Err(denial(p.pos()));}
    p.expect(Tok::Assign)?;p.need(&selector)?;p.expect(Tok::LParen)?;p.expect(Tok::RParen)?;p.expect(Tok::Semi)?;
    let mut ops=Vec::new();
    while !p.word("return"){
        if ops.len()==MAX_OPS{return Err(denial(p.pos()));}
        let print=p.word("stdio");
        if print{p.expect(Tok::Dot)?;p.need("println")?;p.expect(Tok::LParen)?;}
        p.need(&root)?;p.expect(Tok::Dot)?;
        let op=if print&&p.word("size"){GrowOp::Size}
        else if !print&&p.word("add"){p.expect(Tok::LParen)?;let v=p.integer()?;p.expect(Tok::RParen)?;GrowOp::Add(v)}
        else{
            p.need(if print{"get"}else{"set"})?;p.expect(Tok::LParen)?;
            let i=if p.word(&index){Index::Local}else{Index::Literal(p.integer()?)};
            let op=if print{GrowOp::Read(i)}else{p.expect(Tok::Comma)?;GrowOp::Write(i,p.integer()?)};
            p.expect(Tok::RParen)?;op
        };
        if print{p.expect(Tok::RParen)?;}p.expect(Tok::Semi)?;ops.push(op);
    }
    p.expect(Tok::Semi)?;p.expect(Tok::RBrace)?;p.expect(Tok::Eof)?;
    if ops.is_empty(){return Err(denial(p.pos()));}Ok((selected,ops))
}

pub(crate) fn emit_growing_heap32(tokens:&[Token])->R<Vec<u8>>{
    emit_growing_heap32_with_backing(tokens,false)
}

pub(crate) fn emit_growing_heap32_with_backing(tokens:&[Token],host_backed:bool)->R<Vec<u8>>{
    use crate::wasm::{name,section,sleb,uleb};
    let (selected,ops)=parse_growing(&mut Cursor{tokens,at:0})?;
    // Param 0 i64; locals 1..6 i32: length, capacity, base, used, next capacity,
    // next used; local 7 i64 checked index. All addresses <=248 bytes.
    fn c(out:&mut Vec<u8>,v:i32){out.push(0x41);sleb(out,i64::from(v));}
    fn v(out:&mut Vec<u8>,n:i64){out.push(0x42);sleb(out,n);}
    fn get(out:&mut Vec<u8>,i:u8){out.extend([0x20,i]);}
    fn set(out:&mut Vec<u8>,i:u8){out.extend([0x21,i]);}
    fn call(out:&mut Vec<u8>,i:u8){out.extend([0x10,i]);}
    fn fill(out:&mut Vec<u8>){out.extend([0xfc,11,0]);}
    fn scrub(out:&mut Vec<u8>){
        c(out,0);c(out,0);get(out,4);fill(out);
        c(out,0);out.extend([0x24,1]);
    }
    fn exit(out:&mut Vec<u8>,status:i32){scrub(out);c(out,status);out.push(0x0f);}
    fn addr(out:&mut Vec<u8>,i:u8){get(out,3);get(out,i);c(out,3);out.extend([0x74,0x6a]);}
    fn checked_addr(out:&mut Vec<u8>,idx:Index){
        match idx{Index::Local=>get(out,0),Index::Literal(n)=>v(out,n)}set(out,7);
        get(out,7);v(out,0);out.push(0x53); // i64.lt_s
        get(out,7);get(out,1);out.extend([0xad,0x59,0x72,0x04,0x40]); // ge_s, or
        exit(out,10);out.push(0x0b);
        get(out,3);get(out,7);out.push(0xa7);c(out,3);out.extend([0x74,0x6a]);
    }
    fn body(code:&mut Vec<u8>,b:Vec<u8>){uleb(code,b.len() as u64);code.extend(b);}
    let mut module=b"\0asm\x01\0\0\0".to_vec();
    section(&mut module,1,vec![4,0x60,1,0x7e,0,0x60,0,0,0x60,1,0x7e,1,0x7f,0x60,0,1,0x7f]);
    let mut imports=vec![if host_backed {4} else {3}];
    for (symbol,ty) in [("print_i64",0u64),("print_newline",1)]{
        name(&mut imports,"atto");name(&mut imports,symbol);imports.push(0);uleb(&mut imports,ty);
    }
    name(&mut imports,"atto");name(&mut imports,"sequence_heap32_budget");imports.extend([3,0x7f,0]);
    if host_backed {
        name(&mut imports,"atto");name(&mut imports,"sequence_heap32_memory");
        imports.extend([2,1,1,1]); // fixed one-page unshared memory import
    }
    section(&mut module,2,imports);section(&mut module,3,vec![2,2,3]);
    if !host_backed {section(&mut module,5,vec![1,1,1,1]);}
    section(&mut module,6,vec![1,0x7f,1,0x41,0,0x0b]);
    let mut exports=vec![2];name(&mut exports,"main");exports.extend([0,3]);
    name(&mut exports,"__atto_sequence_run");exports.extend([0,2]);section(&mut module,7,exports);
    let mut run=vec![2,6,0x7f,1,0x7e];
    // Invalid budget and reentrant entry deny without touching occupied storage.
    run.extend([0x23,1,0x23,0]);c(&mut run,8);run.push(0x48);
    run.extend([0x23,0]);c(&mut run,248);run.extend([0x4a,0x72,0x72,0x04,0x40]);
    c(&mut run,12);run.extend([0x0f,0x0b]);
    c(&mut run,1);run.extend([0x24,1]);c(&mut run,1);set(&mut run,2);c(&mut run,8);set(&mut run,4);
    for op in ops{
        match op{
            GrowOp::Size=>{get(&mut run,1);run.push(0xad);call(&mut run,0);call(&mut run,1);}
            GrowOp::Read(i)=>{checked_addr(&mut run,i);run.extend([0x29,3,0]);call(&mut run,0);call(&mut run,1);}
            GrowOp::Write(i,n)=>{checked_addr(&mut run,i);v(&mut run,n);run.extend([0x37,3,0]);}
            GrowOp::Add(n)=>{
                get(&mut run,1);get(&mut run,2);run.extend([0x46,0x04,0x40]);
                // At full capacity, reserve complete replacement before any write.
                get(&mut run,2);c(&mut run,16);run.extend([0x46,0x04,0x40]);
                exit(&mut run,12);run.push(0x0b);
                get(&mut run,2);c(&mut run,1);run.push(0x74);set(&mut run,5);
                get(&mut run,4);get(&mut run,5);c(&mut run,3);run.extend([0x74,0x6a]);set(&mut run,6);
                get(&mut run,6);run.extend([0x23,0,0x4b,0x04,0x40]); // i32.gt_u
                exit(&mut run,12);run.push(0x0b);
                get(&mut run,4);get(&mut run,3);get(&mut run,2);c(&mut run,3);run.push(0x74);
                run.extend([0xfc,10,0,0]); // memory.copy dest,src,bytes
                get(&mut run,3);c(&mut run,0);get(&mut run,2);c(&mut run,3);run.push(0x74);fill(&mut run);
                get(&mut run,4);set(&mut run,3);get(&mut run,6);set(&mut run,4);get(&mut run,5);set(&mut run,2);
                run.push(0x0b);
                addr(&mut run,1);v(&mut run,n);run.extend([0x37,3,0]);
                get(&mut run,1);c(&mut run,1);run.push(0x6a);set(&mut run,1);
            }
        }
    }
    scrub(&mut run);c(&mut run,0);run.push(0x0b);
    // A throwing host print callback leaves busy set: fail closed thereafter.
    let mut main=vec![0];v(&mut main,selected);call(&mut main,2);main.push(0x0b);
    let mut code=vec![2];body(&mut code,run);body(&mut code,main);section(&mut module,10,code);Ok(module)
}

#[cfg(test)]
mod placement_tests {
    use super::*;
    #[test]
    fn logical_frame_admission_matches_closed_profile_budget() {
        let mut cases = 0;
        for n in 0..=MAX_CELLS+1 {
            for budget in 0..=LOGICAL_FRAME_BYTES+8 {
                let expected = (1..=MAX_CELLS).contains(&n) && (n as u64+2)*8 <= budget;
                assert_eq!(admit_scalar_frame(n,budget).ok(), expected.then_some(n));
                cases += 1;
            }
        }
        assert_eq!(cases, 2754);
        assert!(admit_scalar_frame(usize::MAX,u64::MAX).is_err());
        println!("CLOSED_SEQUENCE_PLACEMENT_PASS cases={cases} oversized_control=1");
    }
}
