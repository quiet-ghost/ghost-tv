//! This device's OBS, through OBS's own WebSocket server (`/api/obs` on this device's service): a compact
//! stream-health card (status, bitrate with a sparkline, dropped frames, CPU, FPS, scene picker, start and stop) and
//! the connection dialog. The service holds the connection and the sealed password; the card only reads its view.

use crate::StreamState;
use ghost_kernel::Shell;
use std::time::Duration;

use rune::tok::TextStyle;
use rune::{Color, El, Shape, TextEdit, canvas, col, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Checkbox, Dialog, IconButton, IconButtonVariant, Kit, Select, Switch,
    TextInput,
};
use serde_json::{Value, json};
use stream_contract::{
    ObsConnectionSettings, ObsConnectionState, ObsHealth, ObsStatusView, ObsStreamView,
    ObsTestResult, ObsTestResultKind,
};

use crate::app::state::{Call, Command, Connection, Page, Purpose as AppPurpose, State};
use crate::app::{icons, theme, ui};
use crate::service::client::{Method, ServiceError, parse as parsed};

/// How often the card asks for the status while OBS is connected or connecting.
pub const POLL: Duration = Duration::from_secs(2);
/// How often while OBS cannot be reached (the service retries on its own schedule) or the service failed.
pub const IDLE_POLL: Duration = Duration::from_secs(5);
/// The sparkline's drawing size, in points.
const SPARK_WIDTH: f32 = 160.0;
const SPARK_HEIGHT: f32 = 36.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// The polling chain: each answer schedules the next while the panel shows.
    Poll,
    /// A one-off read that schedules nothing.
    Status,
    Settings,
    Save,
    Test,
    Command,
}

/// What the dialog is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormBusy {
    Saving,
    Testing,
}

/// The connection dialog's fields. The password field is empty unless a new one is typed: the saved one is never
/// sent back to the client.
#[derive(Default)]
pub struct ConnectForm {
    pub enabled: bool,
    pub host: TextEdit,
    pub port: TextEdit,
    pub password: TextEdit,
    pub has_password: bool,
    pub forget_password: bool,
    /// Filled from the saved settings once they arrive.
    pub loaded: bool,
    /// Opened to connect (from a card that is off or failing): the switch starts on whatever was saved.
    pub connecting: bool,
    pub busy: Option<FormBusy>,
    pub test: Option<ObsTestResult>,
    pub error: Option<String>,
}

impl ConnectForm {
    fn from_settings(settings: Option<&ObsConnectionSettings>, connecting: bool) -> Self {
        let mut form = Self {
            enabled: true,
            host: TextEdit::new("127.0.0.1"),
            port: TextEdit::new("4455"),
            connecting,
            ..Self::default()
        };
        if let Some(settings) = settings {
            form.enabled = settings.enabled || connecting;
            form.host = TextEdit::new(&settings.host);
            form.port = TextEdit::new(settings.port.to_string());
            form.has_password = settings.has_password;
            form.loaded = true;
        }
        form
    }

    /// The request body for `PUT /api/obs/connection` and `POST /api/obs/connection/test`.
    fn body(&self) -> Result<Value, String> {
        let host = self.host.text.trim();
        if host.is_empty() {
            return Err(
                "Enter the address of the computer running OBS (127.0.0.1 for this one).".into(),
            );
        }
        let port = match self.port.text.trim().parse::<u16>() {
            Ok(port) if port > 0 => port,
            _ => {
                return Err(
                    "Enter OBS's WebSocket port, a number from 1 to 65535 (4455 by default)."
                        .into(),
                );
            }
        };
        let password = self.password.text.as_str();
        let password = if !password.is_empty() {
            json!({ "kind": "set", "value": password })
        } else if self.forget_password {
            json!({ "kind": "clear" })
        } else {
            json!({ "kind": "keep" })
        };
        Ok(json!({ "enabled": self.enabled, "host": host, "port": port, "password": password }))
    }
}

/// The status polling chain: at most one runs, and only while Home (where the card sits) is on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Chain {
    /// Not running; starts on the next frame Home shows.
    #[default]
    Idle,
    Running,
    /// OBS is switched off: nothing to watch until the connection is saved again.
    Resting,
}

