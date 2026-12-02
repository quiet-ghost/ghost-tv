//! The service worker: connects to (or starts) this device's service, or to a paired host over its tunnel, keeps the
//! event stream open, polls what the stream does not carry (owner sign-in, hosting), and runs the window's commands.
//! Blocking HTTP stays here, off the UI thread; results reach the window through `AppHandle::update`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::Handle;
use stream_contract::{HostRemoteStatus, HostSignInStatus, HostTunnelState, WorkspaceSession};

use super::images;
use super::pages::chat as chat_page;
use super::pages::home_live;
use super::pages::panel_whispers;
use super::pages::workspaces;
use super::state::{Call, Command, Connection, Purpose, Target, UploadSource};
use crate::service::client::{Method, ServiceClient, ServiceError, UploadFile};
use crate::service::supervisor::Supervisor;
use crate::service::{chat, events, stream_events, whisper_events};

/// How often to re-read a sign-in that is waiting for the browser, and hosting while it changes.
const ACTIVE_POLL: Duration = Duration::from_secs(2);
/// How often to re-read hosting while it is steady (online or off).
const IDLE_POLL: Duration = Duration::from_secs(15);

/// Why serving one connection ended.
enum Ended {
    /// Find or start this device's service again.
    Reconnect,
    Switch(Target),
    Quit,
    /// End the worker and leave the app running.
    Stop,
}

/// This device's own service (as owner), or a paired host (as a member, through its remote listener).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Owner,
    Member,
}

pub fn spawn(handle: Handle, commands: Receiver<Command>) {
    std::thread::spawn(move || run(handle, commands));
}

fn failed(handle: &Handle, message: String) {
    handle.update(move |s, _| s.connection = Some(Connection::Failed { message }));
}

fn run(handle: Handle, commands: Receiver<Command>) {
    let fetcher = images::spawn_fetcher(handle.clone());
    let supervisor = match Supervisor::from_environment() {
        Ok(supervisor) => supervisor,
        Err(message) => return failed(&handle, message),
    };
    let mut target = Target::Local;
    loop {
        handle.update(|s, _| s.connection = Some(Connection::Connecting));
        // This device's service is always needed: it holds the sessions of joined workspaces.
        let local = match supervisor.connect() {
            Ok(client) => client,
            Err(message) => {
                failed(&handle, message);
                match commands.recv() {
                    Ok(Command::Quit) | Err(_) => return handle.quit(),
                    Ok(Command::Shutdown) => return,
                    Ok(Command::Switch(next)) => target = next,
                    Ok(_) => {}
                }
                continue;
            }
        };
        // The sidebar lists joined workspaces whichever one is on screen.
        call_service(
            &handle,
            &local,
            &local,
            Call {
                purpose: Purpose::Workspaces(workspaces::Purpose::List),
                method: Method::Get,
                path: "/api/workspaces".into(),
                body: None,
            },
        );
        let (current, mode) = match &target {
            Target::Local => (local.clone(), Mode::Owner),
            Target::Remote(id) => match open_workspace(&local, id) {
                Ok(remote) => (remote, Mode::Member),
                Err(error) => {
                    failed(&handle, error.message());
                    target = Target::Local;
                    match commands.recv() {
                        Ok(Command::Quit) | Err(_) => return handle.quit(),
                        Ok(Command::Shutdown) => return,
                        Ok(Command::Switch(next)) => target = next,
                        Ok(_) => {}
                    }
                    continue;
                }
            },
        };
        let origin = current.origin().to_string();
        handle.update(move |s, _| s.connection = Some(Connection::Connected { origin }));
        match serve(&handle, &local, &current, mode, &commands, &fetcher) {
            Ended::Reconnect => {}
            Ended::Switch(next) => target = next,
            Ended::Quit => return handle.quit(),
            Ended::Stop => return,
        }
    }
}

/// A joined workspace's client: its tunnel address and this device's member session.
fn open_workspace(local: &ServiceClient, id: &str) -> Result<ServiceClient, ServiceError> {
    let value = local.call_value(Method::Get, &format!("/api/workspaces/{id}/session"), None)?;
    let session: WorkspaceSession =
        serde_json::from_value(value).map_err(|error| ServiceError::Protocol(error.to_string()))?;
    Ok(ServiceClient::with_session(
        session.origin,
        &session.session,
    ))
}

/// Hosting that is off or online changes only on request; anything else is worth watching closely.
fn steady(remote: &HostRemoteStatus) -> bool {
    matches!(
        remote.state,
        HostTunnelState::Off | HostTunnelState::Online { .. }
    )
}

