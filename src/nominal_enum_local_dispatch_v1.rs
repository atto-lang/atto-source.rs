//! Opt-in local enum dispatch kernel. Separate ABI; ordinary compiler and
//! scheduler admission remain unchanged. No global nominal identity or sends.
use crate::{diag::{Diagnostic,Pos},lexer::{self,Tok,Token}};
type R<T>=Result<T,Diagnostic>;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Descriptor { pub family:String,pub empty:String,pub empty_tag:u8,pub payload:String,pub payload_tag:u8,pub actor:String,pub empty_output:i64,pub main:i64 }
impl Descriptor {
    pub fn wire_type(&self)->String { format!("atto.enum.local.v1:{}:{}={}:{}:int={}",self.family,self.empty,self.empty_tag,self.payload,self.payload_tag) }
}
struct Parse { tokens:Vec<Token>,i:usize }
impl Parse {
    fn fail(&self)->Diagnostic { Diagnostic::new(self.tokens.get(self.i).map(|t|t.pos).unwrap_or_default(),"E_ENUM_ACTOR_PROFILE","unsupported bounded local enum receiver") }
    fn tok(&mut self,t:Tok)->R<()> { if self.tokens.get(self.i).map(|t|&t.tok)!=Some(&t){return Err(self.fail())} self.i+=1;Ok(()) }
    fn word(&mut self,s:&str)->R<()> { self.tok(Tok::Ident(s.into())) }
    fn id(&mut self)->R<String>{
        let s=match self.tokens.get(self.i).map(|t|&t.tok){Some(Tok::Ident(s))=>s.clone(),_=>return Err(self.fail())};
        if s.len()>64||!s.as_bytes().first().is_some_and(|b|b.is_ascii_alphabetic()||*b==b'_')||!s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_')||
           crate::parser::is_reserved(&s)||matches!(s.as_str(),"enum"|"receives"|"sends"|"never"|"on"|"bool"|"string"|"ActorMail"|"ActorRef"|"Option"|"Result"|"Symbol"|"Any"|"main"|"stdio"|"String"|"Object"|"Error"|"Future"|"Task"|"Channel"|"Array"){return Err(self.fail())}
        self.i+=1;Ok(s)
    }
    fn integer(&mut self)->R<i64>{
        let neg=self.tokens.get(self.i).is_some_and(|t|t.tok==Tok::Minus);if neg{self.i+=1;}
        let n=match self.tokens.get(self.i).map(|t|&t.tok){Some(Tok::Int(Some(n)))=>*n,_=>return Err(self.fail())};
        self.i+=1;
        if neg { if n==1u64<<63 { Ok(i64::MIN) } else { i64::try_from(n).map(|n|-n).map_err(|_|self.fail()) } }
        else {i64::try_from(n).map_err(|_|self.fail())}
    }
    fn tag(&mut self)->R<u8>{let n=self.integer()?;u8::try_from(n).map_err(|_|self.fail())}
}
pub fn parse(source:&str)->R<Descriptor>{
    if source.len()>64*1024||source.starts_with('\u{feff}'){return Err(Diagnostic::new(Pos::default(),"E_ENUM_ACTOR_PROFILE","bounded source required"));}
    let mut p=Parse{tokens:lexer::lex(source)?,i:0};
    p.word("define")?;p.word("enum")?;let family=p.id()?;p.word("as")?;
    let empty=p.id()?;p.tok(Tok::Assign)?;let empty_tag=p.tag()?;
    let payload=p.id()?;p.tok(Tok::Colon)?;p.word("int")?;p.tok(Tok::Assign)?;let payload_tag=p.tag()?;
    if empty==payload||empty_tag==payload_tag{return Err(p.fail())}
    p.word("end")?;p.word("define")?;p.word("actor")?;let actor=p.id()?;if actor==family{return Err(p.fail())}
    p.word("receives")?;p.word(&family)?;p.word("sends")?;p.word("never")?;p.word("as")?;
    p.word("receive")?;p.tok(Tok::LParen)?;p.word("ActorMail")?;p.tok(Tok::Lt)?;p.word(&family)?;p.tok(Tok::Gt)?;
    let mail=p.id()?;p.tok(Tok::RParen)?;p.tok(Tok::Colon)?;p.word("void")?;p.tok(Tok::LBrace)?;
    p.word("match")?;p.word(&mail)?;p.tok(Tok::Dot)?;p.word("value")?;p.word("over")?;
    let mut empty_output=None;let mut payload_seen=false;
    for _ in 0..2{
        p.word("on")?;p.word(&family)?;p.tok(Tok::Dot)?;let variant=p.id()?;
        let binding=if variant==payload&&!payload_seen {p.tok(Tok::LParen)?;let name=p.id()?;if name==mail{return Err(p.fail())}p.tok(Tok::RParen)?;Some(name)}
            else if variant==empty&&empty_output.is_none(){None}else{return Err(p.fail())};
        p.tok(Tok::Arrow)?;p.tok(Tok::LBrace)?;p.word("stdio")?;p.tok(Tok::Dot)?;p.word("println")?;p.tok(Tok::LParen)?;
        if let Some(name)=binding{p.word(&name)?;payload_seen=true;}else{empty_output=Some(p.integer()?);}
        p.tok(Tok::RParen)?;p.tok(Tok::Semi)?;p.tok(Tok::RBrace)?;
    }
    if !payload_seen{return Err(p.fail())} let empty_output=empty_output.ok_or_else(||p.fail())?;
    p.word("end")?;p.word("return")?;p.tok(Tok::Semi)?;p.tok(Tok::RBrace)?;p.word("end")?;
    p.word("pub")?;p.word("fnc")?;p.word("main")?;p.tok(Tok::LParen)?;p.tok(Tok::RParen)?;p.tok(Tok::Colon)?;p.word("int")?;p.tok(Tok::LBrace)?;
    p.word("val")?;p.id()?;p.tok(Tok::Assign)?;p.word("spawn")?;p.word(&actor)?;p.tok(Tok::LParen)?;p.tok(Tok::RParen)?;p.tok(Tok::Semi)?;
    p.word("return")?;let main=p.integer()?;p.tok(Tok::Semi)?;p.tok(Tok::RBrace)?;p.tok(Tok::Eof)?;
    if p.i!=p.tokens.len(){return Err(p.fail())}
    Ok(Descriptor{family,empty,empty_tag,payload,payload_tag,actor,empty_output,main})
}
fn uleb(out:&mut Vec<u8>,mut n:usize){loop{let b=(n&127)as u8;n>>=7;out.push(b|if n>0{128}else{0});if n==0{break}}}
fn sleb(out:&mut Vec<u8>,mut n:i64){loop{let b=(n&127)as u8;n>>=7;let done=(n==0&&b&64==0)||(n== -1&&b&64!=0);out.push(b|if done{0}else{128});if done{break}}}
fn name(out:&mut Vec<u8>,s:&str){uleb(out,s.len());out.extend_from_slice(s.as_bytes());}
fn section(out:&mut Vec<u8>,id:u8,b:Vec<u8>){out.push(id);uleb(out,b.len());out.extend(b);}
fn body(out:&mut Vec<u8>,b:Vec<u8>){uleb(out,b.len());out.extend(b);}
fn i32_const(b:&mut Vec<u8>,n:i64){b.push(0x41);sleb(b,n);}
fn i64_const(b:&mut Vec<u8>,n:i64){b.push(0x42);sleb(b,n);}
/// Compile actual Wasm instructions for a checked typed dispatch descriptor.
/// The trusted host converts the returned scalar to println output. No
/// imported host functions, heap, scheduler, or ordinary actor ABI.
pub fn compile(source:&str)->R<Vec<u8>>{
    let d=parse(source)?;
    let mut w=b"\0asm\x01\0\0\0".to_vec();
    // ()->i64 and (i32 tag,i32 byte_length,i64 payload)->i64.
    section(&mut w,1,vec![2,0x60,0,1,0x7e,0x60,3,0x7f,0x7f,0x7e,1,0x7e]);
    section(&mut w,3,vec![2,0,1]);
    // Private initialized flag.
    section(&mut w,6,vec![1,0x7f,1,0x41,0,0x0b]);
    let mut e=vec![2];name(&mut e,"nominal_main");e.extend([0,0]);name(&mut e,"nominal_receive");e.extend([0,1]);section(&mut w,7,e);
    let mut a=vec![0,0x23,0,0x04,0x40,0x00,0x0b,0x41,1,0x24,0];i64_const(&mut a,d.main);a.push(0x0b);
    let mut b=vec![0,0x23,0,0x45,0x04,0x40,0x00,0x0b,0x20,0];
    i32_const(&mut b,d.empty_tag.into());b.extend([0x46,0x20,1]);i32_const(&mut b,1);b.extend([0x46,0x71,0x04,0x40]);
    i64_const(&mut b,d.empty_output);b.extend([0x0f,0x0b,0x20,0]);
    i32_const(&mut b,d.payload_tag.into());b.extend([0x46,0x20,1]);i32_const(&mut b,9);b.extend([0x46,0x71,0x04,0x40,0x20,2,0x0f,0x0b,0x00,0x0b]);
    let mut code=vec![2];body(&mut code,a);body(&mut code,b);section(&mut w,10,code);
    let mut meta=vec![];name(&mut meta,"atto.enum.local.dispatch.v1");meta.extend(d.wire_type().as_bytes());section(&mut w,0,meta);
    Ok(w)
}