#[derive(Default)]
pub struct ObsPanel {
    pub status: Option<Result<ObsStatusView, String>>,
    pub settings: Option<ObsConnectionSettings>,
    /// The connection dialog, while open.
    pub form: Option<ConnectForm>,
    pub confirm_stop: bool,
    pub scenes_open: bool,
    /// A command waits for OBS; its buttons are disabled so it is not sent twice.
    pub sending: bool,
    /// The last command's failure, shown until the next one.
    pub error: Option<String>,
    pub chain: Chain,
    /// Headless scenes only: the window shows just this card (`scenes::view`).
    pub preview: bool,
}

fn call(purpose: Purpose, method: Method, path: &str, body: Option<Value>) -> Call {
    Call {
        purpose: AppPurpose::Obs(purpose),
        method,
        path: path.into(),
        body,
    }
}

/// Starts the polling chain; a running one is left alone.
pub fn watch(s: &mut State) {
    if s.obs.chain == Chain::Running {
        return;
    }
    s.obs.chain = Chain::Running;
    s.commands.send(Command::Call(call(
        Purpose::Poll,
        Method::Get,
        "/api/obs/status",
        None,
    )));
}

/// Frame hook (`main.rs`): starts polling once Home shows for a signed-in, connected window. True when it did.
pub fn poll(s: &mut State) -> bool {
    let shown = s.page == Page::Home
        && s.onboarding.is_none()
        && s.signed_in()
        && matches!(s.connection, Some(Connection::Connected { .. }));
    if !shown || s.obs.chain != Chain::Idle {
        return false;
    }
    watch(s);
    true
}

/// Reads the status now: through the chain when none runs, once otherwise.
fn refresh(s: &mut State) {
    if s.obs.chain == Chain::Running {
        s.commands.send(Command::Call(call(
            Purpose::Status,
            Method::Get,
            "/api/obs/status",
            None,
        )));
    } else {
        watch(s);
    }
}

/// Opens the connection dialog on the saved settings.
pub fn open_dialog(s: &mut State) {
    show_dialog(s, false);
}

/// Opens it to connect: the switch starts on.
pub fn connect(s: &mut State) {
    show_dialog(s, true);
}

fn show_dialog(s: &mut State, connecting: bool) {
    s.obs.form = Some(ConnectForm::from_settings(
        s.obs.settings.as_ref(),
        connecting,
    ));
    s.commands.send(Command::Call(call(
        Purpose::Settings,
        Method::Get,
        "/api/obs/connection",
        None,
    )));
}

fn form_mut(s: &mut State) -> &mut ConnectForm {
    s.obs.form.get_or_insert_with(ConnectForm::default)
}

fn submit(s: &mut State, busy: FormBusy) {
    let Some(form) = &mut s.obs.form else { return };
    match form.body() {
        Ok(body) => {
            form.error = None;
            form.test = None;
            form.busy = Some(busy);
            let (purpose, method, path) = match busy {
                FormBusy::Saving => (Purpose::Save, Method::Put, "/api/obs/connection"),
                FormBusy::Testing => (Purpose::Test, Method::Post, "/api/obs/connection/test"),
            };
            s.commands
                .send(Command::Call(call(purpose, method, path, Some(body))));
        }
        Err(message) => form.error = Some(message),
    }
}

pub fn save(s: &mut State) {
    submit(s, FormBusy::Saving);
}

pub fn test(s: &mut State) {
    submit(s, FormBusy::Testing);
}

fn command(s: &mut State, body: Value) {
    s.obs.error = None;
    s.obs.sending = true;
    s.commands.send(Command::Call(call(
        Purpose::Command,
        Method::Post,
        "/api/obs/commands",
        Some(body),
    )));
}

pub fn start_stream(s: &mut State) {
    command(s, json!({ "kind": "start_stream" }));
}

/// Sent only from the confirmation dialog: stopping ends the broadcast.
pub fn stop_stream(s: &mut State) {
    s.obs.confirm_stop = false;
    command(s, json!({ "kind": "stop_stream", "confirmed": true }));
}

pub fn set_scene(s: &mut State, scene: &str) {
    s.obs.scenes_open = false;
    let current = match &s.obs.status {
        Some(Ok(view)) => view.current_scene.as_deref(),
        _ => None,
    };
    if current == Some(scene) {
        return;
    }
    command(s, json!({ "kind": "set_scene", "sceneName": scene }));
}

