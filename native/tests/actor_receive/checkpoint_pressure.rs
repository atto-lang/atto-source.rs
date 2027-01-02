//! Drive both compiled counter continuations against real nonblocking sockets.
//! A controlled peer supplies receipts. This measures progress, not disk durability.
use super::*;
use checkpoint::stream::{Interest, Transfer};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::task::Waker;

fn take(driver: &mut checkpoint::Driver) -> checkpoint::Request {
    let Poll::Ready(Some(request)) = driver.poll_next(&mut Context::from_waker(Waker::noop()))
    else {
        panic!("expected an eligible request")
    };
    request
}

pub fn run(op: i64) -> io::Result<()> {
    let (queue, mut driver) = checkpoint::queue(2)?;
    let a = FrameDispatcher::<(), 1>::new(11, 1, Mode::Serial, 1, 0).unwrap();
    let b = FrameDispatcher::<(), 1>::new(12, 1, Mode::Serial, 1, 0).unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let stage = |input| {
        let (pc, value) = step(0, 0, input);
        assert_eq!(pc, 1);
        Ok((1, value.to_be_bytes().to_vec()))
    };
    let mut first = Box::pin(a.checkpoint(&queue, None, || stage(17)));
    let mut second = Box::pin(b.checkpoint(&queue, None, || stage(42)));
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert!(second.as_mut().poll(&mut cx).is_pending());

    // Fill A to would-block and leave the reader parked until B has replied.
    let (mut tx, mut stalled) = UnixStream::pair()?;
    tx.set_nonblocking(true)?;
    stalled.set_nonblocking(true)?;
    let mut padding = 0;
    for bytes in [&[0u8; 8192][..], &[0u8][..]] {
        loop {
            match tx.write(bytes) {
                Ok(0) => panic!("no progress"),
                Ok(n) => padding += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
    }
    let mut blocked = Transfer::new(take(&mut driver), tx)?;
    assert_eq!(blocked.advance(), Interest::Writable);
    assert_eq!(blocked.advance(), Interest::Writable); // stale readiness
    let (tx, mut peer) = UnixStream::pair()?;
    peer.set_nonblocking(true)?;
    let mut other = Transfer::new(take(&mut driver), tx)?;
    assert_eq!(other.advance(), Interest::Readable);
    let mut record = [0; 36];
    peer.read_exact(&mut record)?;
    assert_eq!(&record[..8], &12u64.to_be_bytes());
    assert_eq!(&record[8..16], &1u64.to_be_bytes());
    assert_eq!(&record[16..24], &1u64.to_be_bytes());
    assert_eq!(&record[24..28], &8u32.to_be_bytes());
    assert_eq!(&record[28..], &(42 * op).to_be_bytes());
    assert_eq!(peer.write(&record[..11])?, 11);
    assert_eq!(other.advance(), Interest::Readable);
    assert!(second.as_mut().poll(&mut cx).is_pending());
    assert_eq!(peer.write(&record[11..24])?, 13);
    assert_eq!(other.advance(), Interest::Settled);
    assert_eq!(other.advance(), Interest::Settled);
    assert!(matches!(second.as_mut().poll(&mut cx), Poll::Ready(Ok(k)) if k.actor == 12));
    let value = i64::from_be_bytes(record[28..].try_into().unwrap());
    assert_eq!(step(1, value, 42), (0, 42 * op));
    assert!(first.as_mut().poll(&mut cx).is_pending());

    // Drain A, then submit B's receipt to A. No stale acknowledgement may resume A.
    stalled.read_exact(&mut vec![0; padding])?;
    assert_eq!(blocked.advance(), Interest::Readable);
    let mut original = [0; 36];
    stalled.read_exact(&mut original)?;
    assert_eq!(&original[..8], &11u64.to_be_bytes());
    assert_eq!(&original[28..], &(17 * op).to_be_bytes());
    assert_eq!(stalled.write(&record[..24])?, 24);
    assert_eq!(blocked.advance(), Interest::Settled);
    assert!(matches!(
        first.as_mut().poll(&mut cx),
        Poll::Ready(Err(checkpoint::Failure::Unconfirmed(_)))
    ));
    println!("PASS checkpoint sibling progress, fragmented reply and stale key rejection");
    Ok(())
}
