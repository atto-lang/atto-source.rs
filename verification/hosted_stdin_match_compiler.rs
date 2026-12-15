// Scoped actual compiler entry point with the real production lexer.
#[path="../src/diag.rs"] mod diag;
#[path="../src/lexer.rs"] mod lexer;
#[path="../src/hosted_stdin_match_v1.rs"] mod hosted_stdin_match_v1;
pub const SOURCE_CAP:usize=65536;
fn main(){
    let args:Vec<_>=std::env::args().collect();
    if args.len()!=3&&args.len()!=4{std::process::exit(2)}
    if args.len()==4&&args[3]!="--echo"{std::process::exit(2)}
    let source=std::fs::read_to_string(&args[1]).unwrap();
    match if args.len()==4{hosted_stdin_match_v1::compile_echo(&source)}else{hosted_stdin_match_v1::compile(&source)}{
        Ok(wasm)=>std::fs::write(&args[2],wasm).unwrap(),
        Err(e)=>{eprintln!("{e}");std::process::exit(1)}
    }
}
