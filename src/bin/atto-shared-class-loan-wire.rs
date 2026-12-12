use std::{fs,process::ExitCode};
fn main()->ExitCode{
 let args:Vec<_>=std::env::args().skip(1).collect();
 let [path]=args.as_slice() else{eprintln!("usage: atto-shared-class-loan-wire <source.atto>");return ExitCode::from(2)};
 let source=match fs::read_to_string(path){Ok(v)=>v,Err(e)=>{eprintln!("{e}");return ExitCode::from(2)}};
 match atto_compiler::compile_with_shared_class_loan_wire(&source){
  Ok((_,wire))=>{print!("{wire}");ExitCode::SUCCESS},
  Err(e)=>{eprintln!("{e}");ExitCode::from(1)}
 }
}
