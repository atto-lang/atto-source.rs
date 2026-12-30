//! One committed turn per process. A local supervisor locks and validates the journal. Uncommitted offers must be retried by the sender.
use super::*;
use durable_inbox::{Inbox, Offer};
use std::io::ErrorKind::InvalidData;
const CAP: usize = 8;
const ACTOR: u64 = 17;
type Queue = Inbox<i64, i64, CAP>;

fn schema() -> ActorStateSchema {
    let mut names = [
        "actor",
        "epoch",
        "seq",
        "operation",
        "value",
        "waiting",
        "receipts",
    ]
    .map(String::from)
    .to_vec();
    for i in 0..CAP {
        names.extend([
            format!("pending_{i}"),
            format!("input_{i}"),
            format!("reply_{i}"),
        ]);
    }
    scalar_schema("CounterBatchV1", names)
}
fn encode(q: &Queue, op: i64, value: i64) -> io::Result<Vec<u8>> {
    let seq = i64::try_from(q.committed()).map_err(|_| InvalidData)?;
    let mut fields = vec![
        ACTOR as i64,
        seq,
        seq,
        op,
        value,
        q.pending().len() as i64,
        q.history().len() as i64,
    ];
    for i in 0..CAP {
        let (input, reply) = q.history().get(i).copied().unwrap_or_default();
        fields.extend([
            q.pending().get(i).copied().unwrap_or_default(),
            input,
            reply,
        ]);
    }
    schema()
        .encode(&fields.into_iter().map(Int).collect::<Vec<_>>())
        .map_err(|_| InvalidData.into())
}
fn restore(bytes: &[u8], seq: u64, op: i64) -> io::Result<(Queue, i64)> {
    if seq == 0 {
        return Ok((
            Queue::restore(0, vec![], vec![]).map_err(|_| InvalidData)?,
            0,
        ));
    }
    let fields = schema().decode(bytes).map_err(|_| InvalidData)?;
    let mut words = fields.into_iter().map(|v| match v {
        Int(n) => Ok(n),
        _ => Err(InvalidData),
    });
    let mut read = || words.next().ok_or(InvalidData)?;
    let [actor, epoch, saved, operation, value, n, h] = [
        read()?,
        read()?,
        read()?,
        read()?,
        read()?,
        read()?,
        read()?,
    ];
    if actor != ACTOR as i64
        || epoch <= 0
        || epoch as u64 != seq
        || saved != epoch
        || operation != op
        || !(0..=CAP as i64).contains(&n)
        || !(1..=CAP as i64).contains(&h)
    {
        return Err(InvalidData.into());
    }
    let (mut pending, mut receipts) = (Vec::new(), Vec::new());
    for i in 0..CAP {
        let (p, m, r) = (read()?, read()?, read()?);
        if i < n as usize {
            pending.push(p)
        } else if p != 0 {
            return Err(InvalidData.into());
        }
        if i < h as usize {
            receipts.push((m, r))
        } else if (m, r) != (0, 0) {
            return Err(InvalidData.into());
        }
    }
    if receipts.last().map(|r| r.1) != Some(value) {
        return Err(InvalidData.into());
    }
    Ok((
        Queue::restore(seq, pending, receipts).map_err(|_| InvalidData)?,
        value,
    ))
}

pub(super) fn run(root: &Path, op: i64, args: &[String]) -> io::Result<()> {
    let [version, action, inputs @ ..] = args else {
        return Err(InvalidData.into());
    };
    let guard = durable_inbox::local::Recovery::open(root, ACTOR, 4096)?;
    let seq = guard.sequence();
    // Provisioning an empty journal requires an explicit zero.
    if version == "latest" {
        if seq == 0 {
            return Err(InvalidData.into());
        }
    } else if version.parse::<u64>().map_err(|_| InvalidData)? != seq {
        return Err(InvalidData.into());
    }
    let (mut inbox, count) = restore(guard.bytes(), seq, op)?;
    if action == "retry" {
        let [id, input] = inputs else {
            return Err(InvalidData.into());
        };
        return match inbox.offer(
            id.parse().map_err(|_| InvalidData)?,
            input.parse().map_err(|_| InvalidData)?,
        ) {
            Ok(Offer::Replay(value)) => {
                println!("cached {value}");
                Ok(())
            }
            Ok(Offer::Pending) => {
                println!("pending");
                Ok(())
            }
            _ => Err(InvalidData.into()),
        };
    }
    if !matches!(action.as_str(), "turn" | "crash" | "cancel") {
        return Err(InvalidData.into());
    }
    for pair in inputs {
        let (id, payload) = pair.split_once(':').ok_or(InvalidData)?;
        let res = inbox.offer(
            id.parse().map_err(|_| InvalidData)?,
            payload.parse().map_err(|_| InvalidData)?,
        );
        if !matches!(res, Ok(Offer::Staged | Offer::Pending)) {
            return Err(InvalidData.into());
        }
    }
    let (id, &mail) = inbox.front().ok_or(InvalidData)?;
    let dispatch = FrameDispatcher::<Frame, 1>::new(ACTOR, id, Mode::Concurrent, 1, 0).unwrap();
    let ticket = dispatch
        .submit(Kind::Data, Frame { mail, value: count })
        .unwrap();
    let mut staged = None;
    let result = dispatch
        .dispatch(ticket, |f| {
            let (status, value) = step(0, f.value, f.mail);
            if status != 1 {
                return false;
            }
            staged = Some(value);
            f.value = value;
            true
        })
        .unwrap();
    let Outcome::Suspended(wait) = result else {
        dispatch.retire(ticket).unwrap();
        return Err(InvalidData.into());
    };
    if action == "cancel" {
        dispatch.cancel(ticket).unwrap();
        assert!(dispatch.wake(wait).is_err());
        dispatch.retire(ticket).unwrap();
        return Ok(());
    }
    let value = staged.ok_or(InvalidData)?;
    inbox.settle(id, value).map_err(|_| InvalidData)?;
    let (tx, worker) = checkpoint::queue(1)?;
    let dir = root.to_owned();
    let thread =
        std::thread::spawn(move || worker.run(|k, b| checkpoint::persist_local(&dir, k, b)));
    let committed =
        drive(dispatch.checkpoint(&tx, Some(wait), || Ok((id, encode(&inbox, op, value)?))));
    drop(tx);
    thread.join().unwrap();
    if committed.is_err() {
        dispatch.stop();
        dispatch.retire(ticket).unwrap();
        return Err(io::Error::other("unconfirmed checkpoint"));
    }
    if action == "crash" {
        std::process::exit(73)
    }
    dispatch.wake(wait).unwrap();
    dispatch
        .dispatch(ticket, |f| {
            let (status, reply) = step(1, f.value, f.mail);
            assert_eq!((status, reply), (0, value));
            println!("committed {id} {reply}");
            false
        })
        .unwrap();
    dispatch.retire(ticket).unwrap();
    Ok(())
}
