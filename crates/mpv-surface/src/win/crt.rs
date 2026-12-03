//! C runtime file descriptors, for mpv's `fdclose://` URL. mpv reads the descriptor with the CRT's
//! `_read` and closes it with `_close`, so it has to come from the CRT libmpv-2.dll uses: the
//! Universal CRT (`ucrtbase.dll`, through its `api-ms-win-crt-*` imports). Rust links the same
//! DLL by default, so the descriptors below land in the table libmpv reads.

use std::ffi::c_int;
use std::os::windows::io::{AsRawHandle, IntoRawHandle, OwnedHandle};

// A static CRT keeps a descriptor table of its own, which libmpv can't see.
#[cfg(target_feature = "crt-static")]
compile_error!("mpv-surface hands mpv C runtime descriptors (fdclose://): build with the dynamic CRT, as libmpv-2.dll uses.");

/// `_O_RDONLY | _O_BINARY` (fcntl.h): read only, no newline translation.
const READ_BINARY: c_int = 0x8000;

unsafe extern "C" {
    fn _open_osfhandle(handle: isize, flags: c_int) -> c_int;
    fn _close(fd: c_int) -> c_int;
}

/// A CRT descriptor that owns a pipe's read end. Dropping it closes the pipe; [`Self::into_raw_fd`]
/// hands it over instead.
pub struct CrtFd(c_int);

impl CrtFd {
    /// Wraps `pipe` in a descriptor of libmpv's CRT. On failure the pipe is closed.
    pub fn new(pipe: OwnedHandle) -> Result<Self, String> {
        // SAFETY: an open handle this function owns. On success the descriptor owns it (released
        // from `pipe` below); on failure it stays with `pipe`, which closes it.
        let fd = unsafe { _open_osfhandle(pipe.as_raw_handle() as isize, READ_BINARY) };
        if fd < 0 {
            return Err("the C runtime gave the stream's pipe no file descriptor (too many open files?)".into());
        }
        let _owned_by_fd = pipe.into_raw_handle();
        Ok(Self(fd))
    }

    pub fn as_raw_fd(&self) -> c_int {
        self.0
    }

    /// The descriptor, now the caller's to close (mpv's, through `fdclose://`).
    pub fn into_raw_fd(self) -> c_int {
        let fd = self.0;
        std::mem::forget(self);
        fd
    }
}

impl Drop for CrtFd {
    fn drop(&mut self) {
        // SAFETY: a descriptor this value owns, closed once.
        unsafe { _close(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{ErrorKind, Write};

    #[test]
    fn dropping_the_descriptor_closes_the_pipe() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        let fd = CrtFd::new(reader.into()).unwrap();
        assert!(fd.as_raw_fd() >= 0);
        writer.write_all(b"ts").unwrap();
        drop(fd);
        assert_eq!(writer.write_all(b"ts").unwrap_err().kind(), ErrorKind::BrokenPipe);
    }

    #[test]
    fn a_handed_over_descriptor_stays_open_until_its_new_owner_closes_it() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        let fd = CrtFd::new(reader.into()).unwrap().into_raw_fd();
        writer.write_all(b"ts").unwrap();
        // What mpv does at the end of an `fdclose://` file.
        drop(CrtFd(fd));
        assert_eq!(writer.write_all(b"ts").unwrap_err().kind(), ErrorKind::BrokenPipe);
    }

    #[test]
    fn each_pipe_gets_its_own_descriptor() {
        let [(a, _wa), (b, _wb)] = [std::io::pipe().unwrap(), std::io::pipe().unwrap()];
        let (a, b) = (CrtFd::new(a.into()).unwrap(), CrtFd::new(b.into()).unwrap());
        assert_ne!(a.as_raw_fd(), b.as_raw_fd());
    }
}
