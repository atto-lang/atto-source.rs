//! Closed scalar typed recovery. Private routines return (i64, i32), with
//! status 0 for success, 1 for overflow and 2 for division by zero.
//! Only an unmatched status reaches the browser panic_code export.
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};
use crate::wasm::{name, section, sleb, uleb};

type R<T> = Result<T, Diagnostic>;
fn error(reason: &str) -> Diagnostic {
    Diagnostic::new(Pos::default(), "E_TYPED_OVERFLOW_V1", reason)
}
#[derive(Clone, Copy)]
enum Op { Add, Sub, Mul, Div }
enum Expr {
    Literal(i64), Param(u32), Binary(Op, Box<Expr>, Box<Expr>),
    Call(u32, Vec<Expr>),
}
#[derive(Clone, Copy)]
struct Handler { status: i32, value: i64 }
struct Function { name: String, params: usize, result: Expr, fallback: Option<Handler> }
struct Parser<'a> {
    tokens: Vec<&'a str>, at: usize, functions: Vec<Function>,
    params: Vec<String>, nodes: usize,
}
impl<'a> Parser<'a> {
    fn new(source: &'a str) -> R<Self> {
        if source.len()>16384 || !source.is_ascii() { return Err(error("source budget or unsupported character")); }
        let bytes=source.as_bytes();
        let mut tokens=Vec::new();
        let mut i=0;
        while i<bytes.len() {
            let start=i;
            let c=bytes[i];
            if matches!(c,b' '|b'\t'|b'\n'|b'\r'){i+=1;continue}
            if c.is_ascii_alphabetic()||c==b'_' {
                i+=1;while i<bytes.len()&&(bytes[i].is_ascii_alphanumeric()||bytes[i]==b'_'){i+=1}
            }else if c.is_ascii_digit(){
                i+=1;while i<bytes.len()&&bytes[i].is_ascii_digit(){i+=1}
            }else if b"(){};,:+-*/.".contains(&c){i+=1}
            else{return Err(error("unsupported token"))}
            if tokens.len()>=4096{return Err(error("token budget"))}
            tokens.push(&source[start..i]);
        }
        Ok(Self{tokens,at:0,functions:Vec::new(),params:Vec::new(),nodes:0})
    }
    fn peek(&self)->&'a str{self.tokens.get(self.at).copied().unwrap_or("")}
    fn take(&mut self,s:&str)->bool{if self.peek()==s{self.at+=1;true}else{false}}
    fn need(&mut self,s:&str)->R<()>{if self.take(s){Ok(())}else{Err(error("unexpected token"))}}
    fn ident(&mut self)->R<String>{
        let s=self.peek();
        if !s.as_bytes().first().is_some_and(|c|c.is_ascii_alphabetic()||*c==b'_') ||
            s == "_" || crate::parser::is_reserved(s) ||
            matches!(s,"pub"|"fnc"|"int"|"return"|"throw"|"try"|"catch"|"finally"|"if"|"else"|"fi"|"is"|"type"|"ArithmeticOverflowError"|"DivisionByZeroError"|"Error"|"true"|"false"|"main"){
            return Err(error("invalid identifier"))
        }
        self.at+=1;Ok(s.to_owned())
    }
    fn literal(&mut self,negative:bool)->R<i64>{
        let s=self.peek();
        if !s.as_bytes().first().is_some_and(u8::is_ascii_digit){return Err(error("expected integer literal"))}
        let n=if negative{format!("-{s}").parse()}else{s.parse()};
        self.at+=1;n.map_err(|_|error("literal range"))
    }
    fn node(&mut self)->R<()>{
        self.nodes+=1;if self.nodes>256{Err(error("expression node budget"))}else{Ok(())}
    }
    fn primary(&mut self,depth:usize)->R<Expr>{
        if depth>32{return Err(error("expression depth"))}
        self.node()?;
        if self.take("-"){
            if self.peek().as_bytes().first().is_some_and(u8::is_ascii_digit){return Ok(Expr::Literal(self.literal(true)?))}
            return Ok(Expr::Binary(Op::Sub,Box::new(Expr::Literal(0)),Box::new(self.primary(depth+1)?)))
        }
        if self.take("("){let e=self.expr(depth+1)?;self.need(")")?;return Ok(e)}
        if self.peek().as_bytes().first().is_some_and(u8::is_ascii_digit){return Ok(Expr::Literal(self.literal(false)?))}
        if self.peek()=="Integer"&&self.tokens.get(self.at+1)==Some(&"."){return self.div_trunc(depth)}
        let n=self.ident()?;
        if self.take("("){
            if self.params.contains(&n){return Err(error("callee shadowed by parameter"))}
            let idx=self.functions.iter().position(|f|f.name==n).ok_or_else(||error("unknown/forward/recursive callee"))?;
            let mut args=Vec::new();
            if !self.take(")"){
                loop{
                    if args.len()>=4{return Err(error("argument budget"))}
                    args.push(self.expr(depth+1)?);
                    if !self.take(","){break}
                }
                self.need(")")?;
            }
            if args.len()!=self.functions[idx].params{return Err(error("call arity"))}
            return Ok(Expr::Call(idx as u32,args))
        }
        let idx=self.params.iter().position(|p|p==&n).ok_or_else(||error("unbound scalar"))?;
        Ok(Expr::Param(idx as u32))
    }
    /// `Integer.div_trunc(a, b)`, the whole-number division. It throws
    /// DivisionByZeroError and ArithmeticOverflowError; `/` is a double.
    fn div_trunc(&mut self,depth:usize)->R<Expr>{
        if self.params.iter().any(|p|p=="Integer")||self.functions.iter().any(|f|f.name=="Integer"){
            return Err(error("Integer intrinsic is shadowed"))
        }
        self.at+=1;self.need(".")?;self.need("div_trunc")?;self.need("(")?;
        let left=self.expr(depth+1)?;self.need(",")?;
        let right=self.expr(depth+1)?;self.need(")")?;
        Ok(Expr::Binary(Op::Div,Box::new(left),Box::new(right)))
    }
    fn product(&mut self,depth:usize)->R<Expr>{
        let mut lhs=self.primary(depth)?;
        loop{
            if self.peek()=="/"{
                return Err(Diagnostic::new(Pos::default(),"E_INT_DIVISION",
                    "'/' on two ints gives a double, which this profile does not have; whole-number division is Integer.div_trunc(a, b)"))
            }
            if !self.take("*"){break}
            self.node()?;lhs=Expr::Binary(Op::Mul,Box::new(lhs),Box::new(self.primary(depth)?));
        }
        Ok(lhs)
    }
    fn expr(&mut self,depth:usize)->R<Expr>{
        let mut lhs=self.product(depth)?;
        loop{
            let op=if self.take("+"){Op::Add}else if self.take("-"){Op::Sub}else{break};
            self.node()?;lhs=Expr::Binary(op,Box::new(lhs),Box::new(self.product(depth)?));
        }
        Ok(lhs)
    }
    fn function(&mut self)->R<()>{
        if self.functions.len()>=16||self.functions.iter().any(|f|f.name=="main"){return Err(error("entry must be last; function budget"))}
        let public=self.take("pub");self.need("fnc")?;
        let main=self.take("main");
        let n=if main{"main".to_owned()}else{self.ident()?};
        if public!=main||self.functions.iter().any(|f|f.name==n){return Err(error("visibility or duplicate"))}
        self.params.clear();self.nodes=0;self.need("(")?;
        if !self.take(")"){
            loop{
                if self.params.len()>=4{return Err(error("parameter budget"))}
                let p=if self.take("int"){self.ident()?}else{let p=self.ident()?;self.need(":")?;self.need("int")?;p};
                if self.params.contains(&p){return Err(error("duplicate parameter"))}
                self.params.push(p);
                if !self.take(","){break}
            }
            self.need(")")?;
        }
        self.need(":")?;self.need("int")?;self.need("{")?;
        let caught=self.take("try");if caught{self.need("{")?}
        self.need("return")?;let result=self.expr(0)?;self.need(";")?;
        let fallback=if caught{
            self.need("}")?;self.need("catch")?;self.need("(")?;
            let binding=self.ident()?;if self.params.contains(&binding){return Err(error("catch shadow"))}
            self.need(")")?;self.need("{")?;self.need("if")?;self.need(&binding)?;
            self.need("is")?;self.need("type")?;
            let status = if self.take("DivisionByZeroError") { 2 } else {
                self.need("ArithmeticOverflowError")?;
                1
            };
            self.need("{")?;self.need("return")?;let neg=self.take("-");let value=self.literal(neg)?;
            self.need(";")?;self.need("}")?;self.need("else")?;self.need("{")?;
            // This restricted emitter propagates unmatched statuses. An
            // explicit return in the unmatched branch has different semantics
            // and must never be consumed and discarded.
            self.need("throw")?;self.need(&binding)?;
            self.need(";")?;self.need("}")?;self.take("fi");self.need("}")?;
            self.need("finally")?;self.need("{")?;self.need("}")?;Some(Handler { status, value })
        }else{None};
        self.need("}")?;
        self.functions.push(Function{name:n,params:self.params.len(),result,fallback});Ok(())
    }
    fn parse(mut self)->R<Vec<Function>>{
        while self.at<self.tokens.len(){self.function()?}
        if self.functions.last().is_none_or(|f|f.name!="main")||!self.functions.iter().any(|f|f.fallback.is_some()){
            return Err(error("missing entry or typed region"))
        }
        Ok(self.functions)
    }
}
const I32:u8=0x7f;
const I64:u8=0x7e;
fn op_index(c:&mut Vec<u8>,op:u8,idx:u32){c.push(op);uleb(c,idx as u64)}
fn i64_const(c:&mut Vec<u8>,n:i64){c.push(0x42);sleb(c,n)}
fn i32_const(c:&mut Vec<u8>,n:i32){c.push(0x41);sleb(c,n as i64)}
fn get(c:&mut Vec<u8>,n:u32){op_index(c,0x20,n)}
fn set(c:&mut Vec<u8>,n:u32){op_index(c,0x21,n)}
fn body(out:&mut Vec<u8>,locals:Vec<u8>,code:Vec<u8>){
    uleb(out,(locals.len()+code.len()) as u64);out.extend(locals);out.extend(code);
}
struct Emit { c:Vec<u8>, status:u32, next:u32, fallback:Option<Handler> }
impl Emit {
    fn slot(&mut self)->u32{let n=self.next;self.next+=1;n}
    fn fail_const(&mut self,status:i32){
        let value = self.fallback.filter(|handler| handler.status == status).map(|handler| handler.value);
        i64_const(&mut self.c,value.unwrap_or(0));
        i32_const(&mut self.c,if value.is_some(){0}else{status});self.c.push(0x0f);
    }
    fn guard(&mut self,status:i32){
        self.c.extend([0x04,0x40]);self.fail_const(status);self.c.push(0x0b);
    }
    fn call_failure(&mut self){
        get(&mut self.c,self.status);
        self.c.extend([0x04,0x40]);
        if let Some(handler)=self.fallback{
            get(&mut self.c,self.status);i32_const(&mut self.c,handler.status);self.c.extend([0x46,0x04,0x40]);
            i64_const(&mut self.c,handler.value);i32_const(&mut self.c,0);self.c.extend([0x0f,0x0b]);
        }
        i64_const(&mut self.c,0);get(&mut self.c,self.status);self.c.extend([0x0f,0x0b]);
    }
    fn expression(&mut self,e:&Expr){
        match e {
            Expr::Literal(n)=>i64_const(&mut self.c,*n),
            Expr::Param(n)=>get(&mut self.c,*n),
            Expr::Call(f,args)=>{
                let mut slots=Vec::new();
                for a in args{self.expression(a);let n=self.slot();set(&mut self.c,n);slots.push(n)}
                for n in slots{get(&mut self.c,n)}
                op_index(&mut self.c,0x10,*f);
                set(&mut self.c,self.status);let v=self.slot();set(&mut self.c,v);
                self.call_failure();get(&mut self.c,v);
            }
            Expr::Binary(op,left,right)=>{
                self.expression(left);let a=self.slot();set(&mut self.c,a);
                self.expression(right);let b=self.slot();set(&mut self.c,b);
                if matches!(op,Op::Div){
                    get(&mut self.c,b);self.c.push(0x50);self.guard(2);
                    get(&mut self.c,a);i64_const(&mut self.c,i64::MIN);self.c.push(0x51);
                    get(&mut self.c,b);i64_const(&mut self.c,-1);self.c.extend([0x51,0x71]);self.guard(1);
                    get(&mut self.c,a);get(&mut self.c,b);self.c.push(0x7f);return
                }
                get(&mut self.c,a);get(&mut self.c,b);
                self.c.push(match op{Op::Add=>0x7c,Op::Sub=>0x7d,Op::Mul=>0x7e,Op::Div=>unreachable!()});
                let r=self.slot();set(&mut self.c,r);
                match op {
                    Op::Add|Op::Sub=>{
                        get(&mut self.c,a);get(&mut self.c,if matches!(op,Op::Add){r}else{b});self.c.push(0x85);
                        get(&mut self.c,if matches!(op,Op::Add){b}else{a});get(&mut self.c,r);self.c.extend([0x85,0x83]);
                        i64_const(&mut self.c,0);self.c.push(0x53);self.guard(1);
                    }
                    Op::Mul=>{
                        // Special-case -1 before any signed division, including MIN.
                        get(&mut self.c,a);i64_const(&mut self.c,-1);self.c.extend([0x51,0x04,0x40]);
                        get(&mut self.c,b);i64_const(&mut self.c,i64::MIN);self.c.push(0x51);self.guard(1);
                        self.c.push(0x05);
                        get(&mut self.c,a);self.c.extend([0x50,0x45,0x04,0x40]);
                        get(&mut self.c,r);get(&mut self.c,a);self.c.push(0x7f);
                        get(&mut self.c,b);self.c.push(0x52);self.guard(1);
                        self.c.extend([0x0b,0x0b]);
                    }
                    Op::Div=>unreachable!()
                }
                get(&mut self.c,r);
            }
        }
    }
}
pub fn compile(source:&str)->R<Vec<u8>>{ compile_profile(source,false) }

