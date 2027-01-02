//! Single-owner restart fixture with explicit-key and automatic inbox recovery.
//! The blocking filesystem oracle lives only in this test coordinator.
#[path = "../../qualification/checkpoint_fixture.rs"]
mod disk;
#[path = "../../src/receive_admission_v1.rs"]
pub mod admission;
use admission::{checkpoint, FrameDispatcher, Kind, Mode, Outcome};
use codec::{
    actor_persistence::{ActorStateSchema, StateScalar::Int},
    ast::*,
    diag::Pos,
};
use std::{
    future::Future,
    io::{self, Read},
    path::Path,
    sync::{mpsc, Arc},
    task::{Context, Poll, Wake},
    time::Duration,
};

extern "C" {
    fn atto_checkpoint_step(pc: i64, count: i64, mail: i64, out: *mut i64) -> i64;
}
fn step(pc: i64, count: i64, mail: i64) -> (i64, i64) {
    let mut out = 1234;
    // SAFETY: linked component has the scalar checkpoint ABI. The output
    // pointer is valid for one aligned i64 and never retained.
    let status = unsafe { atto_checkpoint_step(pc, count, mail, &mut out) };
    (status, out)
}
struct Signal(mpsc::Sender<()>);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        let _ = self.0.send(());
    }
}
fn persist<T>(driver: &mut checkpoint::Driver, root: &Path, request: impl Future<Output = T>) -> T {
    let mut request = Box::pin(request);
    drive(std::future::poll_fn(|cx| {
        let result = request.as_mut().poll(cx);
        if result.is_pending() {
            disk::flush(driver, root, false);
        }
        result
    }))
}
fn drive<T>(request: impl Future<Output = T>) -> T {
    let (tx, rx) = mpsc::channel();
    let w = Arc::new(Signal(tx)).into();
    let mut f = Box::pin(request);
    loop {
        match f.as_mut().poll(&mut Context::from_waker(&w)) {
            Poll::Ready(v) => return v,
            Poll::Pending => rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        }
    }
}

mod activation;
mod checkpoint_pressure;
#[cfg(fleet_memory)]
mod fleet_memory;
mod batch;
#[path = "../../src/durable_inbox.rs"]
pub mod durable_inbox;
#[path = "../../src/lifecycle.rs"]
pub mod lifecycle;

fn schema() -> ActorStateSchema {
    scalar_schema(
        "CounterEnvelopeV1",
        [
            "actor",
            "incarnation",
            "sequence",
            "count",
            "last_input",
            "pending",
            "next_input",
            "operation",
        ]
        .map(String::from)
        .into(),
    )
}

fn scalar_schema(name: &str, names: Vec<String>) -> ActorStateSchema {
    let pos = Pos { line: 1, col: 1 };
    let fields = names.into_iter().map(|name| Field {
        name: name.into(),
        pos,
        ty: Type::Int,
        visibility: FieldVisibility::Private,
        mode: FieldMode::ActorState,
        binding: FieldBinding::ActorState,
        implicit_binding: false,
        referent_mutable: false,
        init: None,
    });
    ActorStateSchema::for_actor(&ActorDecl {
        name: name.into(),
        pos,
        kind: ActorKind::Default,
        persistence: ActorPersistenceMode::Durable,
        persistence_hooks: vec![],
        receives: None,
        sends: None,
        receive: None,
        methods: vec![],
        fields: fields.collect(),
    })
    .unwrap()
}

fn recover(root: &Path, version: i64, op: i64) -> io::Result<(i64, i64, i64, i64)> {
    let mut bytes = Vec::new();
    std::fs::File::open(root.join(format!("11-{version}-{version}.snapshot")))?
        .take(4097)
        .read_to_end(&mut bytes)?;
    let decoded = schema()
        .decode(&bytes)
        .map_err(|_| io::ErrorKind::InvalidData)?;
    match decoded.as_slice() {
        [Int(11), Int(epoch), Int(seq), Int(value), Int(last), Int(pending @ (0 | 1)), Int(next), Int(code)]
            if *epoch == version
                && *seq == version
                && *code == op
                && (*pending == 1 || *next == 0) =>
        {
            Ok((*value, *last, *pending, *next))
        }
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

#[derive(Debug)]
struct Frame {
    mail: i64,
    value: i64,
}
fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let root = Path::new(&args[1]);
    let op = step(0, 0, 1).1;
    assert!(matches!(op, 1 | -1));
    assert_eq!(step(2, 0, 0), (-1, 1234));
    assert_eq!(step(0, i64::MAX, op), (-2, 1234));
    let (seq, count, input, next) = match args[2].as_str() {
        "nio" => return checkpoint_pressure::run(op),
        "batch" => return batch::run(root, op, &args[3..]),
        "life" => return activation::run(root, op, &args[3..]),
        "fleet" => return activation::fleet(root, op, &args[3]),
        #[cfg(fleet_memory)]
        "fleet-memory" => return fleet_memory::run(root, op),
        "cluster" => return activation::cluster(root, op, &args[3]),
        "seed" => (1, 0, 40, 2),
        "resume" => {
            let (value, last, pending, next) = recover(root, 1, op)?;
            // Retry of the last committed id returns its cached result.
            // Never re-enter PC zero for this delivery.
            assert_eq!((last, pending), (40, 1));
            assert_eq!(step(1, value, last), (0, value));
            println!("recovered reply {value}");
            (2, value, next, 0)
        }
        "verify" => {
            let (value, last, pending, _) = recover(root, 2, op)?;
            assert_eq!((value, last, pending), (42 * op, 2, 0));
            println!("restored {value}");
            return Ok(());
        }
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    // No admission before restore. This profile limits concurrent data
    // admission to one until the update and its mailbox record are committed.
    let d = FrameDispatcher::<Frame, 1>::new(11, seq, Mode::Concurrent, 1, 0).unwrap();
    let t = d
        .submit(
            Kind::Data,
            Frame {
                mail: input,
                value: count,
            },
        )
        .unwrap();
    let mut saved = None;
    let Outcome::Suspended(wait) = d
        .dispatch(t, |f| {
            let (status, value) = step(0, f.value, f.mail);
            assert_eq!(status, 1);
            f.value = value;
            saved = Some(value);
            true
        })
        .unwrap()
    else {
        panic!("checkpoint did not park")
    };
    let (q, mut driver) = checkpoint::queue(1)?;
    let result = persist(&mut driver, root, d.checkpoint(&q, Some(wait), || {
        let fields = [
            11,
            seq as i64,
            seq as i64,
            saved.unwrap(),
            input,
            i64::from(seq == 1),
            next,
            op,
        ]
        .map(Int);
        let bytes = schema()
            .encode(&fields)
            .map_err(|_| io::ErrorKind::InvalidData)?;
        Ok((seq, bytes))
    }));
    if result.is_err() {
        d.stop();
        d.retire(t).unwrap();
        drop(q);
        return Err(io::Error::other("unconfirmed checkpoint"));
    }
    if seq == 1 {
        // Simulate loss after durable commit but before wake or reply.
        std::process::exit(73);
    }
    d.wake(wait).unwrap();
    assert!(d.wake(wait).is_err());
    let outcome = d
        .dispatch(t, |f| {
            let (status, reply) = step(1, f.value, f.mail);
            assert_eq!((status, reply), (0, 42 * op));
            println!("reply {reply}");
            false
        })
        .unwrap();
    assert_eq!(outcome, Outcome::CleanupReady);
    d.retire(t).unwrap();
    drop(q);
    Ok(())
}