/// The next read after a status: soon while connected, slower while OBS is unreachable or the service failed,
/// none while off.
fn next_poll(view: Option<&ObsStatusView>) -> Option<Duration> {
    match view.map(|view| &view.connection) {
        Some(ObsConnectionState::Off) => None,
        Some(ObsConnectionState::Connected { .. } | ObsConnectionState::Connecting { .. }) => {
            Some(POLL)
        }
        Some(ObsConnectionState::AuthFailed { .. } | ObsConnectionState::Unreachable { .. })
        | None => Some(IDLE_POLL),
    }
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    match purpose {
        Purpose::Poll | Purpose::Status => {
            let view = parsed::<ObsStatusView>(result).map_err(|error| error.message());
            let next = next_poll(view.as_ref().ok());
            s.obs.status = Some(view);
            if purpose == Purpose::Poll {
                match next {
                    Some(after) if s.page == Page::Home => s.commands.send(Command::Later {
                        after,
                        call: call(Purpose::Poll, Method::Get, "/api/obs/status", None),
                    }),
                    // The card is not on screen: the chain ends until Home shows again.
                    Some(_) => s.obs.chain = Chain::Idle,
                    None => s.obs.chain = Chain::Resting,
                }
            }
        }
        Purpose::Settings => match parsed::<ObsConnectionSettings>(result) {
            Ok(settings) => {
                let waiting = s.obs.form.as_ref().filter(|form| !form.loaded);
                if let Some(connecting) = waiting.map(|form| form.connecting) {
                    s.obs.form = Some(ConnectForm::from_settings(Some(&settings), connecting));
                }
                s.obs.settings = Some(settings);
            }
            Err(error) => {
                if let Some(form) = &mut s.obs.form {
                    form.error = Some(error.message());
                }
            }
        },
        Purpose::Save => match parsed::<ObsConnectionSettings>(result) {
            Ok(settings) => {
                s.obs.settings = Some(settings);
                s.obs.form = None;
                refresh(s);
            }
            Err(error) => {
                let form = form_mut(s);
                form.busy = None;
                form.error = Some(error.message());
            }
        },
        Purpose::Test => {
            let form = form_mut(s);
            form.busy = None;
            match parsed::<ObsTestResult>(result) {
                Ok(test) => form.test = Some(test),
                Err(error) => form.error = Some(error.message()),
            }
        }
        Purpose::Command => {
            s.obs.sending = false;
            match parsed::<ObsStatusView>(result) {
                Ok(view) => s.obs.status = Some(Ok(view)),
                Err(error) => s.obs.error = Some(error.message()),
            }
        }
    }
}

fn health_color(k: &Kit, health: ObsHealth) -> Color {
    let r = theme::rose();
    match health {
        ObsHealth::Offline => k.c.text_muted,
        ObsHealth::Good => r.foam,
        ObsHealth::Warning => r.gold,
        ObsHealth::Bad => r.love,
    }
}

/// The pill beside the title: live/offline while connected, otherwise the connection's state.
fn pill(k: &Kit, status: Option<&Result<ObsStatusView, String>>) -> El {
    let r = theme::rose();
    let (label, tone) = match status {
        None => ("Checking…", k.c.text_muted),
        Some(Err(_)) => ("Unavailable", r.gold),
        Some(Ok(view)) => match (&view.connection, &view.stream) {
            (ObsConnectionState::Off, _) => ("Off", k.c.text_muted),
            (ObsConnectionState::Connecting { .. }, _) => ("Connecting…", r.gold),
            (ObsConnectionState::AuthFailed { .. }, _) => ("Password needed", r.love),
            (ObsConnectionState::Unreachable { .. }, _) => ("Not connected", r.love),
            (ObsConnectionState::Connected { .. }, Some(stream)) if stream.reconnecting => {
                ("Reconnecting", r.love)
            }
            (ObsConnectionState::Connected { .. }, Some(stream)) if stream.live => ("Live", r.foam),
            (ObsConnectionState::Connected { .. }, _) => ("Offline", k.c.text_muted),
        },
    };
    ui::badge(k, label, tone).key("obs-pill")
}

