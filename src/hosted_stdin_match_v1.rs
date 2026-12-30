//! Explicit closed checked stdin match profile. No general task or payload ABI.
//! Host calls begin, retires the guest turn, reads through the canonical gate,
//! then resumes once with a validated nominal outcome tag (0 record,1 EOF,2 error).
use crate::{diag::{Diagnostic,Pos},lexer::{self,Tok,Token}};
fn deny(pos:Pos)->Diagnostic{Diagnostic::new(pos,"E_HOSTED_STDIN_MATCH","closed checked stdin match required")}
struct Parser<'a>{tokens:Vec<Token>,at:usize,source:&'a str}
impl Parser<'_>{
    fn pos(&self)->Pos{self.tokens.get(self.at).map(|x|x.pos).unwrap_or_default()}
    fn take(&mut self,t:Tok)->Result<(),Diagnostic>{if self.tokens.get(self.at).is_some_and(|x|x.tok==t){self.at+=1;Ok(())}else{Err(deny(self.pos()))}}
    fn word(&mut self,s:&str)->Result<(),Diagnostic>{self.take(Tok::Ident(s.into()))}
    fn is(&self,s:&str)->bool{matches!(self.tokens.get(self.at).map(|t|&t.tok),Some(Tok::Ident(x)) if x==s)}
    fn status(&mut self)->Result<u8,Diagnostic>{
        // The general lexer normalizes separators and some nondecimal
        // literals. This narrow profile admits the same decimal spelling
        // as the ESM frontend; validate the original lexeme at its position.
        let pos=self.pos();
        let Some(line)=self.source.split('\n').nth(pos.line.saturating_sub(1) as usize) else{return Err(deny(pos))};
        let spelling:String=line.chars().skip(pos.col.saturating_sub(1) as usize)
            .take_while(|c|c.is_ascii_alphanumeric()||*c=='_').collect();
        let bytes=spelling.as_bytes();
        if bytes.is_empty()||bytes.len()>64||!bytes[0].is_ascii_digit()||
            !bytes[bytes.len()-1].is_ascii_digit()||
            bytes.iter().any(|c|!c.is_ascii_digit()&&*c!=b'_')||
            bytes.windows(2).any(|w|w==b"__"){return Err(deny(pos))}
        match self.tokens.get(self.at).map(|t|&t.tok){
            Some(Tok::Int(Some(n))) if *n<=255=>{let v=*n as u8;self.at+=1;Ok(v)},_=>Err(deny(pos))
        }
    }
}
fn uleb(b:&mut Vec<u8>,mut n:usize){loop{let v=(n&127) as u8;n>>=7;b.push(v|if n!=0{128}else{0});if n==0{break}}}
fn constant(b:&mut Vec<u8>,n:u8){b.push(0x41);if n<64{b.push(n)}else{b.extend([n&127|128,n>>7]);}}
fn section(b:&mut Vec<u8>,id:u8,data:&[u8]){b.push(id);uleb(b,data.len());b.extend_from_slice(data);}
fn body(code:&mut Vec<u8>,b:&[u8]){uleb(code,b.len());code.extend_from_slice(b);}
pub fn compile(source:&str)->Result<Vec<u8>,Diagnostic>{compile_profile(source,false)}
pub fn compile_echo(source:&str)->Result<Vec<u8>,Diagnostic>{compile_profile(source,true)}
fn compile_profile(source:&str,echo:bool)->Result<Vec<u8>,Diagnostic>{
    if source.len()>crate::SOURCE_CAP{return Err(deny(Pos::default()))}
    let tokens=lexer::lex(source)?;lexer::reject_unsafe_guest_tokens(&tokens)?;
    let mut p=Parser{tokens,at:0,source};
    p.word("pub")?;if p.is("susp"){p.word("susp")?}else{p.word("suspends")?}
    p.word("fnc")?;p.word("main")?;p.take(Tok::LParen)?;p.take(Tok::RParen)?;p.take(Tok::Colon)?;p.word("int")?;
    p.word("using")?;p.word("io")?;p.take(Tok::Comma)?;p.word("suspend")?;p.take(Tok::LBrace)?;
    p.word("return")?;p.word("match")?;p.word("readch")?;
    if p.is("stdio"){p.word("stdio")?;p.take(Tok::Dot)?;p.word("in")?}else{p.word("process")?;p.take(Tok::Dot)?;p.word("stdin")?}
    p.word("over")?;p.word("on")?;p.word("Ok")?;p.take(Tok::LParen)?;p.word("Some")?;p.take(Tok::LParen)?;
    if echo{p.take(Tok::Arrow)?;p.word("item")?}else{p.word("_")?}
    p.take(Tok::RParen)?;p.take(Tok::RParen)?;p.take(Tok::Arrow)?;
    let (record,write_error)=if echo{
        p.word("match")?;p.word("writech")?;
        if p.is("stdio"){p.word("stdio")?;p.take(Tok::Dot)?;p.word("out")?}else{p.word("process")?;p.take(Tok::Dot)?;p.word("stdout")?}
        p.take(Tok::Comma)?;p.word("item")?;p.word("over")?;
        p.word("on")?;p.word("Ok")?;p.take(Tok::LParen)?;p.word("_")?;p.take(Tok::RParen)?;p.take(Tok::Arrow)?;let success=p.status()?;p.take(Tok::Comma)?;
        p.word("on")?;p.word("Err")?;p.take(Tok::LParen)?;p.word("_")?;p.take(Tok::RParen)?;p.take(Tok::Arrow)?;let failure=p.status()?;p.word("end")?;
        (success,failure)
    }else{(p.status()?,0)};
    p.take(Tok::Comma)?;
    p.word("on")?;p.word("Ok")?;p.take(Tok::LParen)?;p.word("None")?;p.take(Tok::RParen)?;p.take(Tok::Arrow)?;let eof=p.status()?;p.take(Tok::Comma)?;
    p.word("on")?;p.word("Err")?;p.take(Tok::LParen)?;p.word("_")?;p.take(Tok::RParen)?;p.take(Tok::Arrow)?;let error=p.status()?;
    p.word("end")?;p.take(Tok::Semi)?;p.take(Tok::RBrace)?;p.take(Tok::Eof)?;if p.at!=p.tokens.len(){return Err(deny(p.pos()))}
    if echo{return Ok(emit_echo(record,write_error,eof,error))}
    let mut wasm=b"\0asm\x01\0\0\0".to_vec();
    section(&mut wasm,1,&[2,0x60,0,1,0x7f,0x60,1,0x7f,1,0x7f]);
    section(&mut wasm,3,&[2,0,1]);
    section(&mut wasm,6,&[1,0x7f,1,0x41,0,0x0b]); // private mutable phase
    section(&mut wasm,7,&[2,5,b'b',b'e',b'g',b'i',b'n',0,0,6,b'r',b'e',b's',b'u',b'm',b'e',0,1]);
    let begin=[0,0x23,0,0x04,0x40,0x00,0x0b,0x41,1,0x24,0,0x41,1,0x0b];
    let mut resume=vec![0,0x23,0,0x41,1,0x47,0x04,0x40,0x00,0x0b,
        0x20,0,0x41,2,0x4b,0x04,0x40,0x00,0x0b, // unsigned >2 traps, also rejects negative
        0x41,2,0x24,0];
    for (tag,status) in [(0,record),(1,eof)]{resume.extend([0x20,0,0x41,tag,0x46,0x04,0x40]);constant(&mut resume,status);resume.extend([0x0f,0x0b]);}
    constant(&mut resume,error);resume.push(0x0b);
    let mut code=vec![2];body(&mut code,&begin);body(&mut code,&resume);section(&mut wasm,10,&code);Ok(wasm)
}

