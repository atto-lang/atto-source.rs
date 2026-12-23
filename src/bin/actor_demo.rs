//! Two-process actor transport demo (host runtime, not Atto guest code).
//!
//! Demonstrates the P0/P4/P5/P6 host primitives end to end: versioned
//! binary envelopes over TCP, receiver admission into a bounded
//! mailbox, a durable write-ahead log, idempotent recovery after a
//! crash between the durable write and the reply, host-issued
//! authentication, and distributed deadlines with cancellation.
//!
//!   actor_demo server --log PATH [--port PORT] [--crash-after N]
//!                     [--secret HEX] [--process-delay-ms N]
//!   actor_demo client --addr 127.0.0.1:PORT --id N --delta D
//!                     [--secret HEX] [--ttl-ms N] [--deadline-ms N]
//!   actor_demo client --addr 127.0.0.1:PORT --cancel N [--secret HEX]
//!
//! The server replays its log on startup, so a restarted process
//! rebuilds the same total and deduplicates already-committed message
//! ids. `--crash-after N` exits after the Nth durable write but before
//! replying, simulating a kill during a state-changing operation.
//! With `--secret`, the server requires a valid host-issued signature
//! (P4) on every request. `--process-delay-ms` simulates in-flight
//! work: deadlines are re-checked and cancellations honoured after
//! the delay, before the state change is applied.

use atto_compiler::actor_auth::Issuer;
use atto_compiler::actor_envelope::{
    decode, encode, parse_reject_payload, reject_payload, Envelope, EnvelopeKind,
    REJECT_CAPACITY_BYTES, REJECT_CAPACITY_MESSAGES, REJECT_FUTURE_EPOCH, REJECT_STALE_EPOCH,
};
use atto_compiler::actor_mailbox::{Admission, MailboxLimits, Message, RejectReason, SharedMailbox};