fn serve(
    handle: &Handle,
    local: &ServiceClient,
    current: &ServiceClient,
    mode: Mode,
    commands: &Receiver<Command>,
    fetcher: &std::sync::mpsc::Sender<String>,
) -> Ended {
    let stop = Arc::new(AtomicBool::new(false));
    let stream_handle = handle.clone();
    let stream = events::spawn(current.clone(), stop.clone(), move |event| {
        stream_handle.update(move |s, _| s.apply_stream(event));
    });
    // Chat is read with this person's own sign-in, so it always streams from this device's service.
    let chat_handle = handle.clone();
    let chat_stream = chat::spawn(local.clone(), stop.clone(), move |event| {
        chat_handle.update(move |s, _| chat_page::apply(s, event));
    });
    // Home's stream manager is this device owner's own channel: live from this device's service, never a host's.
    let manager_handle = handle.clone();
    let stream_manager = (mode == Mode::Owner).then(|| {
        stream_events::spawn(local.clone(), stop.clone(), move |event| {
            manager_handle.update(move |s, _| home_live::apply(s, event));
        })
    });
    // Whispers are this device owner's own too.
    let whispers_handle = handle.clone();
    let whispers = (mode == Mode::Owner).then(|| {
        whisper_events::spawn(local.clone(), stop.clone(), move |event| {
            whispers_handle.update(move |s, _| panel_whispers::apply(s, event));
        })
    });
    let mut sign_in: Option<HostSignInStatus> = None;
    let mut next_remote = Instant::now();
    let mut later: Vec<(Instant, Call)> = Vec::new();
    let ended = loop {
        if mode == Mode::Owner {
            // Read what the stream does not carry; an unreachable service means it stopped, so start it again.
            if !matches!(sign_in, Some(HostSignInStatus::SignedIn { .. })) {
                match current.sign_in_status() {
                    Ok(status) => {
                        sign_in = Some(status.clone());
                        handle.update(move |s, _| s.set_sign_in(status));
                    }
                    Err(ServiceError::Unreachable(_)) => break Ended::Reconnect,
                    Err(error) => report(handle, &error),
                }
            }
            if Instant::now() >= next_remote {
                let interval = match current.remote_status() {
                    Ok(status) => {
                        let interval = if steady(&status) {
                            IDLE_POLL
                        } else {
                            ACTIVE_POLL
                        };
                        handle.update(move |s, _| s.remote = Some(status));
                        interval
                    }
                    Err(ServiceError::Unreachable(_)) => break Ended::Reconnect,
                    // An install without Twitch sign-in configured has no hosting; leave it hidden.
                    Err(_) => IDLE_POLL,
                };
                next_remote = Instant::now() + interval;
            }
        }
        let now = Instant::now();
        let (due, waiting): (Vec<_>, Vec<_>) = later.drain(..).partition(|(at, _)| *at <= now);
        later = waiting;
        for (_, call) in due {
            call_service(handle, local, current, call);
        }
        let polling_sign_in = matches!(sign_in, Some(HostSignInStatus::Waiting { .. }));
        let mut wake = if mode == Mode::Owner {
            next_remote
        } else {
            now + IDLE_POLL
        };
        if polling_sign_in {
            wake = wake.min(now + ACTIVE_POLL);
        }
        if let Some((at, _)) = later.iter().min_by_key(|(at, _)| *at) {
            wake = wake.min(*at);
        }
        match commands.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break Ended::Quit,
            Ok(Command::Later { after, call }) => later.push((Instant::now() + after, call)),
            Ok(Command::FetchImage(url)) => {
                // A closed fetcher only means images stop loading; text stands in for them.
                fetcher.send(url).ok();
            }
            Ok(Command::ListFonts) => list_fonts(handle),
            Ok(command) => match execute(handle, local, current, mode, command, &mut sign_in) {
                None => next_remote = Instant::now(),
                Some(ended) => break ended,
            },
        }
    };
    stop.store(true, Ordering::Relaxed);
    // The stream thread notices `stop` at its next heartbeat; it is not joined, so switching is not delayed.
    drop(stream);
    drop(chat_stream);
    drop(stream_manager);
    drop(whispers);
    ended
}

/// Reads the installed font families on a thread of its own (reading every font's names takes a moment), so calls
/// keep going meanwhile.
fn list_fonts(handle: &Handle) {
    let handle = handle.clone();
    std::thread::spawn(move || {
        let families = chat_page::appearance::installed_families();
        handle.update(move |s, _| chat_page::appearance::listed(s, families));
    });
}

