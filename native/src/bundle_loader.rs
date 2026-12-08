//! Linux byte-oriented native bundle admission. No execution or ABI claim.
#[cfg(target_os = "linux")]
use crate::bundle_binding;
use std::path::Path;

pub const MAX_OBJECT_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_MAP_BYTES: usize = 16 * 1024 * 1024;

/// Owned, verified bytes. No source path is retained or reopened by this API.
#[derive(Debug)]
pub struct VerifiedBundle {
    object: Vec<u8>,
    source_map: Vec<u8>,
}

impl VerifiedBundle {
    pub fn object(&self) -> &[u8] {
        &self.object
    }

    pub fn source_map(&self) -> &[u8] {
        &self.source_map
    }
}

#[cfg(target_os = "linux")]
pub fn load(path: &Path, expected: &str) -> Result<VerifiedBundle, String> {
    use std::ffi::CStr;
    use std::fs::{File, OpenOptions};
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    fn read_entry(dir: &File, name: &CStr, cap: usize) -> Result<Vec<u8>, String> {
        // Pin the directory entry without opening a device or FIFO for I/O.
        // O_PATH|O_NOFOLLOW pins a symlink itself; metadata rejects it.
        // SAFETY: dir and name remain live through openat; the returned fd,
        // if valid, is newly owned by this function.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        // SAFETY: fd is a successful, newly owned openat descriptor.
        let pinned = unsafe { File::from_raw_fd(fd) };
        let before = pinned.metadata().map_err(|e| e.to_string())?;
        if !before.is_file() {
            return Err("bundle entry must be a regular file".into());
        }
        let len = usize::try_from(before.len()).map_err(|_| "invalid bundle entry length")?;
        if len == 0 || len > cap {
            return Err("bundle entry outside size budget".into());
        }
        // Reopen the pinned inode, never the original directory entry.
        // Linux procfs is required; failure is closed.
        let mut input = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(format!("/proc/self/fd/{}", pinned.as_raw_fd()))
            .map_err(|e| e.to_string())?;
        let opened = input.metadata().map_err(|e| e.to_string())?;
        if !opened.is_file()
            || opened.dev() != before.dev()
            || opened.ino() != before.ino()
            || opened.len() != before.len()
        {
            return Err("bundle entry changed before read".into());
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|e| e.to_string())?;
        bytes.resize(len, 0);
        input.read_exact(&mut bytes).map_err(|e| e.to_string())?;
        if input.read(&mut [0_u8; 1]).map_err(|e| e.to_string())? != 0 {
            return Err("bundle entry grew during read".into());
        }
        Ok(bytes)
    }

    if expected.len() != 64
        || !expected
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid trusted binding digest".into());
    }
    // Ancestor components are selected by the caller. Pin the selected
    // directory and refuse a final symlink; all child names are fixed.
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| e.to_string())?;
    let binding = read_entry(&dir, c"binding.v1", bundle_binding::BINDING_BYTES)?;
    if binding.len() != bundle_binding::BINDING_BYTES || bundle_binding::digest(&binding) != expected
    {
        return Err("untrusted bundle binding".into());
    }
    let object = read_entry(&dir, c"object.o", MAX_OBJECT_BYTES)?;
    let source_map = read_entry(&dir, c"source-map.json", MAX_MAP_BYTES)?;
    if !bundle_binding::verify(&binding, &object, &source_map, expected) {
        return Err("bundle artifact digest mismatch".into());
    }
    Ok(VerifiedBundle { object, source_map })
}

#[cfg(not(target_os = "linux"))]
pub fn load(_path: &Path, _expected: &str) -> Result<VerifiedBundle, String> {
    Err("verified native bundle loading requires Linux procfs and openat".into())
}
