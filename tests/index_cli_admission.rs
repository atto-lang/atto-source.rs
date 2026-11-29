//! Exact CLI artifact parity and fail-closed external dependency indexing.
use std::{fs,path::PathBuf,process::Command,sync::atomic::{AtomicUsize,Ordering}};
static NEXT:AtomicUsize=AtomicUsize::new(0);
struct Tmp(PathBuf);
impl Tmp{fn new()->Self{let p=std::env::temp_dir().join(format!("atto-index-cli-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));fs::create_dir(&p).unwrap();Self(p)}}
impl Drop for Tmp{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
#[test]
fn index_on_off_produces_identical_guest_bytes(){
    let t=Tmp::new();fs::write(t.0.join("main.atto"),"pub fnc main(): int { return 42; }").unwrap();
    let run=|args:&[&str]|Command::new(env!("CARGO_BIN_EXE_attoc")).current_dir(&t.0).args(args).output().unwrap();
    let normal=run(&["main.atto"]);let indexed=run(&["main.atto","--index","facts.jsonl","--index-unit","main.atto"]);
    assert!(normal.status.success(),"{:?}",normal.stderr);
    assert!(indexed.status.success(),"{:?}",indexed.stderr);
    assert!(normal.stdout.starts_with(b"\0asm"));
    assert_eq!(normal.stdout,indexed.stdout);
    let facts=fs::read_to_string(t.0.join("facts.jsonl")).unwrap();
    assert!(facts.contains("\"outcome\":\"accepted\""));
}
#[test]
fn strict_and_package_index_modes_fail_before_writing(){
    let t=Tmp::new();fs::write(t.0.join("main.atto"),"pub fnc main(): int { return 42; }").unwrap();
    let run=|args:&[&str]|Command::new(env!("CARGO_BIN_EXE_attoc")).current_dir(&t.0).args(args).output().unwrap();
    for args in [&["--verify=strict","--check","main.atto","--index","facts.jsonl"][..],
                 &["--package","main.atto","--index","facts.jsonl"][..]]{
        assert!(!run(args).status.success());
        assert!(!t.0.join("facts.jsonl").exists());
    }
}
