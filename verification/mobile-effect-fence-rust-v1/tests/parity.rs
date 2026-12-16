#![forbid(unsafe_code)]
use atto_mobile_effect_fence_reference::{call, Command, BOUND, OK, DUP, DENIED, ERROR};
use rusqlite::{params, Connection};
use std::{path::{Path,PathBuf}, process::{Command as Process, Output}, thread};
const SENT:i64=123456789;
type State=(i64,i64,i64,i64);
struct Temp(PathBuf);
impl Drop for Temp { fn drop(&mut self) { let _=std::fs::remove_dir_all(&self.0); } }
fn temp() -> Temp {
    let p=std::env::temp_dir().join(format!("atto-fence-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&p).unwrap();Temp(p)
}
fn setup(p:&Path) {
    let c=Connection::open(p).unwrap();
    c.execute_batch("CREATE TABLE fence(id INTEGER PRIMARY KEY CHECK(id=1),domain BLOB NOT NULL,generation INTEGER NOT NULL,seq INTEGER NOT NULL,value INTEGER NOT NULL,last INTEGER NOT NULL)").unwrap();
    c.execute("INSERT INTO fence VALUES(1,?,0,0,0,0)",params![vec![7u8;16]]).unwrap();
}
fn state(p:&Path)->State {
    Connection::open(p).unwrap().query_row("SELECT generation,seq,value,last FROM fence WHERE id=1",[],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap()
}
fn q(g:i64,op:i32,s:i64,d:i64,domain:u8)->Command {
    Command{domain:[domain;16],generation:g,op,seq:s,delta:d}
}
fn invoke(p:&Path,c:Command)->(i32,i64) {
    let r=call(p,c); (r.status,r.value.unwrap_or(SENT))
}
fn spawn(exe:&str,p:&Path,c:Command,fault:u8)->Output {
    Process::new(exe).arg(p).args([c.domain[0].to_string(),c.generation.to_string(),
        c.op.to_string(),c.seq.to_string(),c.delta.to_string(),fault.to_string()]).output().unwrap()
}
fn result(o:Output)->(i32,i64) {
    assert!(o.status.success(),"{:?}",o);
    let s=String::from_utf8(o.stdout).unwrap(); let mut it=s.split_whitespace();
    let r=(it.next().unwrap().parse().unwrap(),it.next().unwrap().parse().unwrap());
    assert!(it.next().is_none());r
}
fn rand(s:&mut u64)->u64 { *s=s.wrapping_mul(6364136223846793005).wrapping_add(1);*s>>32 }
#[test]
fn actual_c_sqlite_parity() {
    let cexe=std::env::var("ATTO_C_ORACLE").expect("actual C oracle required");
    let t=temp();let a=t.0.join("rust.db");let b=t.0.join("c.db");
    assert_eq!(invoke(&a,q(1,0,0,0,7)),(ERROR,SENT));assert!(!a.exists());
    setup(&a);setup(&b);let mut seed=916;
    for _ in 0..2048 {
        let (g,n,_,last)=state(&a);
        let gen=(g+[-1,0,0,1,2][(rand(&mut seed)%5) as usize]).max(1);
        let op=(rand(&mut seed)%2) as i32;
        let seq=if op==0 {0} else {(n+[-1,0,1,1,2][(rand(&mut seed)%5) as usize]).max(1)};
        let delta=if op==0 {0} else {[last,-7,0,42,BOUND,-BOUND][(rand(&mut seed)%6) as usize]};
        let domain=[7,7,7,8,0][(rand(&mut seed)%5) as usize];
        let cmd=q(gen,op,seq,delta,domain);
        assert_eq!(invoke(&a,cmd),result(spawn(&cexe,&b,cmd,0)));
        assert_eq!(state(&a),state(&b));
    }
    println!("RUST_C_SQLITE_PARITY_PASS 2048");
}
#[test]
fn process_exit_and_replay() {
    let exe=env!("CARGO_BIN_EXE_atto-mobile-effect-fence-reference");
    let t=temp();let p=t.0.join("crash.db");setup(&p);
    for g in 1..=64 {
        let before=state(&p);let install=q(g,0,0,0,7);let effect=q(g,1,1,7,7);
        assert_eq!(spawn(exe,&p,install,1).status.code(),Some(71));assert_eq!(state(&p),before);
        assert_eq!(spawn(exe,&p,install,2).status.code(),Some(72));assert_eq!(state(&p),(g,0,before.2,0));
        assert_eq!(invoke(&p,install),(DUP,before.2));
        assert_eq!(spawn(exe,&p,effect,1).status.code(),Some(71));assert_eq!(state(&p),(g,0,before.2,0));
        assert_eq!(spawn(exe,&p,effect,2).status.code(),Some(72));assert_eq!(state(&p),(g,1,before.2+7,7));
        assert_eq!(invoke(&p,effect),(DUP,before.2+7));
        assert_eq!(invoke(&p,q(g,1,1,8,7)),(DENIED,SENT));
    }
    println!("RUST_EFFECT_CRASH_PASS 256 exits 128 replay recoveries");
}
#[test]
fn races_and_boundaries() {
    let exe=env!("CARGO_BIN_EXE_atto-mobile-effect-fence-reference");
    let t=temp();let p=t.0.join("race.db");setup(&p);
    for g in 1..=128 {
        assert!(matches!(invoke(&p,q(g,0,0,0,7)).0,OK|DUP));let v=state(&p).2;
        let (old,new)=thread::scope(|s| {
            let a=s.spawn(|| result(spawn(exe,&p,q(g,1,1,3,7),0)));
            let b=s.spawn(|| result(spawn(exe,&p,q(g+1,0,0,0,7),0)));
            (a.join().unwrap(),b.join().unwrap())
        });
        assert_eq!(new.0,OK);assert!(matches!(old.0,OK|DENIED));
        assert_eq!(state(&p),(g+1,0,v+if old.0==OK {3}else{0},0));
        assert_eq!(invoke(&p,q(g,1,1,3,7)),(DENIED,SENT));
    }
    for g in 130..194 {
        assert_eq!(invoke(&p,q(g,0,0,0,7)).0,OK);let v=state(&p).2;
        let (a,b)=thread::scope(|s| {
            let x=s.spawn(|| result(spawn(exe,&p,q(g,1,1,5,7),0)));
            let y=s.spawn(|| result(spawn(exe,&p,q(g,1,1,5,7),0)));
            (x.join().unwrap(),y.join().unwrap())
        });
        assert!((a.0==OK&&b.0==DUP)||(a.0==DUP&&b.0==OK));
        assert_eq!((a.1,b.1),(v+5,v+5));assert_eq!(state(&p),(g,1,v+5,5));
    }
    let p=t.0.join("edge.db");setup(&p);
    assert_eq!(invoke(&p,q(1,0,0,0,7)),(OK,0));
    assert_eq!(invoke(&p,q(1,1,1,BOUND,7)),(OK,BOUND));
    assert_eq!(invoke(&p,q(1,1,2,1,7)),(DENIED,SENT));
    assert_eq!(invoke(&p,q(1,1,2,-BOUND,7)),(OK,0));
    assert_eq!(invoke(&p,q(1,1,1,BOUND,7)),(DENIED,SENT));
    assert_eq!(invoke(&p,q(2,0,0,0,8)),(DENIED,SENT));
    Connection::open(&p).unwrap().execute("UPDATE fence SET seq=?,last=0",params![i64::MAX]).unwrap();
    assert_eq!(invoke(&p,q(1,1,i64::MAX,0,7)),(DUP,0));
    assert_eq!(invoke(&p,q(1,1,i64::MAX,1,7)),(DENIED,SENT));
    assert_eq!(invoke(&p,q(i64::MAX,0,0,0,7)),(OK,0));
    assert_eq!(invoke(&p,q(1,0,0,0,7)),(DENIED,SENT));
    println!("RUST_EFFECT_RACES_PASS 128 takeover 64 duplicate; boundaries passed");
}
