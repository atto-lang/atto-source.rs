use std::{env,fs,path::PathBuf};
fn main(){if let Err(e)=run(){eprintln!("STATE_ADMISSION_PACKED_REFINEMENT_V1_FAIL: {e}");std::process::exit(1)}}
fn run()->Result<(),String>{
 let mut args=env::args_os();let _=args.next();let path=PathBuf::from(args.next().ok_or("usage: verifier <transcript>")?);if args.next().is_some(){return Err("expected one transcript path".into())}
 let input=fs::read_to_string(path).map_err(|e|format!("read transcript: {e}"))?;
 let actual:Vec<String>=input.lines().map(str::trim).filter(|s|!s.is_empty()).map(|s|s.trim_matches('"').to_owned()).collect();
 let expected=[
 "PROOF_SINGLE_WRITER","unsat","PROOF_NO_READ_WRITE_OVERLAP","unsat","PROOF_NO_REUSE_WHILE_PINNED","unsat",
 "PROOF_PAYLOAD_BEFORE_RELEASE_PUBLICATION","unsat","PROOF_RETIRE_REVOKES_WAITING_AUTHORITY","unsat","PROOF_NO_ADMISSION_AFTER_RETIRE","unsat",
 "PROOF_NO_STALE_TICKET_ACCESS","unsat","PROOF_NO_ACCESS_BEFORE_RUNNING","unsat","PROOF_NO_RECLAIM_BEFORE_PHYSICAL_FINISH","unsat",
 "PROOF_NO_RECLAIM_WHILE_PINNED","unsat","PROOF_WRITER_FINISH_AFTER_COMMIT_OR_ABORT","unsat","PROOF_READER_FINISH_AFTER_UNPIN","unsat",
 "MUTANT_TWO_WRITERS","sat","MUTANT_REUSE_PINNED_SLOT","sat","MUTANT_PUBLISH_BEFORE_PAYLOAD","sat","MUTANT_KEEP_QUEUED_AFTER_RETIRE","sat",
 "MUTANT_STALE_TICKET_AUTHORIZED","sat","MUTANT_RECLAIM_RUNNING_STORAGE","sat","MUTANT_FINISH_WRITER_BEFORE_RELEASE","sat"];
 if actual.iter().map(String::as_str).collect::<Vec<_>>()!=expected{return Err(format!("unexpected Z3 transcript: {actual:?}"))}
 println!("STATE_ADMISSION_PACKED_REFINEMENT_V1_PASS proofs=12 mutants=7");Ok(())
}