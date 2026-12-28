//! Following one or more open directories with Linux inotify so external
//! edits appear automatically without polling or a manual refresh.

use std::collections::HashSet;
use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use async_io::{Async, Timer};
use futures_lite::future;

/// Coalesces bursts of filesystem writes (such as extraction or batch saves).
const SETTLE: Duration = Duration::from_millis(150);
/// Upper bound on coalescing so steady streams of writes still show progress.
const MAX_COALESCE: Duration = Duration::from_millis(800);

const EVENTS: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_CLOSE_WRITE
    | libc::IN_ATTRIB
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;

pub struct FolderWatch {
    inotify: Async<OwnedFd>,
}

impl FolderWatch {
    pub fn new(folders: &[PathBuf]) -> io::Result<Self> {
        // SAFETY: inotify_init1 takes flags only and returns a fresh fd.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fd is a fresh descriptor owned only here.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut seen = HashSet::new();
        let mut added = 0usize;
        for folder in folders {
            if !folder.is_dir() || !seen.insert(folder) {
                continue;
            }
            let Ok(path) = CString::new(folder.as_os_str().as_bytes()) else {
                continue;
            };
            // SAFETY: path is NUL-terminated and outlives the call.
            let wd = unsafe { libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), EVENTS) };
            if wd >= 0 {
                added += 1;
            }
        }
        if added == 0 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no existing directories to watch",
            ));
        }
        Ok(Self {
            inotify: Async::new(fd)?,
        })
    }

    /// Waits until any watched directory changes and the burst settles.
    pub async fn changed(&mut self) -> io::Result<()> {
        self.drain().await?;
        let now = Instant::now();
        let deadline = now + MAX_COALESCE;
        let mut settled = (now + SETTLE).min(deadline);
        loop {
            let next = future::or(async { Some(self.drain().await) }, async {
                Timer::at(settled).await;
                None
            });
            match next.await {
                None => return Ok(()),
                Some(Ok(())) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return Ok(());
                    }
                    settled = (now + SETTLE).min(deadline);
                }
                Some(Err(error)) => return Err(error),
            }
        }
    }

    async fn drain(&mut self) -> io::Result<()> {
        let mut buf = [0u8; 4096];
        self.inotify
            .read_with(|fd| {
                // SAFETY: buf is valid for buf.len() bytes.
                let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                usize::try_from(n).map_err(|_| io::Error::last_os_error())
            })
            .await?;
        // Drain any remaining queued events so bursts settle cleanly.
        loop {
            // SAFETY: buf is valid for buf.len() bytes on a nonblocking inotify fd.
            let n = unsafe {
                libc::read(
                    self.inotify.get_ref().as_raw_fd(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                )
            };
            if n <= 0 {
                break;
            }
        }
        Ok(())
    }
}