/// The bitrate readings as a line over a soft area. The scale runs from a quarter below the lowest reading to just
/// above the highest, so dips stand out without magnifying a steady stream's jitter.
pub fn sparkline(k: &Kit, history: &[f64], color: Color) -> El {
    let high = history.iter().copied().fold(0.0_f64, f64::max).max(1.0) * 1.05;
    let low = history
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min)
        .min(high)
        * 0.75;
    let span = (high - low).max(1.0);
    let step = if history.len() > 1 {
        SPARK_WIDTH / (history.len() - 1) as f32
    } else {
        0.0
    };
    let points: Vec<[f32; 2]> = history
        .iter()
        .enumerate()
        .map(|(index, kbps)| {
            let y = SPARK_HEIGHT - 2.0 - ((kbps - low) / span) as f32 * (SPARK_HEIGHT - 4.0);
            [index as f32 * step, y]
        })
        .collect();
    let base = [[0.0, SPARK_HEIGHT - 1.0], [SPARK_WIDTH, SPARK_HEIGHT - 1.0]];
    let mut shape = Shape::new().view_box(SPARK_WIDTH, SPARK_HEIGHT).stroke(
        base.to_vec(),
        1.0,
        k.c.border_weak,
    );
    if points.len() > 1 {
        let mut area = points.clone();
        area.push([SPARK_WIDTH, SPARK_HEIGHT]);
        area.push([0.0, SPARK_HEIGHT]);
        shape = shape
            .fill(area, k.alpha(color, 0.14))
            .stroke(points, 1.5, color);
    }
    canvas(shape)
        .key("obs-sparkline")
        .w(SPARK_WIDTH)
        .h(SPARK_HEIGHT)
}

/// A small figure: label over value.
fn metric(k: &Kit, key: &'static str, label: &str, value: &str, tone: Color) -> El {
    col().w_full().gap(2.0).child(ui::caption(k, label)).child(
        text(value)
            .key(key)
            .font(k.ty.ui_medium)
            .color(tone)
            .truncate(),
    )
}

fn frames_tone(k: &Kit, percent: f64) -> Color {
    let r = theme::rose();
    if percent >= 5.0 {
        r.love
    } else if percent >= 1.0 {
        r.gold
    } else {
        k.c.text_base
    }
}

fn stream_body(
    s: &State,
    k: &Kit,
    view: &ObsStatusView,
    stream: &ObsStreamView,
    layer: &mut Vec<El>,
) -> El {
    let tone = health_color(k, stream.health);
    let headline = col()
        .grow(1.0)
        .gap(2.0)
        .child(ui::caption(k, "Bitrate"))
        .child(
            text(stream.bitrate.clone())
                .key("obs-bitrate")
                .font(TextStyle {
                    size: 20.0,
                    ..k.ty.body_medium
                })
                .color(if stream.live {
                    k.c.text_base
                } else {
                    k.c.text_muted
                }),
        )
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(rune::el().w(8.0).h(8.0).radius(4.0).fill(tone))
                .child(
                    text(if stream.live {
                        format!("{} · {}", stream.health_label, stream.uptime)
                    } else {
                        stream.health_label.clone()
                    })
                    .key("obs-health")
                    .font(k.ty.small)
                    .color(k.c.text_muted),
                ),
        );
    // Two by two, so every figure fits the narrow column it usually sits in.
    let pair = |left: El, right: El| {
        row()
            .w_full()
            .equal_columns(2)
            .gap(12.0)
            .child(left)
            .child(right)
    };
    let figures = col()
        .w_full()
        .gap(10.0)
        .child(pair(
            metric(
                k,
                "obs-dropped",
                "Dropped frames",
                &stream.dropped.label,
                frames_tone(k, stream.dropped.percent),
            ),
            metric(
                k,
                "obs-render",
                "Render lag",
                &format!("{} · {}", stream.render_time, stream.lagged.label),
                frames_tone(k, stream.lagged.percent),
            ),
        ))
        .child(pair(
            metric(k, "obs-cpu", "CPU", &stream.cpu, k.c.text_base),
            metric(k, "obs-fps", "FPS", &stream.fps, k.c.text_base),
        ));
    let names: Vec<&str> = view.scenes.iter().map(String::as_str).collect();
    let picker = Select::new("obs-scene", &names)
        .current(view.current_scene.as_deref())
        .placeholder("Choose a scene")
        .label("Scene")
        .open(s.obs.scenes_open)
        .disabled(s.obs.sending || names.is_empty())
        .on_toggle(|s: &mut Shell| {
            let s = s.stream_mut();
            s.obs.scenes_open = !s.obs.scenes_open
        })
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.obs.scenes_open = false
        })
        .on_choose(|s: &mut Shell, scene: &str, _| {
            let s = s.stream_mut();
            set_scene(s, scene)
        })
        .build(k, layer);
    let action = if stream.live {
        Button::new("Stop streaming")
            .variant(ButtonVariant::Danger)
            .disabled(s.obs.sending)
            .on_press(|s: &mut Shell| {
                let s = s.stream_mut();
                s.obs.confirm_stop = true
            })
            .build(k)
            .key("obs-stop")
    } else {
        Button::new(if s.obs.sending {
            "Starting…"
        } else {
            "Start streaming"
        })
        .variant(ButtonVariant::Contrast)
        .disabled(s.obs.sending)
        .on_press(|s: &mut Shell| start_stream(s.stream_mut()))
        .build(k)
        .key("obs-start")
    };
    col()
        .w_full()
        .gap(14.0)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .items_end()
                .child(headline)
                .child(sparkline(k, &view.bitrate_history, tone)),
        )
        .child(ui::divider(k))
        .child(figures)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_end()
                .child(ui::labelled(k, "Scene", picker).grow(1.0))
                .child(action),
        )
}

