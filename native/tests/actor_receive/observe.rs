//! Test observer for a compiled, closed one-message application. Withhold
//! both sockets until the process exits. Never dispatch work for the guest.
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn fill(mut stream: &UnixStream) -> io::Result<usize> {
    stream.set_nonblocking(true)?;
    let mut total = 0;
    for block in [&[0u8; 8192][..], &[0u8][..]] {
        loop {
            match stream.write(block) {
                Ok(0) => panic!("socket made no progress"),
                Ok(n) => total += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(total)
}

fn collect(mut stream: UnixStream, padding: usize) -> io::Result<Vec<u8>> {
    stream.set_nonblocking(true)?;
    let mut bytes = Vec::new();
    (&mut stream)
        .take(padding as u64 + 1025)
        .read_to_end(&mut bytes)?;
    assert!(bytes.len() <= padding + 1024);
    assert!(bytes[..padding].iter().all(|b| *b == 0));
    Ok(bytes.split_off(padding))
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let guest = args.next().expect("compiled application");
    let guest = Path::new(&guest);
    let mode = args.next().unwrap_or_default().into_string().expect("mode");
    if mode == "--bench" {
        return benchmark(guest);
    }
    observe(guest, &mode, false).map(|_| ())
}

// Rotate the starting condition so that drift in launch costs affects
// all three series. Only time spawn through observed exit, never setup
// or transcript collection. Every launch still has to pass its oracle.
fn benchmark(guest: &Path) -> io::Result<()> {
    const MODES: [&str; 3] = ["writable", "full-output", "full-trace"];
    const WARMUP: usize = 10;
    const SAMPLES: usize = 200;
    let mut times = MODES.map(|_| Vec::with_capacity(SAMPLES));
    for round in 0..WARMUP + SAMPLES {
        for offset in 0..MODES.len() {
            let i = (round + offset) % MODES.len();
            let elapsed = observe(guest, MODES[i], true)?;
            if round >= WARMUP {
                times[i].push(elapsed.as_micros());
            }
        }
    }
    for (mode, mut series) in MODES.into_iter().zip(times) {
        series.sort_unstable();
        let percentile = |p: usize| series[(SAMPLES * p).div_ceil(100) - 1];
        println!(
            "spawn-exit {mode} n={SAMPLES} p50_us={} p95_us={} max_us={}",
            percentile(50),
            percentile(95),
            percentile(100)
        );
    }
    Ok(())
}

fn observe(guest: &Path, mode: &str, timing: bool) -> io::Result<Duration> {
    let denial = mode.strip_prefix("deny-");
    // The serial counter fixture, two turns that print 7 and 42.
    let counter = mode.strip_prefix("counter-");
    let mode = denial.or(counter).unwrap_or(mode);
    let (out, sender) = UnixStream::pair()?;
    let (events, trace) = UnixStream::pair()?;
    let out = (mode != "closed-output").then_some(out);
    let events = (mode != "closed-trace").then_some(events);
    let output_full = mode == "full-output" || mode == "blocking-output";
    let trace_full = mode == "full-trace" || mode == "blocking-trace";
    let out_padding = if output_full { fill(&sender)? } else { 0 };
    let trace_padding = if trace_full { fill(&trace)? } else { 0 };
    // A blocking descriptor must be rejected before issuing any send.
    sender.set_nonblocking(mode != "blocking-output" && mode != "writable-blocking-output")?;
    trace.set_nonblocking(mode != "blocking-trace" && mode != "writable-blocking-trace")?;
    let sink = if mode == "inherit-output" {
        drop(sender);
        Stdio::inherit()
    } else if mode == "unsupported" {
        drop(sender);
        Stdio::null()
    } else {
        Stdio::from(OwnedFd::from(sender))
    };
    let mut command = Command::new(guest);
    command
        .env("ATTO_TRACE_ONE", "1")
        .stdout(sink)
        .stderr(OwnedFd::from(trace));
    let start = Instant::now();
    let mut child = command.spawn()?;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() >= Duration::from_secs(3) {
            let _ = child.kill();
            child.wait()?;
            panic!("guest waited for a consumer in mode {mode:?}");
        }
        if timing {
            std::thread::yield_now();
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let elapsed = start.elapsed();
    drop(command); // Release the parent's copies of the child endpoints before reading.
    let output = out
        .map(|s| collect(s, out_padding))
        .transpose()?
        .unwrap_or_default();
    let events = events
        .map(|s| collect(s, trace_padding))
        .transpose()?
        .unwrap_or_default();
    if denial.is_some() {
        assert_eq!(status.code(), Some(1));
        assert!(output.is_empty());
        assert!(matches!(
            mode,
            "full-trace" | "blocking-trace" | "closed-trace" | "writable-blocking-trace"
        ));
        assert!(events.is_empty());
    } else if counter.is_some() {
        if output_full || mode == "closed-output" || mode == "writable-blocking-output" {
            assert_eq!(status.code(), Some(1));
            assert!(output.is_empty());
            assert_eq!(events, b"ready Serial\nsent\n");
        } else {
            assert!(trace_full || mode == "closed-trace" || mode == "writable-blocking-trace");
            assert!(status.success());
            assert_eq!(output, b"742");
            assert!(events.is_empty());
        }
    } else if mode == "inherit-output" {
        assert_eq!(status.code(), Some(1));
        assert_eq!(events, b"ready Concurrent\nsent\nfailed\n");
    } else if output_full
        || mode == "unsupported"
        || mode == "closed-output"
        || mode == "writable-blocking-output"
    {
        assert_eq!(status.code(), Some(1));
        assert!(output.is_empty());
        assert_eq!(
            events,
            b"ready Concurrent\nready Concurrent\nsent\nsent\nfailed\nfailed\n"
        );
    } else if trace_full || mode == "closed-trace" || mode == "writable-blocking-trace" {
        assert!(status.success());
        assert_eq!(output, b"42");
        assert!(events.is_empty());
    } else if mode == "writable" {
        assert!(status.success());
        assert_eq!(output, b"42");
        assert_eq!(
            events,
            b"ready Concurrent\nready Concurrent\nsent\nsent\noutput\ndone\ndone\n"
        );
    } else {
        assert!(mode.is_empty());
        // Preserve failures and their diagnostic transcripts for the shell oracle.
        io::stdout().write_all(&output)?;
        io::stderr().write_all(&events)?;
        if !status.success() {
            std::process::exit(status.code().expect("guest terminated by signal"));
        }
    }
    Ok(elapsed)
}
