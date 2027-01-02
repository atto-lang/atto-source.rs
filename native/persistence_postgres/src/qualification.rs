//! Run only on a disposable local database provisioned by the workflow.
//! Each test has an explicit phase. The host restarts the database between them.
use super::*;
use oreslang_source_rs::receive_admission_v1::{
    checkpoint::{self, Driver, Failure, Queue},
    FrameDispatcher, Mode,
};
use std::{
    env,
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
    time::Duration,
};

const SLOW: u64 = 11;
const STREAM: u64 = 12;
const FAST: u64 = u64::MAX;
const PAYLOAD: &[u8] = b"actor\x00checkpoint\xff";
fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

async fn lane() -> Lane {
    Lane::connect(
        Path::new(&env::var("ATTO_PG_SOCKET").unwrap()),
        &env::var("ATTO_PG_USER").unwrap(),
        "postgres",
        deadline(),
    )
    .await
    .unwrap()
}

type Receipt = Pin<Box<dyn Future<Output = Result<Key, Failure>>>>;

fn submit(queue: &Queue, actor: u64, incarnation: u64, version: u64, bytes: Vec<u8>) -> Receipt {
    let queue = queue.clone();
    let mut receipt = Box::pin(async move {
        FrameDispatcher::<(), 1>::new(actor, incarnation, Mode::Serial, 1, 0)
            .unwrap()
            .checkpoint(&queue, None, || Ok((version, bytes)))
            .await
    });
    assert!(receipt
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    receipt
}

fn take(driver: &mut Driver) -> Request {
    let Poll::Ready(Some(req)) = driver.poll_next(&mut Context::from_waker(Waker::noop())) else {
        panic!("no eligible checkpoint");
    };
    req
}

async fn rejected(actor: u64, incarnation: u64, version: u64) {
    let (q, mut driver) = checkpoint::queue(1).unwrap();
    let receipt = submit(&q, actor, incarnation, version, vec![77]);
    let mut db = lane().await;
    assert!(db.publish(take(&mut driver), deadline()).await.is_err());
    assert!(matches!(receipt.await, Err(Failure::Unconfirmed(_))));
    assert!(
        db.0.is_none(),
        "failed transaction must retire its connection"
    );
}

#[test]
fn no_synchronous_provider_fallback() {
    let code: String = include_str!("lib.rs").split_whitespace().collect();
    for marker in [
        "std::fs",
        "std::thread",
        "std::net",
        "std::os::unix::net",
        "tokio::fs",
        "spawn_blocking",
        "block_in_place",
        "block_on(",
        ".connect(NoTls)",
        "set_nonblocking(false)",
    ] {
        assert!(!code.contains(marker), "blocking provider path {marker}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn expired_deadline_never_connects_or_accepts_a_request() {
    assert!(matches!(
        Lane::connect(Path::new("unused"), "unused", "unused", Instant::now()).await,
        Err(e) if e.kind() == io::ErrorKind::TimedOut
    ));
    let (q, mut driver) = checkpoint::queue(1).unwrap();
    let receipt = submit(&q, SLOW, 1, 1, vec![42]);
    let fail = Lane(None)
        .publish(take(&mut driver), Instant::now())
        .await
        .unwrap_err();
    assert_eq!(fail.kind(), io::ErrorKind::TimedOut);
    assert!(matches!(receipt.await, Err(Failure::Unconfirmed(_))));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "phase one requires a private empty PostgreSQL database"]
async fn before_crash() {
    let mut a = lane().await;
    let mut b = lane().await;
    for id in [SLOW, FAST, STREAM] {
        assert_eq!(b.inspect(id, deadline()).await.unwrap(), None);
        assert_eq!(
            b.activate(id, 0, deadline()).await.unwrap(),
            Head {
                incarnation: 1,
                snapshot: None
            }
        );
    }
    let mut blocker = lane().await;
    let lock = blocker
        .0
        .as_mut()
        .unwrap()
        .client
        .transaction()
        .await
        .unwrap();
    let pid: i32 = lock
        .query_one(
            "SELECT pg_backend_pid() FROM atto_checkpoint.head WHERE actor = 11 FOR UPDATE",
            &[],
        )
        .await
        .unwrap()
        .get(0);

    let (q, mut driver) = checkpoint::queue(3).unwrap();
    let first = submit(&q, SLOW, 1, 1, vec![7]);
    let dependent = submit(&q, SLOW, 1, 2, vec![8]);
    let second = submit(&q, FAST, 1, 1, PAYLOAD.to_vec());
    let blocked = take(&mut driver);
    assert_eq!(blocked.key().actor, SLOW);
    let slow = tokio::spawn(async move {
        let limit = Instant::now() + Duration::from_secs(10);
        let err = a.publish(blocked, limit).await.unwrap_err();
        assert!(a.0.is_none());
        let server_timeout = err
            .get_ref()
            .and_then(|source| source.downcast_ref::<tokio_postgres::Error>())
            .and_then(tokio_postgres::Error::code)
            == Some(&tokio_postgres::error::SqlState::QUERY_CANCELED);
        assert!(
            err.kind() == io::ErrorKind::TimedOut || server_timeout,
            "{err}"
        );
        err.kind()
    });

    // Require the database to confirm an actual lock wait before measuring progress.
    let observer = &b.0.as_ref().unwrap().client;
    timeout_at(deadline(), async {
        loop {
            let waiting: bool = observer
                .query_one(
                    "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
                 WHERE $1::int = ANY(pg_blocking_pids(pid)))",
                    &[&pid],
                )
                .await
                .unwrap()
                .get(0);
            if waiting {
                break;
            }
            assert!(
                !slow.is_finished(),
                "failed before the database observed the blocked update"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();

    let start = Instant::now();
    let key = b.publish(take(&mut driver), deadline()).await.unwrap();
    assert_eq!(
        key,
        Key {
            actor: FAST,
            incarnation: 1,
            version: 1
        }
    );
    assert_eq!(second.await.unwrap(), key);
    assert_eq!(
        b.inspect(FAST, deadline()).await.unwrap().unwrap().snapshot,
        Some((key, PAYLOAD.to_vec()))
    );
    assert!(
        !slow.is_finished(),
        "sibling commit only completed after the stalled lane"
    );
    println!(
        "sibling write and fresh read completed while locked in {:?}",
        start.elapsed()
    );
    // Keep both SLOW slots occupied. Exercise repeated recycling of the
    // third slot against a different row while the first write is stalled.
    let mut samples = Vec::new();
    for version in 1..=64u64 {
        let start = Instant::now();
        let receipt = submit(&q, STREAM, 1, version, version.to_be_bytes().to_vec());
        let written = b.publish(take(&mut driver), deadline()).await.unwrap();
        assert_eq!(
            written,
            Key {
                actor: STREAM,
                incarnation: 1,
                version
            }
        );
        assert_eq!(receipt.await.unwrap(), written);
        samples.push(start.elapsed());
        assert!(
            !slow.is_finished(),
            "sibling stream stalled at version {version}"
        );
    }
    samples.sort_unstable();
    println!(
        "64 sibling commits under lock, p50 {:?}, p95 {:?}, max {:?}",
        samples[31], samples[60], samples[63]
    );
    let kind = slow.await.unwrap();
    println!("locked publication refused with {kind:?}");
    assert!(matches!(first.await, Err(Failure::Unconfirmed(_))));
    assert!(matches!(dependent.await, Err(Failure::Unconfirmed(_))));
    lock.rollback().await.unwrap();

    // Reconcile by advancing the epoch under the row lock. An old writer that
    // is still arriving must never be able to overwrite a newer incarnation.
    let fenced = b.activate(SLOW, 1, deadline()).await.unwrap();
    assert_eq!(fenced.incarnation, 2);
    if let Some((key, body)) = fenced.snapshot {
        assert_eq!(
            key,
            Key {
                actor: SLOW,
                incarnation: 1,
                version: 1
            }
        );
        assert_eq!(body, [7]);
    }
    rejected(SLOW, 1, 1).await;
    rejected(FAST, 1, 1).await;
    rejected(FAST, 1, 3).await;
    assert!(lane().await.activate(FAST, 0, deadline()).await.is_err());
    println!("PASS independent commit, uncertain timeout and sequence fences");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "phase two requires the same cluster after an immediate stop and restart"]
async fn after_crash() {
    let mut db = lane().await;
    let stream = db.inspect(STREAM, deadline()).await.unwrap().unwrap();
    assert_eq!(
        stream.snapshot,
        Some((
            Key {
                actor: STREAM,
                incarnation: 1,
                version: 64
            },
            64u64.to_be_bytes().to_vec()
        ))
    );
    let key = Key {
        actor: FAST,
        incarnation: 1,
        version: 1,
    };
    let snapshot = Some((key, PAYLOAD.to_vec()));
    assert_eq!(
        db.inspect(FAST, deadline()).await.unwrap(),
        Some(Head {
            incarnation: 1,
            snapshot: snapshot.clone()
        })
    );
    let (left, right) = tokio::join!(
        async { lane().await.activate(FAST, 1, deadline()).await },
        async { lane().await.activate(FAST, 1, deadline()).await }
    );
    assert_ne!(left.is_ok(), right.is_ok(), "exactly one activation wins");
    assert_eq!(
        left.or(right).unwrap(),
        Head {
            incarnation: 2,
            snapshot
        }
    );
    rejected(FAST, 1, 2).await;
    let (q, mut driver) = checkpoint::queue(1).unwrap();
    let body = vec![0x5a; MAX_BYTES];
    let abandoned = submit(&q, FAST, 2, 2, body.clone());
    drop(abandoned);
    let confirmed = db.publish(take(&mut driver), deadline()).await.unwrap();
    assert_eq!(
        confirmed,
        Key {
            actor: FAST,
            incarnation: 2,
            version: 2
        }
    );
    assert_eq!(
        lane()
            .await
            .inspect(FAST, deadline())
            .await
            .unwrap()
            .unwrap()
            .snapshot,
        Some((confirmed, body))
    );
    println!("PASS crash recovery, competing supervisors, cancelled waiter and maximum record");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "phase three requires the disposable table to be unlogged"]
async fn reject_unlogged() {
    rejected(FAST, 2, 3).await;
    assert_eq!(
        lane()
            .await
            .inspect(FAST, deadline())
            .await
            .unwrap()
            .unwrap()
            .snapshot
            .unwrap()
            .0
            .version,
        2
    );
}