/// The OBS stream-health card. Dialogs (connection, stop confirmation) go to `layer`.
/// The OBS card: its header, then [`body`].
pub fn panel(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let accent = theme::rose().iris;
    let header = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(icon(&icons::VIDEO, 16.0).color(accent))
        .child(ui::section(k, "OBS").grow(1.0))
        .child(controls(s, k));
    ui::panel(k)
        .key("obs")
        .gap(14.0)
        .child(header)
        .child(body(s, k, layer))
}

/// OBS health in one pill: a dot in the stream's health colour, then bitrate and dropped frames (or the connection's
/// state), for the dashboard's hero.
pub fn summary(s: &State, k: &Kit) -> El {
    let r = theme::rose();
    let (label, tone) = match &s.obs.status {
        None => ("OBS · checking…".to_string(), k.c.text_faint),
        Some(Err(_)) => ("OBS · unavailable".to_string(), r.gold),
        Some(Ok(view)) => match (&view.connection, &view.stream) {
            (ObsConnectionState::Connected { .. }, Some(stream)) if stream.live => (
                format!(
                    "OBS · {} · {} dropped",
                    stream.bitrate, stream.dropped.label
                ),
                health_color(k, stream.health),
            ),
            (ObsConnectionState::Connected { .. }, _) => {
                ("OBS · not streaming".to_string(), k.c.text_muted)
            }
            (ObsConnectionState::Off, _) => ("OBS · not connected".to_string(), k.c.text_faint),
            _ => ("OBS · connecting…".to_string(), r.gold),
        },
    };
    row()
        .key("obs-summary")
        .gap(6.0)
        .center_y()
        .px(10.0)
        .py(4.0)
        .radius(999.0)
        .border(1.0, k.c.border_weak)
        .child(rune::el().w(7.0).h(7.0).radius(3.5).fill(tone))
        .child(text(label).font(k.ty.small).color(k.c.text_muted))
}

/// The connection pill and the settings button, for a header that hosts the OBS body.
pub fn controls(s: &State, k: &Kit) -> El {
    row()
        .gap(6.0)
        .center_y()
        .child(pill(k, s.obs.status.as_ref()))
        .child(
            IconButton::new(&icons::SETTINGS)
                .variant(IconButtonVariant::Ghost)
                .label("OBS connection")
                .on_press(|s: &mut Shell| open_dialog(s.stream_mut()))
                .build(k)
                .key("obs-settings"),
        )
}

/// Stream health, or what stands in the way of reading it; also places the stop and connection dialogs.
pub fn body(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let connect_button = |label: &str| {
        Button::new(label)
            .variant(ButtonVariant::Outline)
            .on_press(|s: &mut Shell| connect(s.stream_mut()))
            .build(k)
            .key("obs-connect")
    };
    let mut card = col().w_full().gap(14.0);
    card = match &s.obs.status {
        None => card.child(ui::note(k, "Checking OBS…")),
        Some(Err(message)) => card.child(ui::error_text(k, "obs-error", message)),
        Some(Ok(view)) => match &view.connection {
            ObsConnectionState::Off => card
                .child(ui::note(
                    k,
                    "Connect OBS to watch stream health, switch scenes, and start or stop streaming here.",
                ))
                .child(connect_button("Connect OBS")),
            ObsConnectionState::Connecting { address } => {
                card.child(ui::note(k, format!("Connecting to OBS at {address}…")))
            }
            ObsConnectionState::AuthFailed { message, .. } => card
                .child(ui::error_text(k, "obs-problem", message))
                .child(connect_button("Enter password")),
            ObsConnectionState::Unreachable { message, retry_at, .. } => {
                let mut card = card.child(ui::error_text(k, "obs-problem", message));
                if let Some(at) = retry_at {
                    card = card.child(ui::caption(k, format!("Next try at {}", ui::clock(at))));
                }
                card.child(connect_button("Connection settings"))
            }
            ObsConnectionState::Connected { .. } => match &view.stream {
                Some(stream) => card.child(stream_body(s, k, view, stream, layer)),
                None => card.child(ui::note(k, "Connected; reading OBS…")),
            },
        },
    };
    if let Some(error) = &s.obs.error {
        card = card.child(ui::error_text(k, "obs-command-error", error));
    }
    stop_dialog(s, k, layer);
    connect_dialog(s, k, layer);
    card
}