// Split echo ABI: fixed one-page memory, no imports. Host transfers exactly
// one bounded UTF-8 record at offset zero; resume_read returns -1 for write,
// otherwise a terminal status. resume_write consumes exactly one admission tag.
fn emit_echo(success:u8,write_error:u8,eof:u8,error:u8)->Vec<u8>{
    let mut wasm=b"\0asm\x01\0\0\0".to_vec();
    section(&mut wasm,1,&[3,0x60,0,1,0x7f,0x60,2,0x7f,0x7f,1,0x7f,0x60,1,0x7f,1,0x7f]);
    section(&mut wasm,3,&[3,0,1,2]);section(&mut wasm,5,&[1,1,1,1]);
    section(&mut wasm,6,&[1,0x7f,1,0x41,0,0x0b]);
    let mut exports=vec![4];
    for (name,kind,index) in [("begin",0,0),("resume_read",0,1),("resume_write",0,2),("memory",2,0)]{
        uleb(&mut exports,name.len());exports.extend_from_slice(name.as_bytes());exports.extend([kind,index]);
    }
    section(&mut wasm,7,&exports);
    let begin=[0,0x23,0,0x04,0x40,0,0x0b,0x41,1,0x24,0,0x41,1,0x0b];
    let mut read=vec![0,
        0x23,0,0x41,1,0x47,0x04,0x40,0,0x0b, // exact phase
        0x20,0,0x41,2,0x4b,0x04,0x40,0,0x0b, // tag unsigned <=2
        0x20,1,0x41,0x80,0x80,0x04,0x4b,0x04,0x40,0,0x0b, // len <=65536
        0x20,0,0x04,0x40,0x20,1,0x04,0x40,0,0x0b,0x0b, // nonrecord len==0
        0x20,0,0x45,0x04,0x40,0x41,2,0x24,0,0x41,0x7f,0x0f,0x0b, // record -> write
        0x41,3,0x24,0,0x20,0,0x41,1,0x46,0x04,0x40];
    constant(&mut read,eof);read.extend([0x0f,0x0b]);constant(&mut read,error);read.push(0x0b);
    let mut write=vec![0,0x23,0,0x41,2,0x47,0x04,0x40,0,0x0b,
        0x20,0,0x41,1,0x4b,0x04,0x40,0,0x0b,0x41,3,0x24,0,
        0x20,0,0x45,0x04,0x40];
    constant(&mut write,success);write.extend([0x0f,0x0b]);constant(&mut write,write_error);write.push(0x0b);
    let mut code=vec![3];body(&mut code,&begin);body(&mut code,&read);body(&mut code,&write);section(&mut wasm,10,&code);wasm
}