fn report(handle: &Handle, error: &ServiceError) {
    let message = error.message();
    handle.update(move |s, _| {
        s.pending = None;
        s.notice = Some(message);
    });
}

/// Calls made with this device's own sign-in go to its own service; every other call to the workspace on screen.
fn call_service(handle: &Handle, local: &ServiceClient, current: &ServiceClient, call: Call) {
    let client = if call.purpose.local() { local } else { current };
    let result = client.call_value(call.method, &call.path, call.body.as_ref());
    let purpose = call.purpose;
    handle.update(move |s, tx| s.deliver(tx, purpose, result));
}

/// The largest export the service accepts (`RainbetCsv.maxBytes`).
const UPLOAD_LIMIT: u64 = 20 * 1024 * 1024;

/// The file's exact bytes: imports must send the original export, never re-encoded text.
fn read_upload(source: UploadSource) -> Result<UploadFile, ServiceError> {
    let path = match source {
        UploadSource::Read(file) => return Ok(file),
        UploadSource::Path(path) => path,
    };
    let unreadable = |error: std::io::Error| {
        ServiceError::Local(format!(
            "Could not read {} ({error}). Nothing was imported.",
            path.display()
        ))
    };
    let file = std::fs::File::open(&path).map_err(unreadable)?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, UPLOAD_LIMIT + 1), &mut bytes)
        .map_err(unreadable)?;
    if bytes.len() as u64 > UPLOAD_LIMIT {
        return Err(ServiceError::Local(
            "The export is larger than 20 MiB. Export a smaller date range; nothing was imported."
                .into(),
        ));
    }
    let name = path.file_name().map_or_else(
        || "export.csv".into(),
        |name| name.to_string_lossy().into_owned(),
    );
    Ok(UploadFile { name, bytes })
}

fn execute(
    handle: &Handle,
    local: &ServiceClient,
    current: &ServiceClient,
    mode: Mode,
    command: Command,
    sign_in: &mut Option<HostSignInStatus>,
) -> Option<Ended> {
    let hosting = |result: Result<HostRemoteStatus, ServiceError>| match result {
        Ok(status) => handle.update(move |s, _| {
            s.pending = None;
            s.remote = Some(status);
        }),
        Err(error) => report(handle, &error),
    };
    match command {
        Command::Reconnect => return Some(Ended::Reconnect),
        Command::Switch(target) => return Some(Ended::Switch(target)),
        Command::Call(call) => call_service(handle, local, current, call),
        Command::Upload(upload) => {
            let result = read_upload(upload.file).and_then(|file| {
                current
                    .upload_value(&upload.path, &upload.fields, &file)
                    .map(|value| (file, value))
            });
            let purpose = upload.purpose;
            handle.update(move |s, _| s.uploaded(purpose, result));
        }
        Command::Later { call, .. } => call_service(handle, local, current, call),
        // Handled by the serve loop before commands reach here.
        Command::FetchImage(_) | Command::ListFonts => {}
        // Owner controls apply to this device's service only.
        Command::StartSignIn if mode == Mode::Owner => match current.start_sign_in() {
            Ok(status) => {
                *sign_in = Some(status.clone());
                handle.update(move |s, _| {
                    s.pending = None;
                    s.set_sign_in(status);
                });
            }
            Err(error) => report(handle, &error),
        },
        // Hosting stays off until the owner turns it on (accepting its notice the first time).
        // Always this device's own owner, whichever workspace is on screen.
        Command::SignOut => match local.sign_out() {
            Ok(result) => {
                // Not signed in: the loop reads the sign-in again until the owner is back.
                *sign_in = None;
                handle.update(move |s, _| super::account::signed_out(s, result));
            }
            Err(error) => report(handle, &error),
        },
        Command::StartHosting => hosting(local.start_hosting(true)),
        Command::StopHosting => hosting(local.stop_hosting()),
        Command::StartSignIn => {}
        Command::Quit => {
            if let Err(error) = local.shutdown() {
                // Quit anyway: the window should close even when the service is already gone.
                eprintln!(
                    "ghost-stream: stopping the service failed: {}",
                    error.message()
                );
            }
            return Some(Ended::Quit);
        }
        Command::Shutdown => {
            if let Err(error) = local.shutdown() {
                // The worker stops anyway; a service that did not stop is replaced at the next start.
                eprintln!(
                    "ghost-stream: stopping the service failed: {}",
                    error.message()
                );
            }
            return Some(Ended::Stop);
        }
    }
    None
}