fn stop_dialog(s: &State, k: &Kit, layer: &mut Vec<El>) {
    Dialog::new("obs-stop", "Stop streaming?")
        .open(s.obs.confirm_stop)
        .fit()
        .width(420.0)
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.obs.confirm_stop = false
        })
        .child(col().w_full().px(16.0).child(ui::paragraph(
            k,
            "This ends the broadcast in OBS, and viewers see the stream go offline.",
        )))
        .child(
            row()
                .w_full()
                .padding(16.0)
                .gap(8.0)
                .justify_end()
                .child(
                    Button::new("Keep streaming")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut Shell| {
                            let s = s.stream_mut();
                            s.obs.confirm_stop = false
                        })
                        .build(k)
                        .key("obs-stop-cancel"),
                )
                .child(
                    Button::new("Stop streaming")
                        .variant(ButtonVariant::Danger)
                        .on_press(|s: &mut Shell| stop_stream(s.stream_mut()))
                        .build(k)
                        .key("obs-stop-confirm"),
                ),
        )
        .build(k, layer);
}

fn test_line(k: &Kit, test: &ObsTestResult) -> El {
    let r = theme::rose();
    let tone = match test.kind {
        ObsTestResultKind::Connected => r.foam,
        ObsTestResultKind::AuthFailed | ObsTestResultKind::Unreachable => r.love,
    };
    text(test.message.clone())
        .key("obs-test-result")
        .selectable(true)
        .wrap()
        .w_full()
        .font(k.ty.ui)
        .color(tone)
}

