//! Two-process actor transport demo (host runtime, not Atto guest code).
//!
//! Demonstrates the P0/P5 host primitives end to end: versioned binary
//! envelopes over TCP, receiver admission into a bounded mailbox, a
//! durable write-ahead log, and idempotent recovery after a crash
//! between the durable write and the reply.
//!
//!   actor_demo server --log PATH [--port PORT] [--crash-after N] [--secret HEX]
//!   actor_demo client --addr 127.0.0.1:PORT --id N --delta D [--secret HEX]
//!
//! With `--secret`, the server requires a valid host-issued signature
//! (P4) on every request and rejects unsigned or wrongly signed frames
//! at admission; the client signs with the same issuer secret.
//!
//! The server replays its log on startup, so a restarted process
//! rebuilds the same total and deduplicates already-committed message
//! ids. `--crash-after N` exits after the Nth durable write but before
//! replying, simulating a kill during a state-changing operation.

use atto_compiler::actor_auth::Issuer;
use atto_compiler::actor_envelope::{decode, encode, Envelope, EnvelopeKind};
use atto_compiler::actor_mailbox::{Admission, Mailbox, MailboxLimits, Message};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!("usage: actor_demo server --log PATH [--port PORT] [--crash-after N]\n       actor_demo client --addr 127.0.0.1:PORT --id N --delta D");
    ExitCode::from(2)
}

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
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
}

impl ServerState {
    fn replay(log: &Path) -> std::io::Result<Self> {
        let mut state = Self { total: 0, seen: HashSet::new(), processed: 0 };
        if let Ok(text) = std::fs::read_to_string(log) {
            for line in text.lines() {
                let mut parts = line.split_whitespace();
                let (Some(id), Some(delta), Some(total)) =
                    (parts.next(), parts.next(), parts.next()) else { continue };
                if let (Ok(id), Ok(delta), Ok(total)) = (id.parse::<u64>(), delta.parse::<i64>(), total.parse::<i64>()) {
                    if state.seen.insert(id) {
                        state.total = total;
                        state.processed += 1;
                        let _ = delta;
                    }
                }
            }
        }
        Ok(state)
    }
}

fn run_server(args: &[String]) -> ExitCode {
    let Some(log) = arg(args, "--log") else { return usage(); };
    let port: u16 = arg(args, "--port").and_then(|v| v.parse().ok()).unwrap_or(0);
    let crash_after: Option<u64> = arg(args, "--crash-after").and_then(|v| v.parse().ok());
    let issuer: Option<Issuer> = arg(args, "--secret").and_then(|v| Issuer::from_hex(v).ok());
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => { eprintln!("bind: {e}"); return ExitCode::from(1); }
    };
    println!("LISTENING {}", listener.local_addr().map(|a| a.port()).unwrap_or(0));
    let _ = std::io::stdout().flush();
    let mut state = match ServerState::replay(Path::new(log)) {
        Ok(s) => s,
        Err(e) => { eprintln!("replay: {e}"); return ExitCode::from(1); }
    };
    let mut mailbox = Mailbox::new(MailboxLimits::new(64, 64 * 1024).unwrap());
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        while let Ok(Some(frame)) = read_frame(&mut stream) {
            let Ok(envelope) = decode(&frame) else { break };
            if envelope.kind != EnvelopeKind::Request || envelope.payload.len() != 8 {
                break;
            }
            // P4: when authentication is enabled, verify the host-issued
            // signature at admission, before the mailbox is touched.
            if let Some(issuer) = &issuer {
                let Some(tag) = &envelope.auth_tag else { break };
                if !issuer.verify(&envelope.sender, envelope.epoch, envelope.message_id, &envelope.payload, tag) {
                    break;
                }
            }
            let message = Message { sender: envelope.sender.clone(), epoch: envelope.epoch, payload: envelope.payload.clone() };
            if mailbox.try_enqueue(message) != Admission::Admitted {
                break;
            }
            let Some(message) = mailbox.dequeue() else { continue };
            let delta = i64::from_le_bytes(message.payload.try_into().unwrap());
            if state.seen.contains(&envelope.message_id) {
                // Duplicate of a committed operation: reply with the
                // current total without applying the delta again.
                let reply = Envelope { kind: EnvelopeKind::Reply, epoch: envelope.epoch, message_id: envelope.message_id, sender: "server".to_string(), payload: state.total.to_le_bytes().to_vec(), auth_tag: None };
                if write_frame(&mut stream, &encode(&reply).unwrap()).is_err() { break; }
                continue;
            }
            state.total = state.total.saturating_add(delta);
            state.processed += 1;
            // Write-ahead: durable before the reply is sent.
            let mut file = match std::fs::OpenOptions::new().create(true).append(true).open(log) {
                Ok(f) => f,
                Err(e) => { eprintln!("log: {e}"); return ExitCode::from(1); }
            };
            if file.write_all(format!("{} {} {}\n", envelope.message_id, delta, state.total).as_bytes()).is_err()
                || file.sync_all().is_err() {
                eprintln!("log write failed");
                return ExitCode::from(1);
            }
            state.seen.insert(envelope.message_id);
            if crash_after == Some(state.processed) {
                // Kill during a state-changing operation: durable, unacked.
                std::process::exit(2);
            }
            let reply = Envelope { kind: EnvelopeKind::Reply, epoch: envelope.epoch, message_id: envelope.message_id, sender: "server".to_string(), payload: state.total.to_le_bytes().to_vec(), auth_tag: None };
            if write_frame(&mut stream, &encode(&reply).unwrap()).is_err() { break; }
        }
    }
    ExitCode::SUCCESS
}

fn run_client(args: &[String]) -> ExitCode {
    let (Some(addr), Some(id), Some(delta)) =
        (arg(args, "--addr"), arg(args, "--id"), arg(args, "--delta")) else { return usage(); };
    let (Ok(id), Ok(delta)) = (id.parse::<u64>(), delta.parse::<i64>()) else { return usage(); };
    let auth_tag = arg(args, "--secret").and_then(|v| Issuer::from_hex(v).ok()).map(|mut issuer| {
        let identity = issuer.issue("client");
        issuer.sign(&identity, 0, id, &delta.to_le_bytes())
    });
    let mut stream = match TcpStream::connect(addr) {
        Ok(s) => s,
        Err(e) => { eprintln!("connect: {e}"); return ExitCode::from(1); }
    };
    let request = Envelope { kind: EnvelopeKind::Request, epoch: 0, message_id: id, sender: "client#1".to_string(), payload: delta.to_le_bytes().to_vec(), auth_tag };
    if write_frame(&mut stream, &encode(&request).unwrap()).is_err() {
        eprintln!("send failed");
        return ExitCode::from(1);
    }
    match read_frame(&mut stream) {
        Ok(Some(frame)) => match decode(&frame) {
            Ok(reply) if reply.payload.len() == 8 => {
                println!("total={}", i64::from_le_bytes(reply.payload.try_into().unwrap()));
                ExitCode::SUCCESS
            }
            _ => { eprintln!("bad reply"); ExitCode::from(1) }
        },
        _ => { eprintln!("no reply"); ExitCode::from(1) }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("server") => run_server(&args[1..]),
        Some("client") => run_client(&args[1..]),
        _ => usage(),
    }
}
