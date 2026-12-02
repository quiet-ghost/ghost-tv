//! Finds this device's running service through `service.json`, or starts the bundled `ghost-stream-service` and
//! waits for it to register. The service outlives the window: closing the app leaves it hosting.

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use stream_contract::{LedgerFailureCode, ServiceRegistration};

use super::client::{ServiceClient, ServiceError};
use super::paths;

/// The environment variable carrying the public Twitch client ID for owner sign-in.
const TWITCH_CLIENT_ID: &str = "GHOST_STREAM_TWITCH_CLIENT_ID";
/// The client ID the compiled service uses when the variable is unset: ghost-tv's own app
/// (`twitch_core::helix::BUILT_IN_CLIENT_ID`; `builtInTwitchClientId` in
/// `sidecars/host-service/src/server/service-settings.ts`). twitch-core's tests check they agree.
const BUILT_IN_TWITCH_CLIENT_ID: &str = "4w2n6x6uxch9j90duf8wx4kp8yct3i";

/// How long a freshly started service may take to open its database and register.
const START_TIMEOUT: Duration = Duration::from_secs(20);

pub struct Supervisor {
    data: PathBuf,
    binary: Option<PathBuf>,
    /// Extra environment for a started service; tests point its data folder and ports at a sandbox.
    child_env: Vec<(String, String)>,
}

/// The service binary: `GHOST_STREAM_SERVICE` when set (development), else next to this executable.
fn service_binary() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("GHOST_STREAM_SERVICE") {
        return Some(PathBuf::from(explicit));
    }
    let name = if cfg!(windows) {
        "ghost-stream-service.exe"
    } else {
        "ghost-stream-service"
    };
    let beside = std::env::current_exe().ok()?.parent()?.join(name);
    beside.is_file().then_some(beside)
}

/// `<bytes>:<modified ms>` of the service program, as the service records it in `service.json` (`executableBuild`).
fn build_of(binary: &Path) -> Option<String> {
    let metadata = std::fs::metadata(binary).ok()?;
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(format!("{}:{}", metadata.len(), modified.as_millis()))
}

/// Whether a registration's service answers with its secret. Any answer other than a credential refusal counts:
/// an unconfigured sign-in still proves the service is up and the secret current.
fn answers(client: &ServiceClient) -> bool {
    match client.sign_in_status() {
        Ok(_) => true,
        Err(ServiceError::Refused(failure)) => failure.code != LedgerFailureCode::AccessDenied,
        Err(_) => false,
    }
}

/// The service reads `TWITCH_*` as its legacy checkout's Twitch setup and refuses to start without the whole set;
/// ghost-tv sets `TWITCH_CLIENT_ID` for its own Twitch sign-in. The service gets none of them: it signs the owner in
/// with `GHOST_STREAM_TWITCH_CLIENT_ID` (or its built-in client).
fn without_app_twitch(command: &mut Command, inherited: impl Iterator<Item = std::ffi::OsString>) {
    for key in inherited.filter(|key| key.to_string_lossy().starts_with("TWITCH_")) {
        command.env_remove(key);
    }
}

/// The service's secrets (its Twitch token key) stay in its memory when ghost-tv's are
/// (`GHOST_TV_KEYRING=memory`, debug builds only); otherwise it uses the OS keyring, whatever it inherited.
fn keyring(command: &mut Command, in_memory: bool) {
    if in_memory {
        command.env(SERVICE_KEYRING, "memory");
    } else {
        command.env_remove(SERVICE_KEYRING);
    }
}

/// The service's own switch (`os-keychain.ts`), set only through [`keyring`].
const SERVICE_KEYRING: &str = "GHOST_STREAM_KEYRING";

impl Supervisor {
    pub fn from_environment() -> Result<Self, String> {
        Ok(Self {
            data: paths::current_data_directory()?,
            binary: service_binary(),
            child_env: Vec::new(),
        })
    }

    #[cfg(test)]
    pub fn sandboxed(data: PathBuf, binary: PathBuf, child_env: Vec<(String, String)>) -> Self {
        Self {
            data,
            binary: Some(binary),
            child_env,
        }
    }

