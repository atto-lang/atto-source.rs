//! Development-only executable corpus adapter; no new installed CLI command.
use std::{env,fs,process};
fn main(){
    let args: Vec<_>=env::args_os().collect();
    if args.len()!=3 {process::exit(2);}
    let source=fs::read_to_string(&args[1]).expect("read source");
    match atto_compiler::compile_implicit_local_loans_v1(&source){
        Ok(bytes)=>fs::write(&args[2],bytes).expect("write guest"),
        Err(e)=>{eprintln!("{e:?}");process::exit(1);}
    }
}
