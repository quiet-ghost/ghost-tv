//! The YouTube.js worker process: one Node child speaking JSON lines on stdin/stdout. Replies
//! come back on a reader thread and wake the window; the UI thread only writes small requests.

use crate::Reports;
use crate::protocol::{Envelope, Request, SessionUpdate, WorkerError, WorkerResult};
use rune::Waker;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

pub struct Reply {
    pub id: Option<u64>,
    pub outcome: Result<WorkerResult, WorkerError>,
    pub session_update: Option<SessionUpdate>,
}

pub struct Worker {
    child: Child,
    stdin: ChildStdin,
    next_id: u64,
    replies: mpsc::Receiver<Reply>,
    /// Set as the app ends the worker, so its exit isn't taken for a crash.
    closing: Arc<AtomicBool>,
}

/// `GHOST_TV_WORKER` (the AppImage's `AppRun` sets it), else a debug build's source tree
/// (`sidecars/youtube-worker/dist/main.js`, built with `npm run build`), else where the package
/// puts it. A release build never names the build machine's source tree.
fn script() -> PathBuf {
    #[cfg(debug_assertions)]
    let default = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../sidecars/youtube-worker/dist/main.js"));
    #[cfg(not(debug_assertions))]
    let default = bundled(&std::env::current_exe().unwrap_or_default());
    std::env::var_os("GHOST_TV_WORKER").map_or(default, PathBuf::from)
}

/// The worker in the AppImage's layout: `usr/lib/ghost-tv/youtube-worker/` beside `usr/bin/`.
/// shortcut: Linux's layout only; the Windows package sets `GHOST_TV_WORKER` or adds its own.
#[cfg(any(test, not(debug_assertions)))]
fn bundled(exe: &std::path::Path) -> PathBuf {
    let root = exe.parent().and_then(std::path::Path::parent).unwrap_or(std::path::Path::new(""));
    root.join("lib").join("ghost-tv").join("youtube-worker").join("dist").join("main.js")
}

/// What to do about a missing worker: build it (development), or reinstall (a package).
fn missing(script: &std::path::Path) -> String {
    if cfg!(debug_assertions) {
        format!("The YouTube worker isn't built ({} is missing). Run `npm ci && npm run build` in the project folder.", script.display())
    } else {
        format!("The YouTube worker is missing from this install ({}), so YouTube can't load. Reinstall ghost-tv.", script.display())
    }
}

impl Worker {
    pub fn spawn(waker: Waker, reports: Reports) -> Result<Self, String> {
        let script = script();
        if !script.exists() {
            return Err(missing(&script));
        }
        let mut node = (reports.node)(&script);
        node.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
        let mut child = ghost_sys::spawn_helper(&mut node)
            .map_err(|e| format!("Couldn't start Node.js for the YouTube worker ({e}). Install Node 22.18 or newer."))?;
        let stdin = child.stdin.take().ok_or("the worker has no stdin")?;
        let stdout = child.stdout.take().ok_or("the worker has no stdout")?;
        let (tx, replies) = mpsc::channel();
        let closing = Arc::new(AtomicBool::new(false));
        let closed = closing.clone();
        std::thread::Builder::new()
            .name("yt-worker-read".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    let reply = match serde_json::from_str::<Envelope>(&line) {
                        Ok(env) => Reply {
                            id: env.id.and_then(|id| id.parse().ok()),
                            outcome: match (env.ok, env.result, env.error) {
                                (true, Some(result), _) => Ok(result),
                                (_, _, Some(error)) => Err(error),
                                _ => Err(WorkerError { code: "invalid_reply".into(), message: "The worker sent an empty reply.".into() }),
                            },
                            session_update: env.session_update,
                        },
                        // Never echo the line: it may hold a session cookie.
                        Err(e) => Reply {
                            id: None,
                            outcome: Err(WorkerError { code: "invalid_reply".into(), message: format!("The worker sent a reply this app can't read ({e}).") }),
                            session_update: None,
                        },
                    };
                    if tx.send(reply).is_err() {
                        break;
                    }
                    waker();
                }
                // The app closing ends the worker too: only a stop while it runs is reported.
                if !closed.load(Ordering::Relaxed) {
                    (reports.error)("worker", "The YouTube worker stopped while the app was running", None);
                }
                tx.send(Reply {
                    id: None,
                    outcome: Err(WorkerError { code: "worker_exited".into(), message: "The YouTube worker stopped. Restart the app.".into() }),
                    session_update: None,
                }).ok();
                waker();
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { child, stdin, next_id: 1, replies, closing })
    }

    /// Queues a request. Returns its id, which its reply carries: the worker answers in order,
    /// except a browser import (it can wait on the keyring's prompt), answered when it's done.
    pub fn send(&mut self, request: Request<'_>) -> Result<u64, String> {
        let id = self.reserve();
        self.send_as(id, request)?;
        Ok(id)
    }

    /// An id for a request sent later with [`Worker::send_as`] (a browser import waiting on its
    /// cookie key). Replies are matched by id, and an import's comes whenever it's done anyway.
    pub fn reserve(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Sends `request` as `id`, from [`Worker::reserve`].
    pub fn send_as(&mut self, id: u64, request: Request<'_>) -> Result<(), String> {
        // Cleared when dropped: the line can carry a session cookie or a cookie key. Errors name
        // the method, never the line.
        let line = request.to_line(id)?;
        self.stdin
            .write_all(&line)
            .and_then(|()| self.stdin.flush())
            .map_err(|e| format!("Couldn't send {} to the YouTube worker: {e}", request.method()))
    }

    pub fn drain(&self) -> Vec<Reply> {
        self.replies.try_iter().collect()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Relaxed);
        // On Windows this ends the worker's job, so whatever it started stops with it. On Unix it
        // is SIGTERM, and the kill right after keeps the stop as quick as before: the worker has
        // nothing to clean up, and this runs on the UI thread.
        ghost_sys::terminate(&mut self.child).ok();
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    #[test]
    fn a_release_build_looks_for_the_worker_where_the_appimage_puts_it() {
        assert_eq!(
            super::bundled(Path::new("/tmp/.mount_ghost/usr/bin/ghost-tv")),
            PathBuf::from("/tmp/.mount_ghost/usr/lib/ghost-tv/youtube-worker/dist/main.js")
        );
    }
}
