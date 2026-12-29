//! Explicit closed hosted literal profile; not general guest ABI or task lowering.
//! All records fit a declared aggregate bound. Host imports must synchronously
//! own/copy bytes, or reject without committing. Host owns final delivery.
use crate::{diag::{Diagnostic,Pos},lexer::{self,Tok,Token},wasm::{uleb,sleb,name,section}};
fn deny(pos:Pos)->Diagnostic{Diagnostic::new(pos,"E_HOSTED_DUAL_STDIO","closed literal main required")}
struct Parser { tokens:Vec<Token>, at:usize }
impl Parser {
    fn pos(&self)->Pos{self.tokens.get(self.at).map(|t|t.pos).unwrap_or_default()}
    fn take(&mut self,t:Tok)->Result<(),Diagnostic>{
        if self.tokens.get(self.at).is_some_and(|x|x.tok==t){self.at+=1;Ok(())}else{Err(deny(self.pos()))}
    }
    fn word(&mut self,s:&str)->Result<(),Diagnostic>{self.take(Tok::Ident(s.into()))}
    fn next(&mut self)->Result<Tok,Diagnostic>{
        let t=self.tokens.get(self.at).ok_or_else(||deny(self.pos()))?.tok.clone();self.at+=1;Ok(t)
    }
}
pub fn compile(source:&str)->Result<Vec<u8>,Diagnostic>{compile_profile(source,false)}
pub fn compile_triple(source:&str)->Result<Vec<u8>,Diagnostic>{compile_profile(source,true)}
fn compile_profile(source:&str,triple:bool)->Result<Vec<u8>,Diagnostic>{
    if source.len()>crate::SOURCE_CAP{return Err(deny(Pos::default()));}
    let tokens=lexer::lex(source)?;lexer::reject_unsafe_guest_tokens(&tokens)?;
    let mut p=Parser{tokens,at:0};
    p.word("pub")?;p.word("fnc")?;p.word("main")?;p.take(Tok::LParen)?;p.take(Tok::RParen)?;
    p.take(Tok::Colon)?;p.word("int")?;p.take(Tok::LBrace)?;
    let mut records=Vec::new();let mut data=Vec::new();
    while matches!(p.tokens.get(p.at).map(|t|&t.tok),Some(Tok::Ident(s)) if s=="stdio"||s=="process"){
        let Tok::Ident(root)=p.next()? else{return Err(deny(p.pos()))};
        p.take(Tok::Dot)?;
        let fd=match p.next()?{
            Tok::Ident(s) if (root=="stdio"&&s=="out")||(root=="process"&&s=="stdout")=>0,
            Tok::Ident(s) if (root=="stdio"&&s=="err")||(root=="process"&&s=="stderr")=>1,
            Tok::Ident(s) if triple&&((root=="stdio"&&s=="meta")||(root=="process"&&s=="stdmeta"))=>2,
            _=>return Err(deny(p.pos()))
        };
        p.take(Tok::Dot)?;p.word("write_line")?;p.take(Tok::LParen)?;
        let Tok::Str(mut text)=p.next()? else{return Err(deny(p.pos()))};
        text.push('\n');
        if records.len()>=1024||text.len()>256||text.len()>16384-data.len(){return Err(deny(p.pos()));}
        records.push((fd,data.len(),text.len()));data.extend_from_slice(text.as_bytes());
        p.take(Tok::RParen)?;p.take(Tok::Semi)?;
    }
    if records.is_empty(){return Err(deny(p.pos()));}
    p.word("return")?;let Tok::Int(Some(status))=p.next()? else{return Err(deny(p.pos()))};
    if status>255{return Err(deny(p.pos()));}
    p.take(Tok::Semi)?;p.take(Tok::RBrace)?;p.take(Tok::Eof)?;
    if p.at!=p.tokens.len(){return Err(deny(p.pos()));}
    // Separate ABI namespace, not the default atto.browser.guest.v2.
    let mut wasm=b"\0asm\x01\0\0\0".to_vec();
    // type 0: (i32,i32)->i32 admission; 1: (i32)->i32 shutdown; 2: ()->i32 main.
    section(&mut wasm,1,vec![3,0x60,2,0x7f,0x7f,1,0x7f,0x60,1,0x7f,1,0x7f,0x60,0,1,0x7f]);
    let shutdown_index=if triple{3}else{2};
    let namespace=if triple{"atto.hosted.triple-stdio.v1"}else{"atto.hosted.stdio.v1"};
    let mut symbols=vec![("stdout_record",0),("stderr_record",0)];
    if triple{symbols.push(("stdmeta_record",0));}
    symbols.push(("shutdown",1));
    let mut imports=vec![shutdown_index+1];
    for (symbol,ty) in symbols{
        name(&mut imports,namespace);name(&mut imports,symbol);imports.extend([0,ty]);
    }
    section(&mut wasm,2,imports);section(&mut wasm,3,vec![1,2]);
    section(&mut wasm,5,vec![1,1,1,1]); // fixed one page
    let mut exports=vec![2];name(&mut exports,"memory");exports.extend([2,0]);name(&mut exports,"main");exports.extend([0,shutdown_index+1]);section(&mut wasm,7,exports);
    let mut body=vec![0]; // no locals
    fn i32c(b:&mut Vec<u8>,v:i64){b.push(0x41);sleb(b,v);}
    for (fd,offset,len) in records{
        i32c(&mut body,offset as i64);i32c(&mut body,len as i64);
        body.extend([0x10,fd,0x04,0x40]); // if admission != 0, shutdown(74), return
        i32c(&mut body,74);body.extend([0x10,shutdown_index,0x0f,0x0b]);
    }
    i32c(&mut body,status as i64);body.extend([0x10,shutdown_index,0x0b]);
    let mut code=vec![1];uleb(&mut code,body.len() as u64);code.extend(body);section(&mut wasm,10,code);
    let mut segment=vec![1,0,0x41,0,0x0b];uleb(&mut segment,data.len() as u64);segment.extend(data);section(&mut wasm,11,segment);
    Ok(wasm)
}
