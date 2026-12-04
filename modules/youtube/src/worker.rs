//! The YouTube.js worker process: one child (Node and the bundle, or the compiled worker on
//! Windows) speaking JSON lines on stdin/stdout. Replies come back on a reader thread and wake the
//! window; the UI thread only writes small requests.

use crate::Reports;
use crate::protocol::{Envelope, Request, SessionUpdate, WorkerError, WorkerResult};
use rune::Waker;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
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

/// The compiled worker's file name (`npm run build:exe`), beside `ghost-tv.exe` in a Windows install.
pub const COMPILED_NAME: &str = "ghost-tv-youtube-worker.exe";

/// What runs the YouTube worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerProgram {
    /// The bundle's `main.js` (`npm run build`), run with Node.
    Script(PathBuf),
    /// The worker compiled with Bun's runtime (`npm run build:exe`), run as it is.
    Compiled(PathBuf),
}

impl WorkerProgram {
    pub fn path(&self) -> &Path {
        match self {
            Self::Script(path) | Self::Compiled(path) => path,
        }
    }

    /// What `GHOST_TV_WORKER` names: an `.exe` is compiled; anything else, an extensionless file
    /// too, is a script for Node, as every override was before the compiled worker.
    fn named(path: PathBuf) -> Self {
        if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) { Self::Compiled(path) } else { Self::Script(path) }
    }
}