/// Advisory retry delay sent with every `Reject` reply (P7).
const RETRY_AFTER_MS: u32 = 50;
use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn usage() -> ExitCode {
    eprintln!("usage: actor_demo server --log PATH [--port PORT] [--crash-after N] [--secret HEX] [--process-delay-ms N] [--mailbox-capacity N] [--mailbox-bytes N] [--epoch N]\n       actor_demo client --addr 127.0.0.1:PORT --id N --delta D [--secret HEX] [--ttl-ms N] [--deadline-ms N] [--retries N] [--retry-delay-ms N] [--epoch N]\n       actor_demo client --addr 127.0.0.1:PORT --cancel N [--secret HEX]");
    ExitCode::from(2)
}

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn read_frame(stream: &mut TcpStream) -> std::io::Result<Option<Vec<u8>>> {
    let mut len_buf = [0u8; 4];
    match stream.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > atto_compiler::actor_envelope::MAX_FRAME_BYTES {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    Ok(Some(buf))
}

fn write_frame(stream: &mut TcpStream, bytes: &[u8]) -> std::io::Result<()> {
    stream.write_all(&(bytes.len() as u32).to_le_bytes())?;
    stream.write_all(bytes)
}

struct ServerState {
    total: i64,
    seen: HashSet<u64>,
    processed: u64,
    cancelled: HashSet<u64>,
}

impl ServerState {
    fn replay(log: &Path) -> std::io::Result<Self> {
        let mut state = Self { total: 0, seen: HashSet::new(), processed: 0, cancelled: HashSet::new() };
        if let Ok(text) = std::fs::read_to_string(log) {
            for line in text.lines() {
                let mut parts = line.split_whitespace();
                let (Some(id), Some(_delta), Some(total)) =
                    (parts.next(), parts.next(), parts.next()) else { continue };
                if let (Ok(id), Ok(total)) = (id.parse::<u64>(), total.parse::<i64>()) {
                    if state.seen.insert(id) {
                        state.total = total;
                        state.processed += 1;
                    }
                }
            }
        }
        Ok(state)
    }
}

fn reply_envelope(kind: EnvelopeKind, epoch: u64, id: u64, total: i64) -> Envelope {
    Envelope {
        kind, epoch, message_id: id, sender: "server".to_string(),
        payload: total.to_le_bytes().to_vec(), auth_tag: None, deadline_ms: None,
    }
}

fn handle_connection(
    mut stream: TcpStream,
    log: Arc<PathBuf>,
    state: Arc<Mutex<ServerState>>,
    mailbox: Arc<SharedMailbox>,
    issuer: Option<Issuer>,
    crash_after: Option<u64>,
    process_delay_ms: u64,
) {
    while let Ok(Some(frame)) = read_frame(&mut stream) {
        let Ok(envelope) = decode(&frame) else { break };
        // P4: verify the host-issued signature at admission.
        if let Some(issuer) = &issuer {
            let Some(tag) = &envelope.auth_tag else { break };
            if !issuer.verify(&envelope.sender, envelope.epoch, envelope.message_id, &envelope.payload, tag) {
                break;
            }
        }
        match envelope.kind {
            EnvelopeKind::Cancel => {
                let mut guard = state.lock().unwrap();
                guard.cancelled.insert(envelope.message_id);
                let total = guard.total;
                drop(guard);
                let _ = write_frame(&mut stream, &encode(&reply_envelope(EnvelopeKind::Cancel, envelope.epoch, envelope.message_id, total)).unwrap());
            }
            EnvelopeKind::Request if envelope.payload.len() == 8 => {
                // P6: reject expired frames at admission.
                if let Some(deadline) = envelope.deadline_ms {
                    if now_ms() > deadline { break; }
                }
                let message = Message {
                    sender: envelope.sender.clone(), epoch: envelope.epoch,
                    payload: envelope.payload.clone(),
                };
                // P7: admission rejection is a typed reply, not a
                // dropped connection; the sender may retry after the
                // advisory delay. The connection stays open.
                if let Admission::Rejected(reason) = mailbox.try_enqueue(message) {
                    let code = match reason {
                        RejectReason::CapacityMessages => REJECT_CAPACITY_MESSAGES,
                        RejectReason::CapacityBytes => REJECT_CAPACITY_BYTES,
                        RejectReason::StaleEpoch => REJECT_STALE_EPOCH,
                        RejectReason::FutureEpoch => REJECT_FUTURE_EPOCH,
                    };
                    let reject = Envelope {
                        kind: EnvelopeKind::Reject, epoch: envelope.epoch,
                        message_id: envelope.message_id, sender: "server".to_string(),
                        payload: reject_payload(code, RETRY_AFTER_MS),
                        auth_tag: None, deadline_ms: None,
                    };
                    if write_frame(&mut stream, &encode(&reject).unwrap()).is_err() { break; }
                    continue;
                }
                // In-flight work: the message stays queued while the
                // delay elapses, so concurrent senders see real
                // backpressure; deadlines and cancellations are
                // honoured before the state change is applied.
                if process_delay_ms > 0 {
                    std::thread::sleep(Duration::from_millis(process_delay_ms));
                }
                let Some(_message) = mailbox.dequeue() else { break };
                let mut guard = state.lock().unwrap();
                if guard.seen.contains(&envelope.message_id) {
                    // Duplicate of a committed operation: reply with the
                    // current total without applying the delta again.
                    let total = guard.total;
                    drop(guard);
                    let _ = write_frame(&mut stream, &encode(&reply_envelope(EnvelopeKind::Reply, envelope.epoch, envelope.message_id, total)).unwrap());
                    continue;
                }
                if guard.cancelled.remove(&envelope.message_id)
                    || envelope.deadline_ms.is_some_and(|d| now_ms() > d) {
                    let total = guard.total;
                    drop(guard);
                    let _ = write_frame(&mut stream, &encode(&reply_envelope(EnvelopeKind::Cancel, envelope.epoch, envelope.message_id, total)).unwrap());
                    continue;
                }
                let delta = i64::from_le_bytes(envelope.payload.try_into().unwrap());
                guard.total = guard.total.saturating_add(delta);
                guard.processed += 1;
                // Write-ahead: durable before the reply is sent.
                let mut file = match std::fs::OpenOptions::new().create(true).append(true).open(&*log) {
                    Ok(f) => f,
                    Err(_) => return,
                };
                if file.write_all(format!("{} {} {}\n", envelope.message_id, delta, guard.total).as_bytes()).is_err()
                    || file.sync_all().is_err() {
                    return;
                }
                guard.seen.insert(envelope.message_id);
                let total = guard.total;
                let processed = guard.processed;
                drop(guard);
                if crash_after == Some(processed) {
                    // Kill during a state-changing operation: durable, unacked.
                    std::process::exit(2);
                }
                if write_frame(&mut stream, &encode(&reply_envelope(EnvelopeKind::Reply, envelope.epoch, envelope.message_id, total)).unwrap()).is_err() {
                    break;
                }
            }
            _ => break,
        }
    }
}

fn run_server(args: &[String]) -> ExitCode {
    let Some(log) = arg(args, "--log") else { return usage(); };
    let port: u16 = arg(args, "--port").and_then(|v| v.parse().ok()).unwrap_or(0);
    let crash_after: Option<u64> = arg(args, "--crash-after").and_then(|v| v.parse().ok());
    let process_delay_ms: u64 = arg(args, "--process-delay-ms").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mailbox_capacity: usize = arg(args, "--mailbox-capacity").and_then(|v| v.parse().ok()).unwrap_or(64);
    let mailbox_bytes: usize = arg(args, "--mailbox-bytes").and_then(|v| v.parse().ok()).unwrap_or(64 * 1024);
    // Failover: this instance owns the receiver at `epoch`. Fencing the
    // mailbox to it rejects writes stamped with any older (stale-owner)
    // or newer epoch at admission.
    let epoch: u64 = arg(args, "--epoch").and_then(|v| v.parse().ok()).unwrap_or(0);
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => { eprintln!("bind: {e}"); return ExitCode::from(1); }
    };
    println!("LISTENING {}", listener.local_addr().map(|a| a.port()).unwrap_or(0));
    let _ = std::io::stdout().flush();
    let state = match ServerState::replay(Path::new(log)) {
        Ok(s) => Arc::new(Mutex::new(s)),
        Err(e) => { eprintln!("replay: {e}"); return ExitCode::from(1); }
    };
    let mailbox = Arc::new(SharedMailbox::new(
        MailboxLimits::new(mailbox_capacity, mailbox_bytes).unwrap_or(MailboxLimits::new(64, 64 * 1024).unwrap()),
    ));
    if epoch > 0 && mailbox.fence(epoch).is_err() {
        eprintln!("invalid --epoch {epoch}");
        return ExitCode::from(1);
    }
    let log = Arc::new(PathBuf::from(log));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let (state, mailbox, log) = (Arc::clone(&state), Arc::clone(&mailbox), Arc::clone(&log));
        // Issuer is not Clone; rebuild per connection from the secret.
        let issuer = arg(args, "--secret").and_then(|v| Issuer::from_hex(v).ok());
        std::thread::spawn(move || {
            handle_connection(stream, log, state, mailbox, issuer, crash_after, process_delay_ms);
        });
    }
    ExitCode::SUCCESS
}

