//! Two independently spawned host processes over TCP: envelope transport,
//! mailbox admission, durable log, and crash-before-ack recovery.
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

fn start_server(log: &str, crash_after: Option<u64>) -> (Child, u16) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_actor_demo"));
    cmd.arg("server").arg("--log").arg(log).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(n) = crash_after { cmd.arg("--crash-after").arg(n.to_string()); }
    let mut child = cmd.spawn().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let port: u16 = line.trim().strip_prefix("LISTENING ").unwrap().trim().parse().unwrap();
    (child, port)
}

fn client(port: u16, id: u64, delta: i64) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_actor_demo"))
        .args(["client", "--addr", &format!("127.0.0.1:{port}"), "--id", &id.to_string(), "--delta", &delta.to_string()])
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
