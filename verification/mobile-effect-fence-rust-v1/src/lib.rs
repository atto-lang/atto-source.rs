#![forbid(unsafe_code)]
use rusqlite::{params, Connection, OpenFlags, TransactionBehavior};
use std::{path::Path, time::Duration};
pub const BOUND: i64 = 9_007_199_254_740_991;
pub const ERROR: i32 = -1;
pub const DENIED: i32 = 0;
pub const OK: i32 = 1;
pub const DUP: i32 = 2;

#[derive(Clone, Copy, Debug)]
pub struct Command {
    pub domain: [u8; 16],
    pub generation: i64,
    pub op: i32,
    pub seq: i64,
    pub delta: i64,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: i32,
    pub value: Option<i64>,
}
fn reject(status: i32) -> Reply { Reply { status, value: None } }
fn bounded(v: i64) -> bool { (-BOUND..=BOUND).contains(&v) }
pub fn call(path: &Path, q: Command) -> Reply { call_with_hook(path, q, |_| {}) }

// Trusted reference/test seam. Hooks must not return an error or perform effects.
// The CLI uses process exit at these boundaries to model lost responses.
pub fn call_with_hook(path: &Path, q: Command, mut hook: impl FnMut(u8)) -> Reply {
    if q.generation <= 0 || q.seq < 0 || !bounded(q.delta)
        || q.domain == [0; 16] || !matches!(q.op, 0 | 1)
        || (q.op == 0 && (q.seq != 0 || q.delta != 0))
        || (q.op == 1 && q.seq == 0) {
        return reject(ERROR);
    }
    transact(path, q, &mut hook).unwrap_or_else(|_| reject(ERROR))
}
fn transact(path: &Path, q: Command, hook: &mut impl FnMut(u8)) -> rusqlite::Result<Reply> {
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_secs(10))?;
    db.execute_batch("PRAGMA synchronous=FULL;")?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (domain, mut g, mut n, mut v, mut last): (Vec<u8>, i64, i64, i64, i64) =
        tx.query_row("SELECT domain,generation,seq,value,last FROM fence WHERE id=1", [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
    if domain.as_slice() != q.domain.as_slice() { return Ok(reject(DENIED)); }
    if g < 0 || n < 0 || !bounded(v) || !bounded(last) || (n == 0 && last != 0)
        || (g == 0 && n != 0) { return Ok(reject(ERROR)); }
    let status;
    if q.op == 0 {
        if q.generation < g { return Ok(reject(DENIED)); }
        if q.generation == g { status = DUP; }
        else { g = q.generation; n = 0; last = 0; status = OK; }
    } else {
        if q.generation != g { return Ok(reject(DENIED)); }
        if q.seq == n && q.delta == last { status = DUP; }
        else {
            if n.checked_add(1) != Some(q.seq) { return Ok(reject(DENIED)); }
            let Some(sum) = v.checked_add(q.delta).filter(|x| bounded(*x)) else {
                return Ok(reject(DENIED));
            };
            n = q.seq; v = sum; last = q.delta; status = OK;
        }
    }
    if status == OK {
        if tx.execute("UPDATE fence SET generation=?,seq=?,value=?,last=? WHERE id=1",
            params![g,n,v,last])? != 1 { return Ok(reject(ERROR)); }
        hook(1);
    }
    tx.commit()?;
    hook(2);
    Ok(Reply { status, value: Some(v) })
}
