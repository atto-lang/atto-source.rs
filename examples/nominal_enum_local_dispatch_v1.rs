use atto_compiler::nominal_enum_local_dispatch_v1::compile;
fn main(){let args:Vec<_>=std::env::args().collect();assert_eq!(args.len(),3);let s=std::fs::read_to_string(&args[1]).unwrap();let w=compile(&s).unwrap();std::fs::write(&args[2],w).unwrap();}
