//! Filesystem crash oracle for standalone qualification binaries only.
//! Never link this blocking coordinator into the native compiler or runtime.
use super::checkpoint::{Driver, Key, MAX_BYTES};
use std::io;
use std::task::{Context, Poll, Waker};

pub fn flush(driver: &mut Driver, root: &std::path::Path, per_actor: bool) {
    let mut cx = Context::from_waker(Waker::noop());
    while let Poll::Ready(Some(request)) = driver.poll_next(&mut cx) {
        let key = request.key();
        let path = per_actor.then(|| root.join(key.actor.to_string()));
        let result = persist_local(path.as_deref().unwrap_or(root), key, request.bytes());
        request.complete(result.map(|_| key));
    }
}

/// Local Unix sink for a trusted, private, pre-provisioned directory.
/// Each key is immutable. Recovery ignores staging files and must validate
/// codec and ownership independently. No latest pointer or distributed CAS.
#[cfg(unix)]
pub fn persist_local(root: &std::path::Path, key: Key, bytes: &[u8]) -> io::Result<()> {
    use std::fs::{self, File, OpenOptions};
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let dir = File::open(root)?;
    let name = format!("{}-{}-{}", key.actor, key.incarnation, key.version);
    let staging = root.join(format!(".{name}.pending"));
    let final_path = root.join(format!("{name}.snapshot"));
    // A stale pending file closes this key until supervisor reconciliation.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staging)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::hard_link(&staging, final_path)?;
        Ok::<_, io::Error>(())
    })();
    let cleanup = fs::remove_file(staging);
    result?;
    cleanup?;
    dir.sync_all()
}
