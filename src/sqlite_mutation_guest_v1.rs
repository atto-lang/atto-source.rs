//! Opt-in literal SQLite mutation source profile. Uses production lexer;
//! no ambient capability, arbitrary SQL, paths, loops, or general lowering.
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{lex, Tok, Token};

fn err(pos:Pos,code:&'static str,msg:&str)->Diagnostic{Diagnostic::new(pos,code,msg)}
struct Parser{tokens:Vec<Token>,i:usize}
impl Parser{
 fn pos(&self)->Pos{self.tokens.get(self.i).map_or(Pos::default(),|t|t.pos)}
 fn take(&mut self,want:Tok)->Result<(),Diagnostic>{
  if self.tokens.get(self.i).is_some_and(|t|t.tok==want){self.i+=1;Ok(())}
  else{Err(err(self.pos(),"E_SQLITE_PROFILE","unexpected token in literal SQLite guest"))}
 }
 fn word(&mut self,w:&str)->Result<(),Diagnostic>{self.take(Tok::Ident(w.into()))}
 fn string(&mut self,nonempty:bool)->Result<String,Diagnostic>{
  match self.tokens.get(self.i).map(|t|&t.tok){
   Some(Tok::Str(s)) if (!nonempty||!s.is_empty())&&!s.contains('\0')&&s.len()<=4096=>{
    self.i+=1;Ok(s.clone())
   },_=>Err(err(self.pos(),"E_SQLITE_LITERAL","bounded UTF-8 string literal required"))
  }
 }
 fn revision(&mut self)->Result<i64,Diagnostic>{
  match self.tokens.get(self.i).map(|t|&t.tok){
   Some(Tok::Int(Some(n))) if *n<i64::MAX as u64=>{self.i+=1;Ok(*n as i64)},
   _=>Err(err(self.pos(),"E_SQLITE_REVISION","nonnegative revision below i64 maximum required"))
  }
 }
}
fn uleb(out:&mut Vec<u8>,mut n:u64){loop{let b=(n&127) as u8;n>>=7;out.push(b|if n!=0{128}else{0});if n==0{break;}}}
fn sleb(out:&mut Vec<u8>,mut n:i64){loop{let b=(n&127) as u8;n>>=7;let done=(n==0&&b&64==0)||(n == -1&&b&64!=0);out.push(b|if done{0}else{128});if done{break;}}}
fn name(out:&mut Vec<u8>,s:&str){uleb(out,s.len() as u64);out.extend_from_slice(s.as_bytes());}
fn section(out:&mut Vec<u8>,id:u8,body:Vec<u8>){out.push(id);uleb(out,body.len() as u64);out.extend(body);}
fn i32c(out:&mut Vec<u8>,v:i64){out.push(0x41);sleb(out,v);}
fn emit(id:&str,digest:&[u8;32],key:&str,expected:i64,payload:&str)->Vec<u8>{
 let mut data=id.as_bytes().to_vec();let dp=data.len();data.extend(digest);
 let kp=data.len();data.extend(key.as_bytes());let bp=data.len();data.extend(payload.as_bytes());
 let output=data.len();
 let mut out=b"\0asm\x01\0\0\0".to_vec();
 section(&mut out,1,vec![2,0x60,9,0x7f,0x7f,0x7f,0x7f,0x7f,0x7e,0x7f,0x7f,0x7f,1,0x7f,0x60,0,1,0x7f]);
 let mut imports=vec![2];name(&mut imports,"host");name(&mut imports,"put");imports.extend([0,0]);
 name(&mut imports,"host");name(&mut imports,"memory");imports.extend([2,1,1,2]);section(&mut out,2,imports);
 section(&mut out,3,vec![1,1]);
 let mut exports=vec![1];name(&mut exports,"main");exports.extend([0,1]);section(&mut out,7,exports);
 let mut body=vec![0];
 for v in [0,id.len(),dp,kp,key.len()]{i32c(&mut body,v as i64);}
 body.push(0x42);sleb(&mut body,expected);
 for v in [bp,payload.len(),output]{i32c(&mut body,v as i64);}
 body.extend([0x10,0,0x0b]);let mut code=vec![1];uleb(&mut code,body.len() as u64);code.extend(body);section(&mut out,10,code);
 let mut segment=vec![1,0,0x41,0,0x0b];uleb(&mut segment,data.len() as u64);segment.extend(data);section(&mut out,11,segment);
 out
}
/// Profile grammar: import std.sqlite; int main() { return sqlite.put(id, digest_hex, key, revision, payload); }
/// Capability bits are supplied by trusted compiler caller, not source.
pub fn compile(source:&str,disk:bool,fs_write:bool)->Result<Vec<u8>,Diagnostic>{
 if !disk||!fs_write{return Err(err(Pos::default(),"E_SQLITE_CAPABILITY","SQLITE_DISK and FILESYSTEM_WRITE required"));}
 if source.len()>65536||source.starts_with('\u{feff}'){return Err(err(Pos::default(),"E_SQLITE_PROFILE","source budget"));}
 let mut p=Parser{tokens:lex(source)?,i:0};
 p.word("import")?;p.word("std")?;p.take(Tok::Dot)?;p.word("sqlite")?;p.take(Tok::Semi)?;
 p.word("int")?;p.word("main")?;p.take(Tok::LParen)?;p.take(Tok::RParen)?;p.take(Tok::LBrace)?;
 p.word("return")?;p.word("sqlite")?;p.take(Tok::Dot)?;p.word("put")?;p.take(Tok::LParen)?;
 let id=p.string(true)?;p.take(Tok::Comma)?;let hex=p.string(true)?;p.take(Tok::Comma)?;
 if hex.len()!=64||!hex.bytes().all(|b|b.is_ascii_hexdigit()){return Err(err(p.pos(),"E_SQLITE_DIGEST","64 hex digits required"));}
 let mut digest=[0;32];for (i,x) in digest.iter_mut().enumerate(){*x=u8::from_str_radix(&hex[i*2..i*2+2],16).map_err(|_|err(p.pos(),"E_SQLITE_DIGEST","invalid digest"))?;}
 let key=p.string(true)?;p.take(Tok::Comma)?;let revision=p.revision()?;p.take(Tok::Comma)?;
 let payload=p.string(false)?;p.take(Tok::RParen)?;p.take(Tok::Semi)?;p.take(Tok::RBrace)?;p.take(Tok::Eof)?;
 Ok(emit(&id,&digest,&key,revision,&payload))
}
#[cfg(test)]
mod tests{
 use super::*;
 const GOOD:&str="import std.sqlite; int main() { return sqlite.put(\"op\", \"0000000000000000000000000000000000000000000000000000000000000000\", \"key\", 0, \"hello\"); }";
 #[test]fn capability_matrix(){for (d,w) in [(false,false),(true,false),(false,true)]{assert_eq!(compile(GOOD,d,w).unwrap_err().code,"E_SQLITE_CAPABILITY");}assert!(compile(GOOD,true,true).is_ok());}
 #[test]fn fail_closed(){for s in [GOOD.replace("0, \"hello\"","-1, \"hello\""),GOOD.replace("\"key\"","\"\""),GOOD.replace("sqlite.put","sqlite.raw"),format!("{GOOD} int extra() {{}}"),GOOD.replace("0000000000000000","abcd")]{assert!(compile(&s,true,true).is_err(),"{s}");}}
}