/// The worker to run: `GHOST_TV_WORKER` (the AppImage's `AppRun` sets it), else a debug build's
/// source tree (`sidecars/youtube-worker/dist/main.js`, built with `npm run build`), else where
/// the package puts it. A release build never names the build machine's source tree.
fn locate() -> Result<WorkerProgram, String> {
    if let Some(program) = overridden(std::env::var_os("GHOST_TV_WORKER"))? {
        return Ok(program);
    }
    #[cfg(debug_assertions)]
    let found = Some(WorkerProgram::Script(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../sidecars/youtube-worker/dist/main.js"))));
    #[cfg(not(debug_assertions))]
    let found = std::env::current_exe().ok().and_then(|exe| installed(&exe, cfg!(windows)));
    found.ok_or_else(|| {
        "The YouTube worker couldn't be located (ghost-tv couldn't tell where it is installed), so YouTube can't load; the rest of the app still works. Reinstall ghost-tv.".to_owned()
    })
}

/// `GHOST_TV_WORKER`'s worker, made absolute so it never depends on where the app was started or
/// on `PATH`; none when it's unset or empty.
fn overridden(value: Option<std::ffi::OsString>) -> Result<Option<WorkerProgram>, String> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let path = std::path::absolute(&value).map_err(|e| {
        format!(
            "GHOST_TV_WORKER ({}) isn't a path the YouTube worker can run from ({e}), so YouTube can't load; the rest of the app still works. Set it to the worker's full path, or unset it.",
            value.to_string_lossy()
        )
    })?;
    Ok(Some(WorkerProgram::named(path)))
}

/// A release build's worker beside the app `exe` (an absolute path): on Windows the compiled one
/// in the same folder; elsewhere the AppImage's layout, `usr/lib/ghost-tv/youtube-worker/dist/main.js`
/// beside `usr/bin/`.
#[cfg(any(test, not(debug_assertions)))]
fn installed(exe: &Path, windows: bool) -> Option<WorkerProgram> {
    if !exe.is_absolute() {
        return None;
    }
    if windows {
        return Some(WorkerProgram::Compiled(exe.with_file_name(COMPILED_NAME)));
    }
    let root = exe.parent().and_then(Path::parent)?;
    Some(WorkerProgram::Script(root.join("lib").join("ghost-tv").join("youtube-worker").join("dist").join("main.js")))
}

/// What to do about a missing worker: build it (development), or reinstall (a package).
fn missing(program: &WorkerProgram) -> String {
    let path = program.path().display();
    if cfg!(debug_assertions) {
        let build = match program {
            WorkerProgram::Script(_) => "npm ci && npm run build",
            WorkerProgram::Compiled(_) => "npm ci && npm run build:exe",
        };
        format!("The YouTube worker isn't built ({path} is missing). Run `{build}` in the project folder.")
    } else {
        format!("The YouTube worker is missing from this install ({path}), so YouTube can't load; the rest of the app still works. Reinstall ghost-tv.")
    }
}

/// Why the worker didn't start, and what to do.
fn unstarted(program: &WorkerProgram, error: &std::io::Error) -> String {
    match program {
        WorkerProgram::Script(_) => format!("Couldn't start Node.js for the YouTube worker ({error}). Install Node 22.18 or newer."),
        WorkerProgram::Compiled(path) => format!(
            "Couldn't start the YouTube worker ({}: {error}), so YouTube can't load; the rest of the app still works. Reinstall ghost-tv.",
            path.display()
        ),
    }
}

impl Worker {
    pub fn spawn(waker: Waker, reports: Reports) -> Result<Self, String> {
        let program = locate()?;
        if !program.path().exists() {
            return Err(missing(&program));
        }
        let mut command = (reports.command)(&program);
        if let WorkerProgram::Compiled(path) = &program
            && let Some(folder) = path.parent()
        {
            // Its stack frames name sources relatively (src/…ts): Sentry's context lines must not
            // find a file of that name wherever the app was started.
            command.current_dir(folder);
        }
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
        let mut child = ghost_sys::spawn_helper(&mut command).map_err(|e| unstarted(&program, &e))?;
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
    use super::{COMPILED_NAME, WorkerProgram};
    use std::path::{Path, PathBuf};

    #[test]
    fn a_release_build_looks_for_the_worker_where_the_appimage_puts_it() {
        let mount = std::env::temp_dir().join(".mount_ghost").join("usr");
        assert_eq!(
            super::installed(&mount.join("bin").join("ghost-tv"), false),
            Some(WorkerProgram::Script(mount.join("lib").join("ghost-tv").join("youtube-worker").join("dist").join("main.js")))
        );
    }

    #[test]
    fn a_windows_release_runs_only_the_compiled_worker_beside_the_app() {
        let folder = std::env::temp_dir().join("Programs").join("ghost-tv");
        assert_eq!(super::installed(&folder.join("ghost-tv.exe"), true), Some(WorkerProgram::Compiled(folder.join(COMPILED_NAME))));
    }

    #[test]
    fn a_release_build_that_cant_tell_where_it_is_looks_nowhere() {
        for windows in [true, false] {
            assert_eq!(super::installed(Path::new(""), windows), None, "never a bare name in the current folder or on PATH");
            assert_eq!(super::installed(Path::new("ghost-tv.exe"), windows), None);
        }
        assert_eq!(super::installed(Path::new("/ghost-tv"), false), None, "no folder above the binary's");
    }

    #[test]
    fn an_unset_or_empty_override_is_no_override() {
        assert_eq!(super::overridden(None), Ok(None));
        assert_eq!(super::overridden(Some("".into())), Ok(None));
    }

    #[test]
    fn a_relative_override_is_made_absolute() {
        let Ok(Some(program)) = super::overridden(Some("dist/main.js".into())) else {
            panic!("a relative override should be taken");
        };
        assert!(program.path().is_absolute(), "{program:?}");
        assert!(program.path().ends_with(Path::new("dist").join("main.js")), "{program:?}");
        let absolute = std::env::temp_dir().join("w").join("main.js");
        assert_eq!(super::overridden(Some(absolute.clone().into())), Ok(Some(WorkerProgram::Script(absolute))));
    }

    #[test]
    fn the_override_runs_scripts_and_extensionless_files_with_node_and_an_exe_as_it_is() {
        for script in ["/w/dist/main.js", "/w/dist/main.MJS", "/w/dist/main.cjs", "/w/bin/worker"] {
            assert_eq!(WorkerProgram::named(PathBuf::from(script)), WorkerProgram::Script(PathBuf::from(script)));
        }
        for compiled in ["C:/w/ghost-tv-youtube-worker.exe", "C:/w/WORKER.EXE"] {
            assert_eq!(WorkerProgram::named(PathBuf::from(compiled)), WorkerProgram::Compiled(PathBuf::from(compiled)));
        }
    }

    #[test]
    fn a_missing_or_unstartable_worker_says_what_to_do() {
        let compiled = WorkerProgram::Compiled(PathBuf::from("install/ghost-tv-youtube-worker.exe"));
        let missing = super::missing(&compiled);
        assert!(missing.contains("ghost-tv-youtube-worker.exe"), "{missing}");
        assert!(missing.contains(if cfg!(debug_assertions) { "npm run build:exe" } else { "Reinstall" }), "{missing}");
        let unstarted = super::unstarted(&compiled, &std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert!(unstarted.contains("Reinstall ghost-tv") && unstarted.contains("the rest of the app still works"), "{unstarted}");
        assert!(!unstarted.contains("Node"), "the compiled worker needs no Node: {unstarted}");
    }
}
