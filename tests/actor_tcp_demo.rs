//! Two independently spawned host processes over TCP: envelope transport,
//! mailbox admission, durable log, and crash-before-ack recovery.
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

fn start_server(log: &str, crash_after: Option<u64>) -> (Child, u16) {
    start_server_secret(log, crash_after, None)
}

fn start_server_secret(log: &str, crash_after: Option<u64>, secret: Option<&str>) -> (Child, u16) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_actor_demo"));
    cmd.arg("server").arg("--log").arg(log).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(n) = crash_after { cmd.arg("--crash-after").arg(n.to_string()); }
    if let Some(s) = secret { cmd.arg("--secret").arg(s); }
    let mut child = cmd.spawn().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let port: u16 = line.trim().strip_prefix("LISTENING ").unwrap().trim().parse().unwrap();
    (child, port)
}

fn client(port: u16, id: u64, delta: i64) -> std::process::Output {
    client_secret(port, id, delta, None)
}

fn client_secret(port: u16, id: u64, delta: i64, secret: Option<&str>) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_actor_demo"));
    cmd.args(["client", "--addr", &format!("127.0.0.1:{port}"), "--id", &id.to_string(), "--delta", &delta.to_string()]);
    if let Some(s) = secret { cmd.arg("--secret").arg(s); }
    cmd.output().unwrap()
}

fn start_server_delay(log: &str, delay_ms: u64) -> (Child, u16) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_actor_demo"));
    cmd.arg("server").arg("--log").arg(log)
        .arg("--process-delay-ms").arg(delay_ms.to_string())
        .stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let port: u16 = line.trim().strip_prefix("LISTENING ").unwrap().trim().parse().unwrap();
    (child, port)
}

fn client_deadline(port: u16, id: u64, delta: i64, deadline_ms: u64) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_actor_demo"))
        .args(["client", "--addr", &format!("127.0.0.1:{port}"), "--id", &id.to_string(),
               "--delta", &delta.to_string(), "--deadline-ms", &deadline_ms.to_string()])
        .output().unwrap()
}

fn client_ttl(port: u16, id: u64, delta: i64, ttl_ms: u64) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_actor_demo"))
        .args(["client", "--addr", &format!("127.0.0.1:{port}"), "--id", &id.to_string(),
               "--delta", &delta.to_string(), "--ttl-ms", &ttl_ms.to_string()])
        .output().unwrap()
}

fn client_cancel(port: u16, id: u64) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_actor_demo"))
        .args(["client", "--addr", &format!("127.0.0.1:{port}"), "--cancel", &id.to_string()])
        .output().unwrap()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

fn start_server_capacity(log: &str, capacity: usize, delay_ms: u64) -> (Child, u16) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_actor_demo"));
    cmd.arg("server").arg("--log").arg(log)
        .arg("--process-delay-ms").arg(delay_ms.to_string())
        .arg("--mailbox-capacity").arg(capacity.to_string())
        .stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let port: u16 = line.trim().strip_prefix("LISTENING ").unwrap().trim().parse().unwrap();
    (child, port)
}

fn client_retry(port: u16, id: u64, delta: i64, retries: u32, retry_delay_ms: u64) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_actor_demo"))
        .args(["client", "--addr", &format!("127.0.0.1:{port}"), "--id", &id.to_string(),
               "--delta", &delta.to_string(), "--retries", &retries.to_string(),
               "--retry-delay-ms", &retry_delay_ms.to_string()])
        .output().unwrap()
}

