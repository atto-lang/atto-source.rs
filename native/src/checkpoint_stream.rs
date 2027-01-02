//! Optional transport to a trusted local durability provider. The host
//! transfers a fresh, exclusively owned connection for each request.
//! All I/O is driven by readiness on that connection. The peer must
//! acknowledge only after the entire keyed record is durably committed.
use super::{Key, Request};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;

#[derive(Debug, PartialEq, Eq)]
pub enum Interest {
    Readable,
    Writable,
    Settled,
}

/// Format v1: three big-endian u64s, a big-endian u32 byte length, then
/// the detached bytes. A success reply is exactly the three key fields.
/// Close on failure. Never reuse a connection or retry an uncertain write.
pub struct Transfer {
    request: Option<Request>,
    socket: UnixStream,
    header: [u8; 28],
    written: usize,
    ack: [u8; 24],
    received: usize,
}

impl AsFd for Transfer {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}

impl Transfer {
    pub fn new(request: Request, socket: UnixStream) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        let key = request.key();
        let mut header = [0; 28];
        header[..8].copy_from_slice(&key.actor.to_be_bytes());
        header[8..16].copy_from_slice(&key.incarnation.to_be_bytes());
        header[16..24].copy_from_slice(&key.version.to_be_bytes());
        header[24..].copy_from_slice(&(request.bytes().len() as u32).to_be_bytes());
        Ok(Self {
            request: Some(request),
            socket,
            header,
            written: 0,
            ack: [0; 24],
            received: 0,
        })
    }

    /// Call once on admission and again after the indicated readiness.
    /// Re-arm even after a stale notification. On timeout unregister and
    /// drop the transfer. Its receipt then becomes unconfirmed.
    pub fn advance(&mut self) -> Interest {
        let Some(request) = self.request.as_ref() else {
            return Interest::Settled;
        };
        let total = self.header.len() + request.bytes().len();
        let result = loop {
            let sending = self.written < total;
            let step = if self.written < self.header.len() {
                self.socket.write(&self.header[self.written..])
            } else if sending {
                self.socket
                    .write(&request.bytes()[self.written - self.header.len()..])
            } else {
                self.socket.read(&mut self.ack[self.received..])
            };
            match step {
                Ok(0) if sending => break Err(io::ErrorKind::WriteZero.into()),
                Ok(0) => break Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) if sending => self.written += n,
                Ok(n) => {
                    self.received += n;
                    if self.received == self.ack.len() {
                        break Ok(Key {
                            actor: u64::from_be_bytes(self.ack[..8].try_into().unwrap()),
                            incarnation: u64::from_be_bytes(self.ack[8..16].try_into().unwrap()),
                            version: u64::from_be_bytes(self.ack[16..].try_into().unwrap()),
                        });
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    return if sending {
                        Interest::Writable
                    } else {
                        Interest::Readable
                    };
                }
                Err(err) => break Err(err),
            }
        };
        self.request.take().unwrap().complete(result);
        Interest::Settled
    }
}