fn sign(issuer: &mut Issuer, epoch: u64, id: u64, payload: &[u8]) -> [u8; 32] {
    let identity = issuer.issue("client");
    issuer.sign(&identity, epoch, id, payload)
}

fn run_client(args: &[String]) -> ExitCode {
    let Some(addr) = arg(args, "--addr") else { return usage(); };
    let mut stream = match TcpStream::connect(addr) {
        Ok(s) => s,
        Err(e) => { eprintln!("connect: {e}"); return ExitCode::from(1); }
    };
    if let Some(cancel_id) = arg(args, "--cancel").and_then(|v| v.parse::<u64>().ok()) {
        let mut issuer = arg(args, "--secret").and_then(|v| Issuer::from_hex(v).ok());
        let (sender, auth_tag) = match &mut issuer {
            Some(issuer) => ("client#1".to_string(), Some(sign(issuer, 0, cancel_id, &[]))),
            None => ("client".to_string(), None),
        };
        let request = Envelope {
            kind: EnvelopeKind::Cancel, epoch: 0, message_id: cancel_id, sender,
            payload: vec![], auth_tag, deadline_ms: None,
        };
        if write_frame(&mut stream, &encode(&request).unwrap()).is_err() {
            eprintln!("send failed");
            return ExitCode::from(1);
        }
        return match read_frame(&mut stream) {
            Ok(Some(frame)) if decode(&frame).is_ok_and(|r| r.kind == EnvelopeKind::Cancel) => {
                println!("cancelled");
                ExitCode::SUCCESS
            }
            _ => { eprintln!("no cancel ack"); ExitCode::from(1) }
        };
    }
    let (Some(id), Some(delta)) =
        (arg(args, "--id").and_then(|v| v.parse::<u64>().ok()), arg(args, "--delta").and_then(|v| v.parse::<i64>().ok()))
        else { return usage(); };
    let explicit_deadline = arg(args, "--deadline-ms").and_then(|v| v.parse::<u64>().ok());
    let ttl_ms = arg(args, "--ttl-ms").and_then(|v| v.parse::<u64>().ok());
    let retries: u32 = arg(args, "--retries").and_then(|v| v.parse().ok()).unwrap_or(0);
    let retry_delay_ms: u64 = arg(args, "--retry-delay-ms").and_then(|v| v.parse().ok()).unwrap_or(u64::from(RETRY_AFTER_MS));
    // Failover: stamp requests with the epoch of the owner the client
    // believes is current (default 0, the primary).
    let epoch: u64 = arg(args, "--epoch").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut issuer = arg(args, "--secret").and_then(|v| Issuer::from_hex(v).ok());
    let (sender, auth_tag) = match &mut issuer {
        Some(issuer) => ("client#1".to_string(), Some(sign(issuer, epoch, id, &delta.to_le_bytes()))),
        None => ("client".to_string(), None),
    };
    // P7: retry the same message id on a typed Reject, with backoff.
    // Re-sending the same id is safe: the server deduplicates.
    for attempt in 0..=retries {
        let deadline_ms = explicit_deadline.or_else(|| ttl_ms.map(|ttl| now_ms().saturating_add(ttl)));
        let request = Envelope {
            kind: EnvelopeKind::Request, epoch, message_id: id, sender: sender.clone(),
            payload: delta.to_le_bytes().to_vec(), auth_tag, deadline_ms,
        };
        let mut stream = match TcpStream::connect(addr) {
            Ok(s) => s,
            Err(e) => { eprintln!("connect: {e}"); return ExitCode::from(1); }
        };
        if write_frame(&mut stream, &encode(&request).unwrap()).is_err() {
            eprintln!("send failed");
            return ExitCode::from(1);
        }
        match read_frame(&mut stream) {
            Ok(Some(frame)) => match decode(&frame) {
                Ok(reply) if reply.kind == EnvelopeKind::Cancel => {
                    println!("cancelled");
                    return ExitCode::SUCCESS;
                }
                Ok(reply) if reply.kind == EnvelopeKind::Reply && reply.payload.len() == 8 => {
                    println!("total={}", i64::from_le_bytes(reply.payload.try_into().unwrap()));
                    return ExitCode::SUCCESS;
                }
                Ok(reply) if reply.kind == EnvelopeKind::Reject => {
                    let (code, _advisory) = parse_reject_payload(&reply.payload).unwrap_or((u8::MAX, 0));
                    let name = match code {
                        REJECT_CAPACITY_MESSAGES => "capacity_messages",
                        REJECT_CAPACITY_BYTES => "capacity_bytes",
                        REJECT_STALE_EPOCH => "stale_epoch",
                        REJECT_FUTURE_EPOCH => "future_epoch",
                        _ => "unknown",
                    };
                    if attempt < retries {
                        std::thread::sleep(Duration::from_millis(retry_delay_ms));
                        continue;
                    }
                    println!("rejected:{name}");
                    return ExitCode::from(1);
                }
                _ => { eprintln!("bad reply"); return ExitCode::from(1); }
            },
            _ => { eprintln!("no reply"); return ExitCode::from(1); }
        }
    }
    ExitCode::from(1)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("server") => run_server(&args[1..]),
        Some("client") => run_client(&args[1..]),
        _ => usage(),
    }
}