/// Closed guest with the existing browser main() / panic_code convention.
/// All other source is rejected; the scalar-slot profile is unchanged.
pub fn compile_browser(source:&str)->R<Vec<u8>>{
    compile_profile(source,true).map_err(|mut diagnostic| { diagnostic.pos=Pos {line:1,col:1}; diagnostic })
}

/// Select the fully checked closed profile for an explicit division error
/// handler. Other source uses the normal frontend and keeps its diagnostics.
pub(crate) fn division_handler(tokens: &[Token]) -> bool {
    tokens.windows(3).any(|part| {
        part.iter().zip(["is", "type", "DivisionByZeroError"])
            .all(|(token, word)| matches!(&token.tok, Tok::Ident(name) if name == word))
    }) && tokens.iter().any(|token| matches!(&token.tok, Tok::Ident(name) if name == "catch"))
}

fn compile_profile(source:&str,browser:bool)->R<Vec<u8>>{
    let functions=Parser::new(source)?.parse()?;
    if browser && functions.last().unwrap().params!=0{return Err(error("browser entry must have zero arguments"))}
    let n=functions.len() as u64;
    let mut module=b"\0asm\x01\0\0\0".to_vec();
    let mut types=Vec::new();uleb(&mut types,n+1);
    for f in &functions{
        types.push(0x60);uleb(&mut types,f.params as u64);
        types.extend(std::iter::repeat_n(I64,f.params));types.extend([2,I64,I32]);
    }
    if browser{types.extend([0x60,0,1,I64]);}else{types.extend([0x60,5,I64,I64,I64,I64,I32,1,I32]);}
    section(&mut module,1,types);
    let mut funcs=Vec::new();uleb(&mut funcs,n+1);
    for i in 0..=n{uleb(&mut funcs,i)}
    section(&mut module,3,funcs);
    if browser{
        let mut globals=vec![1,I32,1];i32_const(&mut globals,0);globals.push(0x0b);
        section(&mut module,6,globals);
        let mut exports=vec![2];name(&mut exports,"main");exports.push(0);uleb(&mut exports,n);
        name(&mut exports,"panic_code");exports.extend([3,0]);section(&mut module,7,exports);
    }else{
        section(&mut module,5,vec![1,1,1,1]); // fixed one-page memory, no memory.grow
        let mut globals=vec![1,I32,0];i32_const(&mut globals,1024);globals.push(0x0b);
        section(&mut module,6,globals);
        let mut exports=vec![3];
        name(&mut exports,"oreslang_scalar_entry");exports.push(0);uleb(&mut exports,n);
        name(&mut exports,"memory");exports.extend([2,0]);
        name(&mut exports,"__heap_base");exports.extend([3,0]);
        section(&mut module,7,exports);
    }
    let mut code=Vec::new();uleb(&mut code,n+1);
    for f in &functions{
        let status=f.params as u32;
        let mut e=Emit{c:Vec::new(),status,next:status+1,fallback:f.fallback};
        e.expression(&f.result);i32_const(&mut e.c,0);e.c.push(0x0b);
        let slots=e.next-status-1;
        let mut locals=vec![if slots>0{2}else{1},1,I32];
        if slots>0{uleb(&mut locals,slots as u64);locals.push(I64)}
        body(&mut code,locals,e.c);
    }
    let mut wrapper=Vec::new();
    if browser{
        // Reset the externally observable panic code at each invocation.
        i32_const(&mut wrapper,0);op_index(&mut wrapper,0x24,0);
        op_index(&mut wrapper,0x10,n as u32-1);
        set(&mut wrapper,1);set(&mut wrapper,0);
        get(&mut wrapper,1);wrapper.extend([0x04,0x40]);
        get(&mut wrapper,1);op_index(&mut wrapper,0x24,0);
        wrapper.extend([0x00,0x0b]); // typed terminal panic, then unreachable
        get(&mut wrapper,0);wrapper.push(0x0b);
        body(&mut code,vec![2,1,I64,1,I32],wrapper);
    }else{
    for i in 0..functions.last().unwrap().params{get(&mut wrapper,i as u32)}
    op_index(&mut wrapper,0x10,n as u32-1);
    set(&mut wrapper,6);set(&mut wrapper,5);
    get(&mut wrapper,6);wrapper.extend([0x45,0x04,0x40]);
    get(&mut wrapper,4);get(&mut wrapper,5);
    wrapper.extend([0x37,3,0,0x0b]); // i64.store aligned caller-owned slot
    get(&mut wrapper,6);wrapper.push(0x0b);
    body(&mut code,vec![2,1,I64,1,I32],wrapper);
    }
    section(&mut module,10,code);
    if module.len()>crate::wasm::MAX_OUTPUT{return Err(error("output budget"))}
    Ok(module)
}
