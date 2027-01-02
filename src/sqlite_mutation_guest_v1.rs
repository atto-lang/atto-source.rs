//! Opt-in literal and immutable binding SQLite mutation source profile. Uses production lexer;
//! no ambient capability, arbitrary SQL, paths, loops, or general lowering.
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{lex, Tok, Token};
use std::collections::BTreeMap;

fn err(pos:Pos,code:&'static str,msg:&str)->Diagnostic{Diagnostic::new(pos,code,msg)}
#[derive(Clone)]
enum Binding{Text(String),Revision(i64)}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Revision{Literal(i64),Parameter}
struct Parser{tokens:Vec<Token>,i:usize,bindings:BTreeMap<String,Binding>,dynamic:bool}
impl Parser{
 fn pos(&self)->Pos{self.tokens.get(self.i).map_or(Pos::default(),|t|t.pos)}
 fn take(&mut self,want:Tok)->Result<(),Diagnostic>{
  if self.tokens.get(self.i).is_some_and(|t|t.tok==want){self.i+=1;Ok(())}
  else{Err(err(self.pos(),"E_SQLITE_PROFILE","unexpected token in literal SQLite guest"))}
 }
 fn word(&mut self,w:&str)->Result<(),Diagnostic>{self.take(Tok::Ident(w.into()))}
 fn literal_string(&mut self,nonempty:bool)->Result<String,Diagnostic>{
  match self.tokens.get(self.i).map(|t|&t.tok){
   Some(Tok::Str(s)) if (!nonempty||!s.is_empty())&&!s.contains('\0')&&s.len()<=4096=>{
    self.i+=1;Ok(s.clone())
   },_=>Err(err(self.pos(),"E_SQLITE_LITERAL","bounded UTF-8 string literal required"))
  }
 }
 fn literal_revision(&mut self)->Result<i64,Diagnostic>{
  match self.tokens.get(self.i).map(|t|&t.tok){
   Some(Tok::Int(Some(n))) if *n<i64::MAX as u64=>{self.i+=1;Ok(*n as i64)},
   _=>Err(err(self.pos(),"E_SQLITE_REVISION","nonnegative revision below i64 maximum required"))
  }
 }
 fn peek_word(&self,w:&str)->bool{matches!(self.tokens.get(self.i).map(|t|&t.tok),Some(Tok::Ident(n)) if n==w)}
 fn binding(&mut self)->Result<(),Diagnostic>{
  self.word("const")?;
  let pos=self.pos();
  let n=match self.tokens.get(self.i).map(|t|&t.tok){
   Some(Tok::Ident(n)) if n.len()<=64&&n.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_')=>n.clone(),
   _=>return Err(err(pos,"E_SQLITE_BINDING","bounded ASCII binding name required"))
  };
  if self.bindings.len()>=16||self.bindings.contains_key(&n)||(self.dynamic&&n=="revision")||matches!(n.as_str(),"const"|"let"|"set"|"return"|"main"|"sqlite"|"std"|"string"|"int"|"import"|"put"|"true"|"false"){
   return Err(err(pos,"E_SQLITE_BINDING","duplicate, reserved or excessive binding"));
  }
  self.i+=1;self.take(Tok::Colon)?;
  let is_text=self.peek_word("string");
  if is_text{self.word("string")?;}else{self.word("int")?;}
  self.take(Tok::Assign)?;
  let value=if is_text{Binding::Text(self.literal_string(false)?)}else{Binding::Revision(self.literal_revision()?)};
  self.take(Tok::Semi)?;
  self.bindings.insert(n,value);Ok(())
 }
 fn string(&mut self,nonempty:bool)->Result<String,Diagnostic>{
  if let Some(Tok::Ident(n))=self.tokens.get(self.i).map(|t|&t.tok){
   match self.bindings.get(n){
    Some(Binding::Text(s)) if !nonempty||!s.is_empty()=>{self.i+=1;return Ok(s.clone());},
    _=>return Err(err(self.pos(),"E_SQLITE_BINDING","bound string of required length expected"))
   }
  }
  self.literal_string(nonempty)
 }
 fn revision(&mut self)->Result<Revision,Diagnostic>{
  if self.dynamic&&self.peek_word("revision"){self.i+=1;return Ok(Revision::Parameter);}
  if let Some(Tok::Ident(n))=self.tokens.get(self.i).map(|t|&t.tok){
   match self.bindings.get(n){
    Some(Binding::Revision(n))=>{self.i+=1;return Ok(Revision::Literal(*n));},
    _=>return Err(err(self.pos(),"E_SQLITE_BINDING","bound integer revision expected"))
   }
  }
  self.literal_revision().map(Revision::Literal)
 }
}
fn uleb(out:&mut Vec<u8>,mut n:u64){loop{let b=(n&127) as u8;n>>=7;out.push(b|if n!=0{128}else{0});if n==0{break;}}}
fn sleb(out:&mut Vec<u8>,mut n:i64){loop{let b=(n&127) as u8;n>>=7;let done=(n==0&&b&64==0)||(n == -1&&b&64!=0);out.push(b|if done{0}else{128});if done{break;}}}
fn name(out:&mut Vec<u8>,s:&str){uleb(out,s.len() as u64);out.extend_from_slice(s.as_bytes());}
fn section(out:&mut Vec<u8>,id:u8,body:Vec<u8>){out.push(id);uleb(out,body.len() as u64);out.extend(body);}
fn i32c(out:&mut Vec<u8>,v:i64){out.push(0x41);sleb(out,v);}
fn emit(id:&str,digest:&[u8;32],key:&str,expected:Revision,payload:&str)->Vec<u8>{
 let mut data=id.as_bytes().to_vec();let dp=data.len();data.extend(digest);
 let kp=data.len();data.extend(key.as_bytes());let bp=data.len();data.extend(payload.as_bytes());
 let output=data.len();
 let mut out=b"\0asm\x01\0\0\0".to_vec();
 let mut types=vec![2,0x60,9,0x7f,0x7f,0x7f,0x7f,0x7f,0x7e,0x7f,0x7f,0x7f,1,0x7f,0x60];
 if expected==Revision::Parameter{types.extend([1,0x7e]);}else{types.push(0);}
 types.extend([1,0x7f]);section(&mut out,1,types);
 let mut imports=vec![2];name(&mut imports,"host");name(&mut imports,"put");imports.extend([0,0]);
 name(&mut imports,"host");name(&mut imports,"memory");imports.extend([2,1,1,2]);section(&mut out,2,imports);
 section(&mut out,3,vec![1,1]);
 let mut exports=vec![1];name(&mut exports,"main");exports.extend([0,1]);section(&mut out,7,exports);
 let mut body=vec![0];
 if expected==Revision::Parameter{
  // Guard signed i64 before the imported host can observe a request.
  body.extend([0x20,0,0x42,0,0x53,0x20,0,0x42]);sleb(&mut body,i64::MAX);
  body.extend([0x51,0x72,0x04,0x40]);i32c(&mut body,7);body.extend([0x0f,0x0b]);
 }
 for v in [0,id.len(),dp,kp,key.len()]{i32c(&mut body,v as i64);}
 match expected{Revision::Literal(n)=>{body.push(0x42);sleb(&mut body,n);},Revision::Parameter=>body.extend([0x20,0]),}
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
 let mut p=Parser{tokens:lex(source)?,i:0,bindings:BTreeMap::new(),dynamic:false};
 p.word("import")?;p.word("std")?;p.take(Tok::Dot)?;p.word("sqlite")?;p.take(Tok::Semi)?;
 p.word("int")?;p.word("main")?;p.take(Tok::LParen)?;
 if p.peek_word("int"){p.word("int")?;p.word("revision")?;p.dynamic=true;}
 p.take(Tok::RParen)?;p.take(Tok::LBrace)?;
 while p.peek_word("const"){p.binding()?;}
 p.word("return")?;p.word("sqlite")?;p.take(Tok::Dot)?;p.word("put")?;p.take(Tok::LParen)?;
 let id=p.string(true)?;p.take(Tok::Comma)?;let hex=p.string(true)?;p.take(Tok::Comma)?;
 if hex.len()!=64||!hex.bytes().all(|b|b.is_ascii_hexdigit()){return Err(err(p.pos(),"E_SQLITE_DIGEST","64 hex digits required"));}
 let mut digest=[0;32];for (i,x) in digest.iter_mut().enumerate(){*x=u8::from_str_radix(&hex[i*2..i*2+2],16).map_err(|_|err(p.pos(),"E_SQLITE_DIGEST","invalid digest"))?;}
 let key=p.string(true)?;p.take(Tok::Comma)?;let revision=p.revision()?;p.take(Tok::Comma)?;
 let payload=p.string(false)?;p.take(Tok::RParen)?;p.take(Tok::Semi)?;p.take(Tok::RBrace)?;p.take(Tok::Eof)?;
 if p.dynamic&&revision!=Revision::Parameter{return Err(err(p.pos(),"E_SQLITE_REVISION","runtime parameter must be the expected revision"));}
 Ok(emit(&id,&digest,&key,revision,&payload))
}
#[cfg(test)]
mod tests{
 use super::*;
 const GOOD:&str="import std.sqlite; int main() { return sqlite.put(\"op\", \"0000000000000000000000000000000000000000000000000000000000000000\", \"key\", 0, \"hello\"); }";
 #[test]fn capability_matrix(){for (d,w) in [(false,false),(true,false),(false,true)]{assert_eq!(compile(GOOD,d,w).unwrap_err().code,"E_SQLITE_CAPABILITY");}assert!(compile(GOOD,true,true).is_ok());}
 #[test]fn fail_closed(){for s in [GOOD.replace("0, \"hello\"","-1, \"hello\""),GOOD.replace("\"key\"","\"\""),GOOD.replace("sqlite.put","sqlite.raw"),format!("{GOOD} int extra() {{}}"),GOOD.replace("0000000000000000","abcd")]{assert!(compile(&s,true,true).is_err(),"{s}");}}
 #[test]fn immutable_bindings(){
  let bound=GOOD.replace("return sqlite.put(", "const id: string = \"op\"; const rev: int = 0; return sqlite.put(").replace("sqlite.put(\"op\",","sqlite.put(id,").replace("0, \"hello\"","rev, \"hello\"");
  assert_eq!(compile(&bound,true,true).unwrap(),compile(GOOD,true,true).unwrap());
  for bad in [bound.replace("id: string","id: int"),bound.replace("rev: int","rev: string"),bound.replace("const rev: int = 0;","const id: string = \"other\"; const rev: int = 0;"),bound.replace("sqlite.put(id,","sqlite.put(unknown,"),bound.replace("rev, \"hello\"","id, \"hello\""),bound.replace("const id: string = \"op\";","const sqlite: string = \"op\";"),bound.replace("const rev: int = 0;","const rev: int = 9223372036854775807;"),bound.replace("const rev: int = 0;","const rev: int = 0; set rev <- 1;")]{assert!(compile(&bad,true,true).is_err(),"{bad}");}
 }

 #[test]fn dynamic_revision(){
  let src=GOOD.replace("main()","main(int revision)").replace("0, \"hello\"","revision, \"hello\"");
  assert!(compile(&src,true,true).is_ok());
  for bad in [src.replace("int revision","string revision"),src.replace("int revision","int other"),src.replace("revision, \"hello\"","0, \"hello\""),src.replace("return sqlite.put(","const revision: int = 0; return sqlite.put("),src.replace("\"key\", revision","revision, revision")]{assert!(compile(&bad,true,true).is_err(),"{bad}");}
 }

}