#[test]
fn two_processes_transfer_state_over_tcp() {
    let log = std::env::temp_dir().join(format!("atto-demo-{}-basic.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let (mut server, port) = start_server(log.to_str().unwrap(), None);
    assert_eq!(String::from_utf8_lossy(&client(port, 1, 21).stdout), "total=21\n");
    assert_eq!(String::from_utf8_lossy(&client(port, 2, 21).stdout), "total=42\n");
    // Duplicate id is deduplicated, not double-applied.
    assert_eq!(String::from_utf8_lossy(&client(port, 2, 21).stdout), "total=42\n");
    server.kill().unwrap();
    let _ = std::fs::remove_file(&log);
}

#[test]
fn kill_during_state_change_recovers_from_durable_log() {
    let log = std::env::temp_dir().join(format!("atto-demo-{}-crash.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let (mut server, port) = start_server(log.to_str().unwrap(), Some(1));
    // First operation is durable but unacked: the client sees no reply.
    let out = client(port, 1, 10);
    assert!(!out.status.success());
    // Server crashed after the durable write.
    let status = server.wait().unwrap();
    assert_eq!(status.code(), Some(2));
    // Restart: replay rebuilds total=10 and deduplicates id 1 on resend.
    let (mut server, port) = start_server(log.to_str().unwrap(), None);
    assert_eq!(String::from_utf8_lossy(&client(port, 1, 10).stdout), "total=10\n");
    assert_eq!(String::from_utf8_lossy(&client(port, 2, 5).stdout), "total=15\n");
    server.kill().unwrap();
    let _ = std::fs::remove_file(&log);
}

#[test]
fn authenticated_transport_rejects_unsigned_and_wrong_secret() {
    const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const WRONG: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
    let log = std::env::temp_dir().join(format!("atto-demo-{}-auth.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let (mut server, port) = start_server_secret(log.to_str().unwrap(), None, Some(SECRET));
    // Unsigned and wrongly signed requests get no reply and change no state.
    assert!(!client(port, 1, 10).status.success());
    assert!(!client_secret(port, 1, 10, Some(WRONG)).status.success());
    // Correctly signed request is admitted and applied exactly once.
    assert_eq!(String::from_utf8_lossy(&client_secret(port, 1, 10, Some(SECRET)).stdout), "total=10\n");
    assert_eq!(String::from_utf8_lossy(&client_secret(port, 1, 10, Some(SECRET)).stdout), "total=10\n");
    server.kill().unwrap();
    let _ = std::fs::remove_file(&log);
}

#[test]
fn expired_deadline_rejected_at_admission() {
    let log = std::env::temp_dir().join(format!("atto-demo-{}-expired.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let (mut server, port) = start_server(log.to_str().unwrap(), None);
    // Deadline already in the past: no reply, no state change.
    assert!(!client_deadline(port, 1, 10, now_ms().saturating_sub(1_000)).status.success());
    // A fresh request applies from zero, proving the expired one was dropped.
    assert_eq!(String::from_utf8_lossy(&client(port, 2, 7).stdout), "total=7\n");
    server.kill().unwrap();
    let _ = std::fs::remove_file(&log);
}

#[test]
fn deadline_expiry_during_processing_cancels_before_apply() {
    let log = std::env::temp_dir().join(format!("atto-demo-{}-expiry.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let (mut server, port) = start_server_delay(log.to_str().unwrap(), 300);
    // TTL expires during the 300 ms in-flight delay: re-checked before apply.
    let out = client_ttl(port, 1, 10, 50);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "cancelled\n");
    // State unchanged: the next request starts from zero.
    assert_eq!(String::from_utf8_lossy(&client(port, 2, 5).stdout), "total=5\n");
    server.kill().unwrap();
    let _ = std::fs::remove_file(&log);
}

#[test]
fn cancel_in_flight_work_prevents_state_change() {
    let log = std::env::temp_dir().join(format!("atto-demo-{}-cancel.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let (mut server, port) = start_server_delay(log.to_str().unwrap(), 400);
    let request = std::thread::spawn(move || client(port, 1, 10));
    std::thread::sleep(std::time::Duration::from_millis(100));
    let ack = client_cancel(port, 1);
    assert!(ack.status.success());
    assert_eq!(String::from_utf8_lossy(&ack.stdout), "cancelled\n");
    let out = request.join().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "cancelled\n");
    // The cancelled operation never applied.
    assert_eq!(String::from_utf8_lossy(&client(port, 2, 3).stdout), "total=3\n");
    server.kill().unwrap();
    let _ = std::fs::remove_file(&log);
}

#[test]
fn backpressure_rejection_is_typed_and_state_unchanged() {
    let log = std::env::temp_dir().join(format!("atto-demo-{}-pressure.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let (mut server, port) = start_server_capacity(log.to_str().unwrap(), 1, 400);
    // First request occupies the single mailbox slot for 400 ms.
    let first = std::thread::spawn(move || client(port, 1, 10));
    std::thread::sleep(std::time::Duration::from_millis(100));
    // Second request is rejected with a typed reason, not a dropped socket.
    let out = client(port, 2, 20);
    assert!(!out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "rejected:capacity_messages\n");
    assert_eq!(String::from_utf8_lossy(&first.join().unwrap().stdout), "total=10\n");
    // The rejected delta never applied.
    assert_eq!(String::from_utf8_lossy(&client(port, 3, 5).stdout), "total=15\n");
    server.kill().unwrap();
    let _ = std::fs::remove_file(&log);
}

#[test]
fn client_retries_after_rejection_and_applies_once() {
    let log = std::env::temp_dir().join(format!("atto-demo-{}-retry.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let (mut server, port) = start_server_capacity(log.to_str().unwrap(), 1, 400);
    let first = std::thread::spawn(move || client(port, 1, 10));
    std::thread::sleep(std::time::Duration::from_millis(100));
    // Attempts at ~100 ms and ~300 ms are rejected; the third, at
    // ~500 ms, lands after the first request drains the mailbox.
    let out = client_retry(port, 2, 20, 3, 200);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "total=30\n");
    assert_eq!(String::from_utf8_lossy(&first.join().unwrap().stdout), "total=10\n");
    // Resending id 2 is deduplicated, not double-applied.
    assert_eq!(String::from_utf8_lossy(&client(port, 2, 20).stdout), "total=30\n");
    server.kill().unwrap();
    let _ = std::fs::remove_file(&log);
}

fn start_server_epoch(log: &str, epoch: u64) -> (Child, u16) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_actor_demo"));
    cmd.arg("server").arg("--log").arg(log).arg("--epoch").arg(epoch.to_string())
        .stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let port: u16 = line.trim().strip_prefix("LISTENING ").unwrap().trim().parse().unwrap();
    (child, port)
}

fn client_epoch(port: u16, id: u64, delta: i64, epoch: u64) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_actor_demo"))
        .args(["client", "--addr", &format!("127.0.0.1:{port}"), "--id", &id.to_string(),
               "--delta", &delta.to_string(), "--epoch", &epoch.to_string()])
        .output().unwrap()
}

#[test]
fn failover_standby_takes_over_after_primary_killed() {
    let log = std::env::temp_dir().join(format!("atto-demo-{}-failover.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    // Primary owns epoch 0 and commits one operation.
    let (mut primary, port) = start_server_epoch(log.to_str().unwrap(), 0);
    assert_eq!(String::from_utf8_lossy(&client_epoch(port, 1, 10, 0).stdout), "total=10\n");
    // Kill the primary; the standby (epoch 1) takes over the same log.
    primary.kill().unwrap();
    let _ = primary.wait();
    let (mut standby, port) = start_server_epoch(log.to_str().unwrap(), 1);
    // Replay rebuilt total=10 and deduplicates the committed id 1.
    assert_eq!(String::from_utf8_lossy(&client_epoch(port, 1, 10, 1).stdout), "total=10\n");
    // New work under the standby's epoch applies on top of replayed state.
    assert_eq!(String::from_utf8_lossy(&client_epoch(port, 2, 5, 1).stdout), "total=15\n");
    // A stale-owner write stamped with the old epoch is fenced out.
    let stale = client_epoch(port, 3, 100, 0);
    assert!(!stale.status.success());
    assert_eq!(String::from_utf8_lossy(&stale.stdout), "rejected:stale_epoch\n");
    // And the fenced write changed nothing.
    assert_eq!(String::from_utf8_lossy(&client_epoch(port, 4, 1, 1).stdout), "total=16\n");
    standby.kill().unwrap();
    let _ = std::fs::remove_file(&log);
}