/// Host, port, password and the enable switch; Test tries them once without saving.
pub fn connect_dialog(s: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(form) = &s.obs.form else { return };
    let busy = form.busy.is_some();
    let password_hint = if form.has_password && !form.forget_password {
        "Saved; type a new one to replace it"
    } else {
        "Leave blank if OBS has no password"
    };
    let mut body = col()
        .w_full()
        .gap(12.0)
        .padding(16.0)
        .child(ui::paragraph(
            k,
            "In OBS, open Tools → WebSocket Server Settings, turn on the server, and use Show Connect Info for the port and password.",
        ))
        .child(
            Switch::new(form.enabled)
                .label("Stay connected to OBS")
                .on_toggle(|s: &mut Shell| { let s = s.stream_mut(); form_mut(s).enabled = !form_mut(s).enabled })
                .build(k)
                .key("obs-enabled"),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .child(
                    ui::labelled(
                        k,
                        "Host",
                        TextInput::new(&form.host)
                            .placeholder("127.0.0.1")
                            .label("OBS host")
                            .on_edit(|s: &mut Shell| { let s = s.stream_mut(); &mut form_mut(s).host })
                            .build(k)
                            .w_full()
                            .key("obs-host"),
                    )
                    .grow(1.0),
                )
                .child(
                    ui::labelled(
                        k,
                        "Port",
                        TextInput::new(&form.port)
                            .placeholder("4455")
                            .label("OBS WebSocket port")
                            .on_edit(|s: &mut Shell| { let s = s.stream_mut(); &mut form_mut(s).port })
                            .build(k)
                            .w(110.0)
                            .key("obs-port"),
                    )
                    .w(110.0),
                ),
        )
        .child(ui::labelled(
            k,
            "Password",
            TextInput::new(&form.password)
                .secure()
                .placeholder(password_hint)
                .label("OBS WebSocket password")
                .on_edit(|s: &mut Shell| { let s = s.stream_mut(); &mut form_mut(s).password })
                .on_submit(|s: &mut Shell, _| { let s = s.stream_mut(); save(s) })
                .build(k)
                .w_full()
                .key("obs-password"),
        ));
    if form.has_password {
        body = body.child(
            Checkbox::new(form.forget_password)
                .label("Forget the saved password")
                .on_toggle(|s: &mut Shell| {
                    let s = s.stream_mut();
                    form_mut(s).forget_password = !form_mut(s).forget_password
                })
                .build(k),
        );
    }
    body = body.child(ui::paragraph(
        k,
        "This computer or your local network only. The password is stored encrypted with this device's keyring key and is never shown again.",
    ));
    if let Some(test) = &form.test {
        body = body.child(test_line(k, test));
    }
    if let Some(error) = &form.error {
        body = body.child(ui::error_text(k, "obs-form-error", error));
    }
    body = body.child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                Button::new(if form.busy == Some(FormBusy::Testing) {
                    "Testing…"
                } else {
                    "Test connection"
                })
                .variant(ButtonVariant::Outline)
                .disabled(busy)
                .on_press(|s: &mut Shell| test(s.stream_mut()))
                .build(k)
                .key("obs-test"),
            )
            .child(row().grow(1.0))
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut Shell| {
                        let s = s.stream_mut();
                        s.obs.form = None
                    })
                    .build(k),
            )
            .child(
                Button::new(if form.busy == Some(FormBusy::Saving) {
                    "Saving…"
                } else {
                    "Save"
                })
                .variant(ButtonVariant::Contrast)
                .disabled(busy)
                .on_press(|s: &mut Shell| save(s.stream_mut()))
                .build(k)
                .key("obs-save"),
            ),
    );
    Dialog::new("obs-connect", "Connect to OBS")
        .open(true)
        .fit()
        .width(480.0)
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.obs.form = None
        })
        .child(body)
        .build(k, layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::scenes;
    use rune::{Env, Runtime};

    fn status(value: Value) -> ObsStatusView {
        serde_json::from_value(value).expect("status")
    }

    fn last_call(s: &State) -> Call {
        match s.commands.sent.last() {
            Some(Command::Call(call)) | Some(Command::Later { call, .. }) => call.clone(),
            other => panic!("no call: {other:?}"),
        }
    }

    #[test]
    fn polls_only_while_home_shows_and_obs_is_on() {
        let mut s = State::default();
        assert!(!poll(&mut s), "nothing before the window is signed in");
        scenes::home(&mut s);
        s.page = Page::Reports;
        assert!(!poll(&mut s), "nothing while Home is not on screen");
        s.page = Page::Home;
        let before = s.commands.sent.len();
        assert!(poll(&mut s));
        assert!(!poll(&mut s));
        watch(&mut s);
        assert_eq!(s.commands.sent.len(), before + 1, "one chain at a time");
        let call = last_call(&s);
        assert_eq!(call.path, "/api/obs/status");
        assert!(call.purpose.local(), "OBS is this device's own");
        receive(&mut s, Purpose::Poll, Ok(scenes::obs_status()));
        assert!(
            matches!(s.commands.sent.last(), Some(Command::Later { after, .. }) if *after == POLL)
        );
        s.page = Page::Reports;
        receive(&mut s, Purpose::Poll, Ok(scenes::obs_status()));
        assert_eq!(s.obs.chain, Chain::Idle, "the chain ends off Home");
        s.page = Page::Home;
        watch(&mut s);
        let sent = s.commands.sent.len();
        receive(
            &mut s,
            Purpose::Poll,
            Ok(
                json!({ "connection": { "kind": "off" }, "stream": null, "currentScene": null, "scenes": [], "bitrateHistory": [] }),
            ),
        );
        assert_eq!(s.commands.sent.len(), sent, "nothing to watch while off");
        assert_eq!(s.obs.chain, Chain::Resting);
        assert!(
            !poll(&mut s),
            "the frame hook leaves an OBS that is off alone"
        );
    }

    #[test]
    fn the_dialog_sends_a_new_password_once_and_keeps_a_saved_one() {
        let mut s = State::default();
        open_dialog(&mut s);
        receive(
            &mut s,
            Purpose::Settings,
            Ok(
                json!({ "enabled": true, "host": "192.168.1.20", "port": 4455, "hasPassword": true }),
            ),
        );
        save(&mut s);
        assert_eq!(
            last_call(&s).body,
            Some(
                json!({ "enabled": true, "host": "192.168.1.20", "port": 4455, "password": { "kind": "keep" } })
            )
        );
        form_mut(&mut s).busy = None;
        form_mut(&mut s).password = TextEdit::new("hunter2");
        form_mut(&mut s).port = TextEdit::new("99999");
        test(&mut s);
        assert!(
            form_mut(&mut s).error.is_some(),
            "an invalid port is caught before sending"
        );
        form_mut(&mut s).port = TextEdit::new("4456");
        test(&mut s);
        let call = last_call(&s);
        assert_eq!(call.path, "/api/obs/connection/test");
        assert_eq!(
            call.body.and_then(|body| body.get("password").cloned()),
            Some(json!({ "kind": "set", "value": "hunter2" }))
        );
        receive(
            &mut s,
            Purpose::Test,
            Ok(json!({ "kind": "auth_failed", "message": "OBS rejected the password." })),
        );
        assert!(form_mut(&mut s).test.is_some());
        save(&mut s);
        receive(
            &mut s,
            Purpose::Save,
            Ok(
                json!({ "enabled": true, "host": "192.168.1.20", "port": 4456, "hasPassword": true }),
            ),
        );
        assert!(s.obs.form.is_none(), "saving closes the dialog");
        assert_eq!(last_call(&s).purpose, AppPurpose::Obs(Purpose::Poll));
    }

    #[test]
    fn commands_report_failures_without_retrying() {
        let mut s = State::default();
        s.obs.status = Some(Ok(status(scenes::obs_status())));
        set_scene(&mut s, "Gameplay");
        assert!(
            s.commands.sent.is_empty(),
            "the current scene is not sent again"
        );
        set_scene(&mut s, "Just chatting");
        assert_eq!(
            last_call(&s).body,
            Some(json!({ "kind": "set_scene", "sceneName": "Just chatting" }))
        );
        assert!(s.obs.sending);
        let failure = ServiceError::Local(
            "OBS did not confirm. It may or may not have run; check OBS before trying again."
                .into(),
        );
        let sent = s.commands.sent.len();
        receive(&mut s, Purpose::Command, Err(failure));
        assert!(!s.obs.sending);
        assert!(s.obs.error.is_some());
        assert_eq!(s.commands.sent.len(), sent, "nothing is retried");
    }

    fn runtime(scene: fn(&mut State)) -> Runtime<Shell> {
        let mut state = State::default();
        scene(&mut state);
        let mut rt = Runtime::new(
            crate::testing::shell(state),
            crate::testing::shelled!(scenes::view),
            (1100.0, 900.0),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        rt
    }

    fn text_of(rt: &Runtime<Shell>, key: &str) -> String {
        rt.elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .and_then(|element| element.text)
            .unwrap_or_default()
    }

    fn press(rt: &mut Runtime<Shell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn the_card_shows_stream_health_and_confirms_before_stopping() {
        let mut rt = runtime(scenes::obs);
        assert_eq!(text_of(&rt, "obs-bitrate"), "6,012 kbps");
        assert_eq!(text_of(&rt, "obs-dropped"), "14 (0.04%)");
        assert_eq!(text_of(&rt, "obs-cpu"), "7.4%");
        assert!(rt.find("obs-sparkline").is_some());
        press(&mut rt, "obs-stop");
        assert!(rt.state.stream().obs.confirm_stop);
        let commands = |rt: &Runtime<Shell>| {
            rt.state
                .stream()
                .commands
                .sent
                .iter()
                .filter(|command| matches!(command, Command::Call(call) if call.path == "/api/obs/commands"))
                .count()
        };
        assert_eq!(commands(&rt), 0, "stopping waits for the confirmation");
        press(&mut rt, "obs-stop-confirm");
        assert_eq!(commands(&rt), 1);
        let call = last_call(rt.state.stream());
        assert_eq!(call.path, "/api/obs/commands");
        assert_eq!(
            call.body,
            Some(json!({ "kind": "stop_stream", "confirmed": true }))
        );
        assert!(!rt.state.stream().obs.confirm_stop);
    }

    #[test]
    fn an_unconnected_card_opens_the_connection_dialog() {
        let mut rt = runtime(scenes::obs_off);
        press(&mut rt, "obs-connect");
        assert!(rt.state.stream().obs.form.is_some());
        assert!(rt.find("obs-password").is_some());
        assert_eq!(last_call(rt.state.stream()).path, "/api/obs/connection");
    }
}