    /// The Twitch client ID a service this app starts would sign in with: the sandbox's, else this process's, else
    /// the built-in one. An empty value means sign-in is off.
    fn twitch_client_id(&self) -> Option<String> {
        let explicit = self
            .child_env
            .iter()
            .find(|(key, _)| key == TWITCH_CLIENT_ID)
            .map(|(_, value)| value.clone());
        match explicit {
            Some(value) => Some(value),
            None => Some(
                std::env::var(TWITCH_CLIENT_ID)
                    .unwrap_or_else(|_| BUILT_IN_TWITCH_CLIENT_ID.to_string()),
            ),
        }
        .filter(|id| !id.trim().is_empty())
    }

    /// Why a running service is not the one this app would start, if it is not.
    fn mismatch(&self, registration: &ServiceRegistration) -> Option<&'static str> {
        let build = self.binary.as_deref().and_then(build_of);
        let running_build = registration.build.as_ref().map(|running| running.as_str());
        if build.is_some() && running_build != build.as_deref() {
            return Some("built from a different program");
        }
        // A service started without Twitch sign-in (or with another app's) would leave this app unable to sign in.
        let client = self.twitch_client_id();
        let running_client = registration
            .twitch_client_id
            .as_ref()
            .map(|running| running.as_str());
        if client.is_some() && running_client != client.as_deref() {
            return Some("set up with different Twitch sign-in");
        }
        None
    }

    fn registration(&self) -> Option<ServiceRegistration> {
        let text = std::fs::read_to_string(paths::registration_file(&self.data)).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// The running service, if `service.json` names one that answers.
    #[cfg(test)]
    pub fn existing(&self) -> Option<ServiceClient> {
        let client = ServiceClient::new(&self.registration()?);
        answers(&client).then_some(client)
    }

    /// Connects to the running service, starting it when none answers. A running service that is not the one this
    /// app would start (an update, a rebuild while developing, or one started without this app's Twitch sign-in) is
    /// stopped and replaced, so the app never talks to an older API or a service it cannot sign in with.
    pub fn connect(&self) -> Result<ServiceClient, String> {
        if let Some(registration) = self.registration() {
            let client = ServiceClient::new(&registration);
            if answers(&client) {
                match self.mismatch(&registration) {
                    Some(_) if self.binary.is_some() => self.replace(&client)?,
                    _ => return Ok(client),
                }
            }
        }
        let binary = self.binary.clone().ok_or_else(|| {
            "The ghost-stream service is not running and its program was not found next to the app. Reinstall ghost-stream, or set GHOST_STREAM_SERVICE to the service program when developing.".to_string()
        })?;
        self.start(&binary)
    }

    /// Stops an outdated service and waits until it has let go of its ports.
    fn replace(&self, outdated: &ServiceClient) -> Result<(), String> {
        outdated.shutdown().map_err(|error| {
            format!(
                "An older ghost-stream service is running and did not stop: {}",
                error.message()
            )
        })?;
        let deadline = Instant::now() + START_TIMEOUT;
        while Instant::now() < deadline {
            if !answers(outdated) {
                // The listener closes before the process exits; give the ports a moment.
                std::thread::sleep(Duration::from_millis(300));
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Err("An older ghost-stream service is still running. Quit it (or end its process) and try again.".into())
    }

    fn start(&self, binary: &Path) -> Result<ServiceClient, String> {
        std::fs::create_dir_all(&self.data)
            .map_err(|error| format!("Could not create {}: {error}", self.data.display()))?;
        let log_path = paths::service_log(&self.data);
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|error| format!("Could not open {}: {error}", log_path.display()))?;
        let errors = log
            .try_clone()
            .map_err(|error| format!("Could not open {}: {error}", log_path.display()))?;
        let mut command = Command::new(binary);
        without_app_twitch(&mut command, std::env::vars_os().map(|(key, _)| key));
        keyring(&mut command, ghost_kernel::host::keyring_in_memory());
        command
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(errors)
            .envs(self.child_env.iter().cloned());
        detach(&mut command);
        let mut child = command
            .spawn()
            .map_err(|error| format!("Could not start {}: {error}", binary.display()))?;
        let pid = child.id();
        let deadline = Instant::now() + START_TIMEOUT;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!(
                    "The ghost-stream service stopped while starting ({status}). Its log is at {}.",
                    log_path.display()
                ));
            }
            if let Some(registration) = self.registration()
                && u64::from(pid) == registration.pid.get()
            {
                let client = ServiceClient::new(&registration);
                if answers(&client) {
                    return Ok(client);
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Err(format!(
            "The ghost-stream service did not finish starting within {} seconds. Its log is at {}.",
            START_TIMEOUT.as_secs(),
            log_path.display()
        ))
    }
}

/// The service must survive the window and the terminal that started the app.
#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::client::{Method, UploadFile, parse};
    use crate::service::events::{self, StreamEvent};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    fn registration(twitch_client_id: Option<&str>) -> ServiceRegistration {
        let value = serde_json::json!({
            "version": 1,
            "pid": 42,
            "origin": "http://127.0.0.1:3090",
            "secret": "a".repeat(64),
            "twitchClientId": twitch_client_id,
        });
        match serde_json::from_value(value) {
            Ok(registration) => registration,
            Err(error) => panic!("registration fixture: {error}"),
        }
    }

    #[test]
    fn the_service_keeps_secrets_in_memory_only_when_the_app_does() {
        let mut command = Command::new("ghost-stream-service");
        keyring(&mut command, true);
        let set: Vec<(String, Option<String>)> = command
            .get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert_eq!(
            set,
            [("GHOST_STREAM_KEYRING".to_owned(), Some("memory".to_owned()))]
        );
        let mut command = Command::new("ghost-stream-service");
        keyring(&mut command, false);
        let removed: Vec<(String, Option<String>)> = command
            .get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert_eq!(
            removed,
            [("GHOST_STREAM_KEYRING".to_owned(), None)],
            "an inherited switch never reaches it"
        );
    }

    #[test]
    fn the_service_never_inherits_the_app_s_twitch_settings() {
        let mut command = Command::new("ghost-stream-service");
        let inherited = [
            "TWITCH_CLIENT_ID",
            "PATH",
            "TWITCH_REDIRECT_URI",
            "GHOST_STREAM_TWITCH_CLIENT_ID",
        ];
        without_app_twitch(
            &mut command,
            inherited.into_iter().map(std::ffi::OsString::from),
        );
        let removed: Vec<String> = command
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(key, _)| key.to_string_lossy().into_owned())
            .collect();
        assert_eq!(removed, ["TWITCH_CLIENT_ID", "TWITCH_REDIRECT_URI"]);
    }

    #[test]
    fn a_service_without_this_apps_twitch_sign_in_is_replaced() {
        let supervisor = |client: &str| {
            Supervisor::sandboxed(
                PathBuf::from("/nonexistent"),
                PathBuf::from("/nonexistent/ghost-stream-service"),
                vec![(TWITCH_CLIENT_ID.to_string(), client.to_string())],
            )
        };
        // Started earlier without the client ID: the app could never sign in through it.
        assert!(supervisor("abc123").mismatch(&registration(None)).is_some());
        assert!(
            supervisor("abc123")
                .mismatch(&registration(Some("other")))
                .is_some()
        );
        assert!(
            supervisor("abc123")
                .mismatch(&registration(Some("abc123")))
                .is_none()
        );
        // An app without a client ID keeps whatever service is running.
        assert!(
            supervisor(" ").mismatch(&registration(None)).is_none()
                || std::env::var(TWITCH_CLIENT_ID).is_ok()
        );
    }

    /// Runs against the compiled service when `GHOST_STREAM_SERVICE` names it (`bun run test:service` does).
    #[test]
    #[ignore = "needs the compiled service; run through `bun run test:service`"]
    fn starts_reuses_streams_from_and_stops_the_real_service() {
        let built =
            PathBuf::from(std::env::var("GHOST_STREAM_SERVICE").expect("GHOST_STREAM_SERVICE"));
        let sandbox =
            std::env::temp_dir().join(format!("ghost-stream-client-{}", std::process::id()));
        // A copy, so the test can make it look rebuilt without touching the real build.
        std::fs::create_dir_all(&sandbox).expect("sandbox");
        let binary = sandbox.join("ghost-stream-service");
        std::fs::copy(&built, &binary).expect("copy the service");
        let xdg = sandbox.join("xdg");
        let data = xdg.join("ghost-stream");
        let env = vec![
            ("XDG_DATA_HOME".to_string(), xdg.display().to_string()),
            ("PORT".to_string(), "3290".to_string()),
            ("GHOST_STREAM_REMOTE_PORT".to_string(), "3291".to_string()),
            // Off, so the test never reaches Twitch.
            (TWITCH_CLIENT_ID.to_string(), String::new()),
        ];
        let supervisor = Supervisor::sandboxed(data.clone(), binary.clone(), env);
        let client = supervisor.connect().expect("service starts");
        assert_eq!(client.origin(), "http://127.0.0.1:3290");
        // No public Twitch client is configured here, and the service says so instead of failing silently.
        match client.sign_in_status() {
            Err(ServiceError::Refused(failure)) => {
                assert!(failure.message.contains("GHOST_STREAM_TWITCH_CLIENT_ID"))
            }
            other => panic!("unexpected sign-in status: {other:?}"),
        }
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let _stream = events::spawn(client.clone(), stop.clone(), move |event| {
            sender.send(event).ok();
        });
        let first = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("an event");
        assert!(
            matches!(first, StreamEvent::Snapshot(_)),
            "first event: {first:?}"
        );
        stop.store(true, Ordering::Relaxed);
        // A multipart CSV upload is accepted as the original bytes: preview changes nothing, commit imports.
        let csv = UploadFile {
            name: "bets \"export\".csv".into(),
            bytes: "ID,Game,Provider,Amount,Multiplier,Payout,Currency,Status,Created At,Updated At\n\
                    e1,Gâtes ☃,Studio,2.00,3,6.00,USD,complete,2026/11/07 20:00:00,2026/11/07 20:00:00\n"
                .as_bytes()
                .to_vec(),
        };
        let fields = [("profile".to_string(), "owner".to_string())];
        let preview = client
            .upload_value("/api/imports/preview", &fields, &csv)
            .expect("preview");
        assert_eq!(preview["summary"]["inserted"], 1);
        let committed = client
            .upload_value("/api/imports", &fields, &csv)
            .expect("import");
        assert_eq!(committed["summary"]["inserted"], 1);
        let report: stream_contract::LedgerReportView =
            parse(client.call_value(Method::Get, "/api/report/view?profile=owner", None))
                .expect("report view");
        assert_eq!(report.summary.pnl, "$4.00");
        assert_eq!(
            report.games.first().map(|game| game.game.as_str()),
            Some("Gâtes ☃")
        );
        // A second client finds the running service instead of starting another.
        assert!(supervisor.existing().is_some());
        let first = supervisor.connect().expect("reuse");
        assert_eq!(first.origin(), client.origin());
        let running = |data: &Path| {
            std::fs::read_to_string(paths::registration_file(data))
                .ok()
                .and_then(|text| serde_json::from_str::<ServiceRegistration>(&text).ok())
                .map(|registration| registration.pid.get())
        };
        let before = running(&data);
        // A rebuilt program replaces the running service rather than talking to its older API.
        // Read-only: a running program cannot be opened for writing, but its owner may change its times.
        std::fs::File::open(&binary)
            .and_then(|file| {
                file.set_modified(std::time::SystemTime::now() + Duration::from_secs(5))
            })
            .expect("touch the copy");
        let client = supervisor.connect().expect("replaced");
        let after = running(&data);
        assert!(
            after.is_some() && after != before,
            "the outdated service was not replaced"
        );
        client.shutdown().expect("shutdown accepted");
        let deadline = Instant::now() + Duration::from_secs(10);
        while supervisor.existing().is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(supervisor.existing().is_none(), "the service kept running");
        assert!(
            !paths::registration_file(&data).exists(),
            "service.json was left behind"
        );
        std::fs::remove_dir_all(sandbox).ok();
    }
}
