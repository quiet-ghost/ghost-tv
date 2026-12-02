//! Home as a stream dashboard: a hero with the stream's state and numbers, one strip of quick actions, then panels
//! the owner arranges (Customize): what is running now, the live activity feed, the workspace, stream health and
//! chat. Panels sit in two columns that share a row on a wide window and stack on a narrow one.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::tok::TextStyle;
use rune::{Color, El, SurfaceFit, col, el, icon, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Dialog, IconButton, IconButtonVariant, Kit};
use stream_contract::{
    CallsValue, GiveawaysValue, HostTunnelState, TwitchStreamBroadcast, TwitchStreamPollStatus,
    TwitchStreamPredictionStatus, TwitchStreamSnapshot,
};

use super::home::{self, Modal};
use super::home_layout::{
    self, ActivityFilter, DIVIDER, Feed, KINDS, Layouts, MAIN_MIN, SIDE_MIN, Split,
};
use super::home_quick::{self, QuickActions};
use super::home_switcher;
use super::{
    chat, obs, panel_automod, panel_goals, panel_modactions, panel_mods, panel_preview,
    panel_rewards, panel_stats, panel_unban, panel_whispers,
};
use crate::app::state::{Command, Page, Pending, State, StreamStatus};
use crate::app::{icons, settings, theme, ui};

use stream_contract::TwitchStreamSnapshotBroadcast as Broadcast;
use stream_contract::TwitchStreamSnapshotFollowers as Followers;
use stream_contract::TwitchStreamSnapshotPoll as PollPart;
use stream_contract::TwitchStreamSnapshotPrediction as PredictionPart;
use stream_contract::TwitchStreamSnapshotSubscribers as Subscribers;

pub use super::home_layout::{Column, PanelId, Slot, default_layout};
use rune_kit::{Menu, MenuItem, Placement};

/// Whether Home shows this device's own dashboard (not a joined workspace's).
pub fn on_home(s: &State) -> bool {
    s.page == Page::Home
        && s.onboarding.is_none()
        && s.signed_in()
        && super::workspaces::current(s).is_none()
}

/// Whether `panel` is on screen: Home shows this device's own dashboard with it visible.
pub fn shows(s: &State, panel: PanelId) -> bool {
    on_home(s)
        && layout(s)
            .iter()
            .any(|slot| slot.panel == panel && slot.visible)
}

/// A menu open on Home; one at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeMenu {
    /// The layout switcher.
    Layouts,
    /// An Activity feed's filter.
    Filter(Feed),
    /// Customize mode's quick actions to add.
    AddAction,
    /// Slow mode's wait.
    SlowWait,
}

/// Whether the layout dialog names a new layout or renames the shown one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Naming {
    New,
    Rename,
}

/// A dialog opened from the toolbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeDialog {
    NameLayout(Naming),
    /// Deleting the shown layout, waiting for confirmation.
    DeleteLayout,
    /// Turning Shield Mode on, waiting for confirmation.
    ConfirmShield,
    /// Clearing chat, waiting for confirmation.
    ConfirmClear,
    Announcement,
}

/// The column divider: at rest, under the pointer, or being dragged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Divider {
    #[default]
    Rest,
    Hover,
    Dragging,
}

/// Opens `menu`, or closes it when it is the one open.
pub fn toggle_menu(s: &mut State, menu: HomeMenu) {
    s.home.menu = if s.home.menu == Some(menu) {
        None
    } else {
        Some(menu)
    };
}

/// The layout on screen: the shown saved layout's panels, with any it lacks appended from the default.
pub fn layout(s: &State) -> Vec<Slot> {
    home_layout::filled(&s.home.layouts.current().slots)
}

/// Whether `panel` is on screen in the layout shown.
pub fn shown(s: &State, panel: PanelId) -> bool {
    layout(s)
        .iter()
        .any(|slot| slot.panel == panel && slot.visible)
}

/// Shows the saved layouts, unless the owner is arranging panels right now or a newer arrangement is being saved.
pub fn adopt(s: &mut State) {
    if s.home.customizing || settings::saving_home(s) {
        return;
    }
    if let Some(preferences) = &s.settings.preferences {
        s.home.layouts = Layouts::from_preferences(preferences);
        s.home.quick = QuickActions::from_preferences(preferences);
    }
}

/// Saves the layouts, with the arrangement on screen as the shown one.
pub(crate) fn save_layout(s: &mut State) {
    let layouts = s.home.layouts.json();
    settings::save_home(
        s,
        settings::Patch {
            layouts: Some(layouts),
            ..settings::Patch::default()
        },
    );
}

fn edit_layout(s: &mut State, change: impl FnOnce(&mut Vec<Slot>)) {
    let mut slots = layout(s);
    change(&mut slots);
    s.home.layouts.current_mut().slots = slots;
}

/// A panel being dragged by its title bar: where the pointer started (window points), how far it has travelled, and
/// where the panel would land if dropped now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelDrag {
    pub panel: PanelId,
    pub from: [f32; 2],
    pub dx: f32,
    pub dy: f32,
    pub target: Option<(Column, usize)>,
}

/// Where the panels and the two columns were laid out (window points), for working out drop places.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rects {
    pub panels: Vec<(PanelId, [f32; 4])>,
    pub main: Option<[f32; 4]>,
    pub side: Option<[f32; 4]>,
    /// The row holding both columns.
    pub columns: Option<[f32; 4]>,
}

impl Rects {
    fn panel(&self, panel: PanelId) -> Option<[f32; 4]> {
        self.panels
            .iter()
            .find(|(known, _)| *known == panel)
            .map(|(_, rect)| *rect)
    }

    fn set_panel(&mut self, panel: PanelId, rect: [f32; 4]) {
        match self.panels.iter_mut().find(|(known, _)| *known == panel) {
            Some(entry) => entry.1 = rect,
            None => self.panels.push((panel, rect)),
        }
    }
}

fn inside(rect: [f32; 4], x: f32, y: f32) -> bool {
    x >= rect[0] && x <= rect[0] + rect[2] && y >= rect[1] && y <= rect[1] + rect[3]
}

/// Where a dragged panel would land with the pointer at `(x, y)`: the column under the pointer (the main one when
/// neither is), and the place among that column's other shown panels, by their middles.
pub fn drop_target(
    rects: &Rects,
    slots: &[Slot],
    dragged: PanelId,
    x: f32,
    y: f32,
) -> (Column, usize) {
    let column = match (rects.side, rects.main) {
        (Some(side), _) if inside(side, x, y) => Column::Side,
        (_, Some(main)) if inside(main, x, y) => Column::Main,
        // Beside the columns: whichever is nearer horizontally.
        (Some(side), Some(main))
            if (x - (side[0] + side[2] / 2.0)).abs() < (x - (main[0] + main[2] / 2.0)).abs() =>
        {
            Column::Side
        }
        _ => Column::Main,
    };
    let index = slots
        .iter()
        .filter(|slot| slot.column == column && slot.visible && slot.panel != dragged)
        .filter_map(|slot| rects.panel(slot.panel))
        .filter(|rect| rect[1] + rect[3] / 2.0 < y)
        .count();
    (column, index)
}

/// Moves `panel` to `column`, before the `index`-th of that column's other shown panels.
pub fn move_panel(slots: &mut Vec<Slot>, panel: PanelId, column: Column, index: usize) {
    let Some(from) = slots.iter().position(|slot| slot.panel == panel) else {
        return;
    };
    let mut moving = slots.remove(from);
    moving.column = column;
    moving.visible = true;
    let places: Vec<usize> = slots
        .iter()
        .enumerate()
        .filter(|(_, slot)| slot.column == column && slot.visible)
        .map(|(at, _)| at)
        .collect();
    let at = match places.get(index) {
        Some(at) => *at,
        None => places.last().map_or(slots.len(), |last| last + 1),
    };
    slots.insert(at, moving);
}

/// The title bar's drag: the panel follows the pointer, the drop place updates as it moves, and releasing moves the
/// panel there and saves the layout. A press that barely moves, or a drag Escape cancels, changes nothing.
/// `point` is the pointer in window points; `travel` how far it has moved since the press.
fn drag_step(
    s: &mut State,
    panel: PanelId,
    phase: rune::Phase,
    cancelled: bool,
    point: [f32; 2],
    travel: [f32; 2],
) {
    match phase {
        rune::Phase::Down => {
            s.home.drag = Some(PanelDrag {
                panel,
                from: point,
                dx: 0.0,
                dy: 0.0,
                target: None,
            });
        }
        rune::Phase::Move => {
            let slots = layout(s);
            if let Some(current) = s.home.drag.as_mut() {
                current.dx = travel[0];
                current.dy = travel[1];
                if travel[0].abs() + travel[1].abs() > 4.0 {
                    current.target = Some(drop_target(
                        &s.home.rects,
                        &slots,
                        panel,
                        point[0],
                        point[1],
                    ));
                }
            }
        }
        rune::Phase::Up => {
            let target = s.home.drag.take().and_then(|current| current.target);
            if let Some((column, index)) = target.filter(|_| !cancelled) {
                edit_layout(s, |slots| move_panel(slots, panel, column, index));
                save_layout(s);
            }
        }
    }
}

fn set_visible(s: &mut State, panel: PanelId, visible: bool) {
    let extra = panel.feed().is_some_and(Feed::extra);
    edit_layout(s, |slots| {
        // An extra Activity feed hidden is gone, with its filter.
        if extra && !visible {
            slots.retain(|slot| slot.panel != panel);
        } else if let Some(slot) = slots.iter_mut().find(|slot| slot.panel == panel) {
            slot.visible = visible;
        }
    });
    if extra
        && !visible
        && let Some(feed) = panel.feed()
    {
        s.home
            .layouts
            .current_mut()
            .set_filter(feed, ActivityFilter::All);
    }
    // A preview shown again fetches its frame now rather than with the next snapshot.
    panel_preview::refresh(s);
}

fn snapshot(s: &State) -> Option<&TwitchStreamSnapshot> {
    match &s.home.snapshot {
        Some(Ok(snapshot)) => Some(snapshot),
        _ => None,
    }
}

fn number(k: &Kit, key: &'static str, value: String, label: &str) -> El {
    col()
        .items_end()
        .gap(0.0)
        .child(
            text(value)
                .key(key)
                .font(TextStyle {
                    size: 22.0,
                    weight: 600.0,
                    line_height: 28.0,
                    ..k.ty.body_medium
                })
                .color(k.c.text_base),
        )
        .child(ui::caption(k, label))
}

/// The stream at a glance: thumbnail with its live state, the title (click to edit), the numbers and OBS health.
fn hero(s: &State, k: &Kit) -> El {
    let r = theme::rose();
    let snapshot = snapshot(s);
    let (badge, viewers, thumbnail) = match snapshot.map(|snapshot| &snapshot.broadcast) {
        Some(Broadcast::Ready {
            value:
                TwitchStreamBroadcast::Live {
                    viewers,
                    uptime_seconds,
                    thumbnail_url,
                    ..
                },
        }) => (
            home::status(k, format!("LIVE {}", home::span(*uptime_seconds)), r.love),
            home::grouped(*viewers),
            s.images.pixels(thumbnail_url),
        ),
        Some(Broadcast::Ready {
            value: TwitchStreamBroadcast::Offline,
        }) => (
            home::status(k, "Offline".into(), r.subtle),
            "—".into(),
            None,
        ),
        Some(Broadcast::Unavailable { .. }) => (
            home::status(k, "Status unknown".into(), r.gold),
            "—".into(),
            None,
        ),
        None => (
            home::status(k, "Reading Twitch…".into(), r.subtle),
            "—".into(),
            None,
        ),
    };
    let followers = match snapshot.map(|snapshot| &snapshot.followers) {
        Some(Followers::Ready { value }) => home::grouped(*value),
        _ => "—".into(),
    };
    let subscribers = match snapshot.map(|snapshot| &snapshot.subscribers) {
        Some(Subscribers::Ready { value }) => home::grouped(value.total),
        _ => "—".into(),
    };
    let (title, detail) = match snapshot {
        Some(snapshot) => (
            snapshot.info.title.to_string(),
            format!(
                "{} · {}",
                snapshot
                    .info
                    .category
                    .as_ref()
                    .map_or("No category", |category| category.name.as_str()),
                home::language_name(snapshot.info.language.as_str())
            ),
        ),
        None => ("Your stream".to_string(), String::new()),
    };
    let picture = match thumbnail {
        Some(pixels) => el()
            .w(208.0)
            .h(117.0)
            .radius(k.radius.md)
            .pixels_fit(&pixels, SurfaceFit::Fill),
        None => row()
            .w(208.0)
            .h(117.0)
            .radius(k.radius.md)
            .fill(k.c.layer_02)
            .center_y()
            .justify_center()
            .child(icon(&icons::TV, 24.0).color(k.c.icon_faint)),
    };
    let thumb = col()
        .w(208.0)
        .h(117.0)
        .child(picture)
        .child(badge.absolute(8.0, 8.0));
    let edit = IconButton::new(&icons::PENCIL)
        .variant(IconButtonVariant::Ghost)
        .label("Edit stream info")
        .help("Edit title, category, tags and labels")
        .disabled(snapshot.is_none())
        .on_press(|s: &mut Shell| {
            let s = s.stream_mut();
            s.home.editing = true;
            s.home.error = None;
        })
        .build(k)
        .key("edit-stream");
    let mut tools = row().gap(4.0).center_y().child(obs::summary(s, k)).child(
        IconButton::new(&icons::REFRESH)
            .variant(IconButtonVariant::Ghost)
            .label("Refresh")
            .on_press(|s: &mut Shell| home::refresh(s.stream_mut()))
            .build(k)
            .key("refresh-overview"),
    );
    if let Some(login) = s.channel_login() {
        let url = format!("https://www.twitch.tv/popout/{login}/chat?popout=");
        tools = tools.child(
            IconButton::new(&icons::EXTERNAL)
                .variant(IconButtonVariant::Ghost)
                .label("Open Twitch chat in the browser")
                .on_press_tx(move |s: &mut Shell, tx| {
                    let s = s.stream_mut();
                    if tx.open_url(&url).is_err() {
                        s.notice = Some(format!("Could not open the browser. Visit {url}."));
                    }
                })
                .build(k)
                .key("open-chat"),
        );
    }
    row()
        .key("stream-header")
        .w_full()
        .gap(20.0)
        .padding(16.0)
        .center_y()
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .child(thumb)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(6.0)
                .child(
                    row()
                        .key("heading")
                        .gap(6.0)
                        .center_y()
                        .child(
                            text(title)
                                .key("stream-title")
                                .font(TextStyle {
                                    size: 24.0,
                                    weight: 600.0,
                                    line_height: 30.0,
                                    ..k.ty.body_medium
                                })
                                .color(k.c.text_base)
                                .truncate()
                                .shrink()
                                .min_w(0.0),
                        )
                        .child(edit),
                )
                .child(
                    text(detail)
                        .key("stream-category")
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .truncate(),
                ),
        )
        .child(
            col()
                .gap(12.0)
                .items_end()
                .child(
                    row()
                        .gap(28.0)
                        .child(number(k, "stream-viewers", viewers, "viewers"))
                        .child(number(k, "stream-followers", followers, "followers"))
                        .child(number(k, "stream-subscribers", subscribers, "subs")),
                )
                .child(tools),
        )
}

/// A panel's title; an Activity feed's names what it lists ("Activity · Subs").
pub fn title(s: &State, panel: PanelId) -> String {
    let filter = panel
        .feed()
        .and_then(|feed| s.home.layouts.current().filter(feed).label());
    match filter {
        Some(filter) => format!("{} · {filter}", panel.title()),
        None => panel.title().to_string(),
    }
}

/// One panel: a slim title bar (with its arrange controls in Customize mode) over its padded body.
fn tile(s: &State, k: &Kit, slot: Slot, extra: Option<El>, body: El) -> El {
    framed(
        s,
        k,
        slot,
        extra,
        col().w_full().padding(16.0).gap(14.0).child(body),
    )
}

/// A panel's frame and title bar around `content`, which runs to its edges.
fn framed(s: &State, k: &Kit, slot: Slot, extra: Option<El>, content: El) -> El {
    let panel = slot.panel;
    let dragging = s.home.drag.filter(|drag| drag.panel == panel);
    // The title bar is the handle: grab it anywhere to move the panel.
    let mut bar = row()
        .key(format!("panel-grip-{}", panel.key()))
        .w_full()
        .h(36.0)
        .pl(10.0)
        .pr(16.0)
        .gap(6.0)
        .center_y()
        .cursor(if dragging.is_some() {
            rune::Cursor::Grabbing
        } else {
            rune::Cursor::Grab
        })
        .on_drag(move |s: &mut Shell, drag: &mut rune::Drag, _| {
            let s = s.stream_mut();
            drag_step(
                s,
                panel,
                drag.phase,
                drag.cancelled(),
                drag.window_point(),
                [drag.dx, drag.dy],
            )
        })
        .child(icon(&icons::GRIP, 14.0).color(k.c.icon_faint))
        .child(
            text(title(s, panel).to_uppercase())
                .key(format!("panel-title-{}", panel.key()))
                .font(k.ty.small_medium)
                .color(k.c.text_faint)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(spacer());
    if let Some(extra) = extra {
        bar = bar.child(extra);
    }
    if s.home.customizing {
        bar = bar.child(
            IconButton::new(&icons::EYE_OFF)
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .label("Hide panel")
                .help("Hide panel")
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    set_visible(s, panel, false)
                })
                .build(k)
                .key(format!("panel-hide-{}", panel.key())),
        );
    }
    let mut tile = col()
        .key(format!("panel-{}", panel.key()))
        .w_full()
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .on_layout_tx(move |s: &mut Shell, rect, tx| {
            let s = s.stream_mut();
            tx.live_only();
            s.home.rects.set_panel(panel, rect);
        })
        .child(bar)
        .child(ui::divider(k))
        .child(content);
    if let Some(drag) = dragging {
        // Lifted over the others, following the pointer.
        tile = k
            .elevate(tile.border(1.0, k.c.border_focus), &k.elevation.raised)
            .offset(drag.dx, drag.dy)
            .raise();
    }
    tile
}

/// What is running on the channel: a live poll or prediction with its controls, and the next ad break.
fn now(s: &State, k: &Kit) -> El {
    let Some(snapshot) = snapshot(s) else {
        return match &s.home.snapshot {
            Some(Err(message)) => ui::error_text(k, "stream-unavailable", message),
            _ => ui::paragraph(k, "Reading your channel from Twitch…"),
        };
    };
    let mut body = col().w_full().gap(16.0);
    let mut running = false;
    if let PollPart::Ready { value: Some(poll) } = &snapshot.poll
        && poll.status == TwitchStreamPollStatus::Active
    {
        running = true;
        body = body.child(home::poll_card(
            s,
            k,
            &snapshot.poll,
            !home::missing(snapshot, "channel:manage:polls"),
        ));
    }
    if let PredictionPart::Ready {
        value: Some(prediction),
    } = &snapshot.prediction
        && matches!(
            prediction.status,
            TwitchStreamPredictionStatus::Active | TwitchStreamPredictionStatus::Locked
        )
    {
        if running {
            body = body.child(ui::divider(k));
        }
        running = true;
        body = body.child(home::prediction_card(
            s,
            k,
            &snapshot.prediction,
            !home::missing(snapshot, "channel:manage:predictions"),
        ));
    }
    if !running {
        body = body.child(
            // The buttons move under the sentence when the panel is too narrow for one line.
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .key("now-idle")
                .child(ui::caption(k, "No poll or prediction running.").grow(1.0))
                .child(
                    row()
                        .grow(1.0)
                        .gap(8.0)
                        .justify_end()
                        .child(
                            Button::new("Start a poll")
                                .variant(ButtonVariant::Ghost)
                                .control_size(ControlSize::Regular)
                                .on_press(|s: &mut Shell| {
                                    let s = s.stream_mut();
                                    home::open_modal(s, Modal::Poll)
                                })
                                .build(k)
                                .key("poll-new"),
                        )
                        .child(
                            Button::new("Start a prediction")
                                .variant(ButtonVariant::Ghost)
                                .control_size(ControlSize::Regular)
                                .on_press(|s: &mut Shell| {
                                    let s = s.stream_mut();
                                    home::open_modal(s, Modal::Prediction)
                                })
                                .build(k)
                                .key("prediction-new"),
                        ),
                ),
        );
    }
    body.child(ui::divider(k))
        .child(home::ads_card(s, k, snapshot))
}

/// One workspace row: a status dot, what it is, its state, and the page it opens.
fn workspace_row(k: &Kit, key: &'static str, label: &str, value: String, tone: Color) -> El {
    row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(el().w(8.0).h(8.0).radius(4.0).fill(tone))
        .child(ui::caption(k, label).w(90.0))
        .child(
            text(value)
                .key(key)
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        )
}

fn openable(k: &Kit, line: El, key: &'static str, page: Page) -> El {
    k.interactive(line.px(8.0).py(6.0).radius(k.radius.md))
        .key(format!("open-{key}"))
        .on_press(move |s: &mut Shell| {
            let s = s.stream_mut();
            s.open(page)
        })
}

/// Hosting, the hunt, the giveaway and game calls.
fn workspace(s: &State, k: &Kit) -> El {
    let r = theme::rose();
    let live = s.live.as_ref();
    let mut body = col().w_full().gap(2.0);
    if let Some(remote) = &s.remote {
        let busy = s.pending == Some(Pending::Hosting);
        let (value, tone, start) = match &remote.state {
            HostTunnelState::Off => ("Off".to_string(), k.c.text_faint, true),
            HostTunnelState::Connecting => ("Connecting…".to_string(), r.gold, false),
            HostTunnelState::Online { .. } => ("Online".to_string(), r.foam, false),
            HostTunnelState::Reconnecting { .. } => ("Reconnecting…".to_string(), r.gold, false),
            HostTunnelState::Failed { message, .. } => (message.clone(), r.love, false),
        };
        let control = if start && !remote.consented {
            Button::new("Set up")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    settings::open(s);
                    s.settings.section = settings::Section::Hosting;
                })
                .build(k)
                .key("start-hosting")
        } else if start {
            Button::new("Start")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .disabled(busy)
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.send(Command::StartHosting, Some(Pending::Hosting))
                })
                .build(k)
                .key("start-hosting")
        } else {
            Button::new("Stop")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .disabled(busy)
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.send(Command::StopHosting, Some(Pending::Hosting))
                })
                .build(k)
                .key("stop-hosting")
        };
        body = body.child(
            row()
                .w_full()
                .px(8.0)
                .gap(8.0)
                .center_y()
                .child(workspace_row(k, "hosting-status", "Hosting", value, tone).grow(1.0))
                .child(control),
        );
    }
    if s.enabled(Page::Hunts) {
        let (hunt, tone) = match live.and_then(|live| live.hunt.as_ref()?.active.as_ref()) {
            Some(active) => (
                format!("{} · {} to open", active.title, active.summary.remaining),
                r.iris,
            ),
            None => ("No active hunt".to_string(), k.c.text_faint),
        };
        body = body.child(openable(
            k,
            workspace_row(k, "hunt", "Bonus hunt", hunt, tone),
            "hunt",
            Page::Hunts,
        ));
    }
    let (giveaway, tone) = match live.and_then(|live| live.giveaways.as_ref()) {
        Some(GiveawaysValue::Available { snapshot }) => (
            format!(
                "{} · {} eligible",
                count(snapshot.entry_total, "entry", "entries"),
                snapshot.eligible_count
            ),
            r.foam,
        ),
        Some(GiveawaysValue::Unavailable { .. }) => ("Unavailable".to_string(), r.gold),
        None => ("—".to_string(), k.c.text_faint),
    };
    body = body.child(openable(
        k,
        workspace_row(k, "giveaways", "Giveaway", giveaway, tone),
        "giveaways",
        Page::Giveaways,
    ));
    if !s.enabled(Page::Calls) {
        return body;
    }
    let (calls, tone) = match live.and_then(|live| live.calls.as_ref()) {
        Some(CallsValue::Available { snapshot }) => (
            format!(
                "{} · {}",
                count(snapshot.game_total, "game", "games"),
                count(snapshot.viewer_count, "viewer", "viewers")
            ),
            r.love,
        ),
        Some(CallsValue::Unavailable { .. }) => ("Unavailable".to_string(), r.gold),
        None => ("—".to_string(), k.c.text_faint),
    };
    body.child(openable(
        k,
        workspace_row(k, "calls", "Game calls", calls, tone),
        "calls",
        Page::Calls,
    ))
}

/// `n` with its noun: "1 game", "3 games".
fn count(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A short "how long ago": seconds, minutes, hours or days.
pub(crate) fn ago(seconds: i64) -> String {
    match seconds.max(0) {
        0..60 => "now".to_string(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

/// Follows, subs, cheers, raids and redemptions as they happen, newest first: those `feed` lists.
fn activity(s: &State, k: &Kit, feed: Feed) -> El {
    let r = theme::rose();
    let key = match feed {
        Feed::First => "activity-feed".to_string(),
        other => format!("activity-feed-{}", other.panel().key()),
    };
    let Some(snapshot) = snapshot(s) else {
        return ui::note(k, "Reading your channel from Twitch…");
    };
    let filter = s.home.layouts.current().filter(feed);
    let items: Vec<_> = snapshot
        .activity
        .iter()
        .filter(|item| filter.includes(item.kind))
        .take(30)
        .collect();
    if items.is_empty() {
        let empty = match filter.label() {
            None => "Follows, subs, cheers, raids and redemptions appear here as they happen."
                .to_string(),
            Some(label) => format!(
                "No {} since you connected. They appear here as they happen.",
                label.to_lowercase()
            ),
        };
        return col().w_full().key(key).child(ui::note(k, empty));
    }
    let now = snapshot.fetched_at.as_str();
    let mut list = col().w_full().gap(2.0).key(key);
    for item in items {
        let kind = serde_json::to_value(item.kind)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_default();
        let (glyph, tone, verb): (&'static rune::Icon, Color, &str) = match kind.as_str() {
            "follow" => (&icons::HEART, r.love, "followed"),
            "subscribe" => (&icons::STAR, r.iris, "subscribed"),
            "resubscribe" => (&icons::STAR, r.iris, "resubscribed"),
            "gift" => (&icons::GIFT, r.iris, "gifted"),
            "cheer" => (&icons::GEM, r.foam, "cheered"),
            "raid" => (&icons::ROCKET, r.gold, "raided"),
            "redemption" => (&icons::SPARKLES, r.rose, "redeemed"),
            "hype_train" => (&icons::FLAME, r.gold, "Hype train started"),
            _ => (&icons::INFO, k.c.text_muted, ""),
        };
        let who = match &item.actor {
            Some(actor) => format!("{} {verb}", actor.as_str()),
            None if kind == "hype_train" => verb.to_string(),
            None => format!("Anonymous {verb}"),
        };
        let mut words = col().grow(1.0).min_w(0.0).gap(1.0).child(
            text(who)
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .truncate(),
        );
        // A follow has nothing to add beyond its line.
        if kind != "follow" && !item.detail.as_str().is_empty() {
            words = words.child(ui::caption(k, item.detail.as_str()).truncate());
        }
        if let Some(message) = &item.message {
            words = words.child(
                text(format!("“{}”", message.as_str()))
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .wrap()
                    .w_full(),
            );
        }
        let when = home::between(item.at.as_str(), now)
            .map(ago)
            .unwrap_or_default();
        list = list.child(
            row()
                .w_full()
                .gap(12.0)
                .py(6.0)
                .items_start()
                .child(
                    row()
                        .w(28.0)
                        .h(28.0)
                        .radius(14.0)
                        .fill(k.alpha(tone, 0.14))
                        .center_y()
                        .justify_center()
                        .child(icon(glyph, 14.0).color(tone)),
                )
                .child(words)
                .child(ui::caption(k, when)),
        );
    }
    list
}

/// Whether live updates are flowing, shown beside the Now panel's title.
fn updates_badge(s: &State, k: &Kit) -> El {
    let r = theme::rose();
    let (label, tone) = match (&s.stream, &s.home.interrupted) {
        (Some(StreamStatus::Live), None) => ("Live updates", r.foam),
        (Some(StreamStatus::Live), Some(_)) | (Some(StreamStatus::Interrupted(_)), _) => {
            ("Reconnecting…", r.gold)
        }
        (None, _) => ("Connecting…", r.gold),
        (Some(StreamStatus::Closed(_)), _) => ("Updates off", r.love),
    };
    row()
        .gap(6.0)
        .center_y()
        .child(el().w(6.0).h(6.0).radius(3.0).fill(tone))
        .child(
            text(label)
                .key("stream")
                .font(k.ty.small)
                .color(k.c.text_muted),
        )
}

fn set_filter(s: &mut State, feed: Feed, filter: ActivityFilter) {
    s.home.layouts.current_mut().set_filter(feed, filter);
    save_layout(s);
}

/// An Activity feed's filter: everything, or the kinds checked. Kinds toggle with the menu left open; All closes it.
fn filter_menu(s: &State, k: &Kit, layer: &mut Vec<El>, feed: Feed) -> El {
    let filter = s.home.layouts.current().filter(feed);
    let open = s.home.menu == Some(HomeMenu::Filter(feed));
    let key = feed.panel().key();
    let trigger = IconButton::new(&icons::FILTER)
        .variant(if filter == ActivityFilter::All {
            IconButtonVariant::Ghost
        } else {
            IconButtonVariant::Neutral
        })
        .control_size(ControlSize::Small)
        .label("Filter activity")
        .help("Choose what this feed lists")
        .expanded(open)
        .on_press(move |s: &mut Shell| {
            let s = s.stream_mut();
            toggle_menu(s, HomeMenu::Filter(feed))
        })
        .build(k)
        .key(format!("activity-filter-{key}"));
    let mut menu = Menu::new(format!("activity-filter-menu-{key}"))
        .trigger(trigger)
        .open(open)
        .placement(Placement::BottomEnd)
        .min_width(200.0)
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.home.menu = None
        })
        .item(
            MenuItem::new("All activity")
                .checked(filter == ActivityFilter::All)
                .on_select(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    s.home.menu = None;
                    set_filter(s, feed, ActivityFilter::All);
                }),
        )
        .separator();
    for (kind, name) in KINDS {
        menu = menu.item(
            MenuItem::new(name)
                .checked(filter != ActivityFilter::All && filter.includes(kind))
                .on_select(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    let filter = s.home.layouts.current().filter(feed).toggled(kind);
                    set_filter(s, feed, filter);
                }),
        );
    }
    menu.build(k, layer)
}

fn panel(s: &State, k: &Kit, layer: &mut Vec<El>, slot: Slot) -> El {
    match slot.panel {
        PanelId::Now => tile(s, k, slot, Some(updates_badge(s, k)), now(s, k)),
        PanelId::Activity | PanelId::Activity2 | PanelId::Activity3 | PanelId::Activity4 => {
            let feed = slot.panel.feed().unwrap_or(Feed::First);
            let filter = filter_menu(s, k, layer, feed);
            tile(s, k, slot, Some(filter), activity(s, k, feed))
        }
        PanelId::Workspace => tile(s, k, slot, None, workspace(s, k)),
        PanelId::Health => tile(
            s,
            k,
            slot,
            Some(obs::controls(s, k)),
            obs::body(s, k, layer),
        ),
        PanelId::Chat => framed(s, k, slot, None, chat_body(s, k, layer)),
        PanelId::ModActions => tile(s, k, slot, None, panel_modactions::body(s, k)),
        PanelId::Automod => tile(
            s,
            k,
            slot,
            panel_automod::count(s, k),
            panel_automod::body(s, k),
        ),
        PanelId::UnbanRequests => tile(
            s,
            k,
            slot,
            Some(panel_unban::controls(s, k)),
            panel_unban::body(s, k),
        ),
        PanelId::ActiveMods => tile(s, k, slot, panel_mods::count(s, k), panel_mods::body(s, k)),
        PanelId::Goals => tile(s, k, slot, None, panel_goals::body(k, snapshot(s))),
        PanelId::Stats => tile(s, k, slot, None, panel_stats::body(k, snapshot(s))),
        PanelId::Preview => tile(s, k, slot, None, panel_preview::body(s, k, snapshot(s))),
        PanelId::Rewards => tile(
            s,
            k,
            slot,
            Some(panel_rewards::controls(s, k)),
            panel_rewards::body(s, k, layer),
        ),
        PanelId::Whispers => tile(
            s,
            k,
            slot,
            Some(panel_whispers::controls(s, k)),
            panel_whispers::body(s, k),
        ),
    }
}

/// The Chat panel's height in points, kept for the session: dragged within a readable range, and drawn no taller
/// than the page leaves room for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChatHeight(f32);

impl ChatHeight {
    pub const MIN: f32 = 320.0;
    pub const MAX: f32 = 1400.0;
    /// What a short window still draws: the page scrolls to the rest of the panel.
    const FLOOR: f32 = 240.0;
    /// The page's padding, the panel's title bar and the resize handle, with a little room to spare.
    const CHROME: f32 = 120.0;

    pub fn new(points: f32) -> Self {
        if points.is_finite() {
            Self(points.round().clamp(Self::MIN, Self::MAX))
        } else {
            Self::default()
        }
    }

    /// The height drawn in a page `viewport` points tall: the chosen one, held to what fits beside the panel's chrome.
    pub fn within(self, viewport: Option<f32>) -> f32 {
        match viewport {
            Some(viewport) => self.0.min((viewport - Self::CHROME).max(Self::FLOOR)),
            None => self.0,
        }
    }
}

impl Default for ChatHeight {
    fn default() -> Self {
        Self(600.0)
    }
}

/// The Chat panel's body: the owner's own chat at the chosen height, over a handle that drags its bottom edge at
/// once; Escape puts the height back.
fn chat_body(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let height = s.home.chat_height.within(s.home.viewport);
    let handle = row()
        .key("home-chat-resize")
        .w_full()
        .h(12.0)
        .center()
        .cursor(rune::Cursor::ResizeRow)
        .label("Resize chat")
        .help(format!("{} pt · drag to resize", height.round()))
        .on_drag(move |s: &mut Shell, drag: &mut rune::Drag, _| {
            let s = s.stream_mut();
            match drag.phase {
                rune::Phase::Down => drag.data = height,
                rune::Phase::Move => s.home.chat_height = ChatHeight::new(drag.data + drag.dy),
                rune::Phase::Up if drag.cancelled() => {
                    s.home.chat_height = ChatHeight::new(drag.data)
                }
                rune::Phase::Up => {}
            }
        })
        .child(row().w(36.0).h(3.0).radius(1.5).fill(k.c.border_weak));
    col()
        .w_full()
        .child(
            col()
                .key("home-chat-body")
                .w_full()
                .h(height)
                .min_h(0.0)
                .child(chat::home_panel(s, k, layer)),
        )
        .child(handle)
}

/// The quick actions as one strip (its editor in Customize mode), then the layout switcher and Customize.
fn toolbar(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let customize = if s.home.customizing {
        row()
            .gap(4.0)
            .child(
                Button::new("Reset layout")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .help("The default panels, columns and filters, under this layout's name")
                    .on_press(|s: &mut Shell| {
                        let s = s.stream_mut();
                        s.home.layouts.current_mut().reset()
                    })
                    .build(k)
                    .key("layout-reset"),
            )
            .child(
                Button::new("Done")
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut Shell| {
                        let s = s.stream_mut();
                        s.home.customizing = false;
                        s.home.menu = None;
                        save_layout(s);
                    })
                    .build(k)
                    .key("layout-done"),
            )
    } else {
        row().child(
            Button::new("Customize")
                .icon(&icons::GRID)
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.home.customizing = true
                })
                .build(k)
                .key("layout-customize"),
        )
    };
    let strip = if s.home.customizing {
        home_quick::editor(s, k, layer)
    } else {
        home_quick::strip(s, k, layer)
    };
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(strip.grow(1.0).min_w(0.0))
        .child(home_switcher::switcher(s, k, layer))
        .child(customize)
}

/// Adds an Activity feed: the first one back if it is hidden, else the next extra one, at the side column's end.
fn add_feed(s: &mut State) {
    let slots = layout(s);
    if slots
        .iter()
        .any(|slot| slot.panel == PanelId::Activity && !slot.visible)
    {
        set_visible(s, PanelId::Activity, true);
        return;
    }
    let Some(feed) = Feed::ALL
        .into_iter()
        .find(|feed| !slots.iter().any(|slot| slot.panel == feed.panel()))
    else {
        return;
    };
    s.home
        .layouts
        .current_mut()
        .set_filter(feed, ActivityFilter::All);
    edit_layout(s, |slots| {
        slots.push(Slot {
            panel: feed.panel(),
            column: Column::Side,
            visible: false,
        });
        move_panel(slots, feed.panel(), Column::Side, usize::MAX);
    });
}

/// How many Activity feeds show.
fn feeds_shown(slots: &[Slot]) -> usize {
    slots
        .iter()
        .filter(|slot| slot.visible && slot.panel.feed().is_some())
        .count()
}

/// In Customize mode: the hidden panels, each a click from coming back.
fn hidden_panels(s: &State, k: &Kit, slots: &[Slot]) -> Option<El> {
    if !s.home.customizing {
        return None;
    }
    // The first Activity feed comes back through "Activity feed", like the extra ones.
    let hidden: Vec<&Slot> = slots
        .iter()
        .filter(|slot| !slot.visible && slot.panel.feed().is_none())
        .collect();
    let more_feeds = feeds_shown(slots) < Feed::ALL.len();
    let mut bar = row()
        .key("layout-hidden")
        .w_full()
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .px(12.0)
        .py(8.0)
        .radius(k.radius.lg)
        .border(1.0, k.c.border_weak)
        .child(ui::caption(
            k,
            if hidden.is_empty() && !more_feeds {
                "Every panel is shown."
            } else {
                "Add a panel:"
            },
        ));
    if more_feeds {
        bar = bar.child(
            Button::new("Activity feed")
                .icon(&icons::PLUS)
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .help("Up to four, each with its own filter")
                .on_press(|s: &mut Shell| add_feed(s.stream_mut()))
                .build(k)
                .key("panel-show-activity-feed"),
        );
    }
    for slot in hidden {
        let panel = slot.panel;
        bar = bar.child(
            Button::new(panel.title())
                .icon(&icons::PLUS)
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    set_visible(s, panel, true)
                })
                .build(k)
                .key(format!("panel-show-{}", panel.key())),
        );
    }
    Some(bar)
}

/// Title, category, tags, language and labels, in a dialog opened from the title's pencil.
fn edit_dialog(s: &State, k: &Kit, layer: &mut Vec<El>) {
    if !s.home.editing {
        return;
    }
    let Some(snapshot) = snapshot(s) else {
        return;
    };
    let mut body = col()
        .w_full()
        .px(16.0)
        .pb(16.0)
        .gap(12.0)
        .child(home::info_card(s, k, snapshot, layer));
    if let Some(error) = &s.home.error {
        body = body.child(ui::error_text(k, "stream-error", error));
    }
    Dialog::new("edit-stream-dialog", "Edit stream")
        .description("What viewers see in the directory and on your channel.")
        .open(true)
        .width(620.0)
        .fit()
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.home.editing = false
        })
        .child(body)
        .build(k, layer);
}

pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    home::dialog(s, k, layer);
    let slots = layout(s);
    home_switcher::dialog(s, k, layer);
    home_quick::dialog(s, k, layer);
    let mut page = col()
        .w_full()
        .gap(14.0)
        .child(hero(s, k))
        .child(toolbar(s, k, layer));
    if let Some(line) = home::outcome(s, k) {
        page = page.child(line);
    }
    if let Some(line) = home_quick::failure(s, k) {
        page = page.child(line);
    }
    if let Some(snapshot) = snapshot(s)
        && !snapshot.missing_scopes.is_empty()
    {
        page = page.child(ui::error_text(
            k,
            "stream-scopes",
            &format!(
                "Your Twitch sign-in lacks {}. Sign in again (Settings → Twitch account) to allow every stream control.",
                snapshot.missing_scopes.join(", ")
            ),
        ));
    }
    if let Some(hidden) = hidden_panels(s, k, &slots) {
        page = page.child(hidden);
    }
    let target = s.home.drag.and_then(|drag| drag.target);
    let dragged = s.home.drag.map(|drag| drag.panel);
    // While dragging, each column keeps some height so an empty one can still take a panel.
    let floor = if dragged.is_some() { 120.0 } else { 0.0 };
    let mut main = col()
        .key("column-main")
        .min_h(floor)
        .gap(14.0)
        .on_layout_tx(|s: &mut Shell, rect, tx| {
            let s = s.stream_mut();
            tx.live_only();
            s.home.rects.main = Some(rect);
        });
    let mut side = col()
        .key("column-side")
        .min_h(floor)
        .gap(14.0)
        .on_layout_tx(|s: &mut Shell, rect, tx| {
            let s = s.stream_mut();
            tx.live_only();
            s.home.rects.side = Some(rect);
        });
    let indicator = || {
        el().key("drop-indicator")
            .w_full()
            .h(3.0)
            .radius(2.0)
            .fill(theme::rose().iris)
    };
    let mut placed = [0usize; 2];
    for slot in slots.iter().filter(|slot| slot.visible) {
        let column = slot.column;
        let place = &mut placed[usize::from(column == Column::Side)];
        if Some(slot.panel) != dragged {
            if target == Some((column, *place)) {
                match column {
                    Column::Main => main = main.child(indicator()),
                    Column::Side => side = side.child(indicator()),
                }
            }
            *place += 1;
        }
        let built = panel(s, k, layer, *slot);
        match column {
            Column::Main => main = main.child(built),
            Column::Side => side = side.child(built),
        }
    }
    // A drop after a column's last panel.
    match target {
        Some((Column::Main, at)) if at == placed[0] => main = main.child(indicator()),
        Some((Column::Side, at)) if at == placed[1] => side = side.child(indicator()),
        _ => {}
    }
    edit_dialog(s, k, layer);
    // The columns share the row by the split, each at least its minimum width, and wrap onto two lines (stacking)
    // when the row cannot hold both. Grow factors are scaled past 1, since a line whose factors sum below 1 leaves
    // free space unused. Measuring the row tells the view when they stack, so the divider (laid over their gap) is
    // left out and a very narrow window does not overflow.
    let measure = |s: &mut Shell, rect: [f32; 4], tx: &mut rune::Tx| {
        let s = s.stream_mut();
        // Scrolling moves the row without resizing it; only a new width re-runs the view.
        let resized = s
            .home
            .rects
            .columns
            .is_none_or(|known| (known[2] - rect[2]).abs() >= 0.5);
        s.home.rects.columns = Some(rect);
        s.home.stacked = rect[2] < MAIN_MIN + SIDE_MIN + DIVIDER;
        if !resized {
            tx.live_only();
        }
    };
    let split = s.home.layouts.current().split.share() as f32;
    let width = s.home.rects.columns.map(|rect| rect[2]);
    let (main_min, side_min) = match width {
        Some(width) if s.home.stacked => (MAIN_MIN.min(width), SIDE_MIN.min(width)),
        _ => (MAIN_MIN, SIDE_MIN),
    };
    let mut columns = row()
        .key("home-columns")
        .w_full()
        .items_start()
        .flex_wrap()
        .gap(DIVIDER)
        .on_layout_tx(measure)
        .child(main.w(0.0).grow(split * 100.0).min_w(main_min))
        .child(side.w(0.0).grow((1.0 - split) * 100.0).min_w(side_min));
    if let Some(width) = width.filter(|_| !s.home.stacked) {
        columns = columns.child(divider(s, k).pin(
            Some(split * (width - DIVIDER)),
            Some(0.0),
            None,
            Some(0.0),
        ));
    }
    page.child(columns)
        // Data arriving (polls, viewers, refreshes) changes the layout at once; only what the owner opens animates.
        .instant_changes()
}

/// The divider's drag: the split follows the pointer within both columns' minimum widths, Escape puts it back, and
/// releasing saves it. A double-click puts back the default. `start` is the split when the press began, kept in the
/// drag (negative after a double-click, which the rest of that press ignores).
fn divide(
    s: &mut State,
    phase: rune::Phase,
    cancelled: bool,
    clicks: u32,
    dx: f32,
    start: &mut f32,
) {
    let width = s.home.rects.columns.map_or(0.0, |rect| rect[2]);
    match phase {
        rune::Phase::Down if clicks >= 2 => {
            *start = -1.0;
            s.home.divider = Divider::Hover;
            s.home.layouts.current_mut().split = Split::within(Split::DEFAULT, width);
            save_layout(s);
        }
        rune::Phase::Down => {
            *start = s.home.layouts.current().split.share() as f32;
            s.home.divider = Divider::Dragging;
        }
        _ if *start < 0.0 => {}
        rune::Phase::Move => {
            let room = (width - DIVIDER).max(1.0);
            s.home.layouts.current_mut().split =
                Split::within(f64::from(*start + dx / room), width);
        }
        rune::Phase::Up => {
            s.home.divider = Divider::Rest;
            let from = Split::new(f64::from(*start));
            if cancelled {
                s.home.layouts.current_mut().split = from;
            } else if s.home.layouts.current().split != from {
                save_layout(s);
            }
        }
    }
}

/// The thin divider between the columns: the iris line shows under the pointer and while dragging.
fn divider(s: &State, k: &Kit) -> El {
    let lit = s.home.divider != Divider::Rest;
    let share = (s.home.layouts.current().split.share() * 100.0).round();
    row()
        .key("columns-divider")
        .w(DIVIDER)
        .justify_center()
        .cursor(rune::Cursor::ResizeColumn)
        .label("Resize columns")
        .help(format!(
            "Main column {share}% · drag to resize, double-click for the default"
        ))
        .on_hover_change(|s: &mut Shell, on, _| {
            let s = s.stream_mut();
            if s.home.divider != Divider::Dragging {
                s.home.divider = if on { Divider::Hover } else { Divider::Rest };
            }
        })
        .on_drag(|s: &mut Shell, drag: &mut rune::Drag, _| {
            let s = s.stream_mut();
            divide(
                s,
                drag.phase,
                drag.cancelled(),
                drag.clicks,
                drag.dx,
                &mut drag.data,
            )
        })
        .child(el().w(2.0).h_full().radius(1.0).fill(if lit {
            theme::rose().iris
        } else {
            k.alpha(theme::rose().iris, 0.0)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects() -> Rects {
        // Main column at x 0..600: now 0..300, workspace 314..400, health 414..600. Side at x 614..900: activity.
        Rects {
            panels: vec![
                (PanelId::Now, [0.0, 0.0, 600.0, 300.0]),
                (PanelId::Workspace, [0.0, 314.0, 600.0, 86.0]),
                (PanelId::Health, [0.0, 414.0, 600.0, 186.0]),
                (PanelId::Activity, [614.0, 0.0, 286.0, 500.0]),
            ],
            main: Some([0.0, 0.0, 600.0, 600.0]),
            side: Some([614.0, 0.0, 286.0, 600.0]),
            columns: Some([0.0, 0.0, 900.0, 600.0]),
        }
    }

    #[test]
    fn a_dragged_panel_lands_where_the_pointer_is() {
        let slots = default_layout();
        // Health dragged above Now's middle: first in the main column.
        assert_eq!(
            drop_target(&rects(), &slots, PanelId::Health, 100.0, 100.0),
            (Column::Main, 0)
        );
        // Now dragged below Workspace's middle: after it.
        assert_eq!(
            drop_target(&rects(), &slots, PanelId::Now, 100.0, 380.0),
            (Column::Main, 1)
        );
        // Workspace dragged over the side column, below Activity's middle: after Activity.
        assert_eq!(
            drop_target(&rects(), &slots, PanelId::Workspace, 700.0, 300.0),
            (Column::Side, 1)
        );
        // Beside both columns, nearer the side one.
        assert_eq!(
            drop_target(&rects(), &slots, PanelId::Now, 950.0, 50.0),
            (Column::Side, 0)
        );
    }

    #[test]
    fn dropping_moves_a_panel_between_and_within_columns() {
        let mut slots = default_layout();
        move_panel(&mut slots, PanelId::Health, Column::Main, 0);
        let main: Vec<PanelId> = slots
            .iter()
            .filter(|slot| slot.column == Column::Main && slot.visible)
            .map(|slot| slot.panel)
            .collect();
        assert_eq!(main, [PanelId::Health, PanelId::Now, PanelId::Workspace]);
        move_panel(&mut slots, PanelId::Now, Column::Side, 1);
        let side: Vec<PanelId> = slots
            .iter()
            .filter(|slot| slot.column == Column::Side && slot.visible)
            .map(|slot| slot.panel)
            .collect();
        assert_eq!(side, [PanelId::Activity, PanelId::Now, PanelId::Stats]);
    }

    #[test]
    fn dragging_a_title_bar_moves_the_panel_and_saves_the_layout() {
        let mut s = State::default();
        s.home.rects = rects();
        let saved = serde_json::json!({
            "revision": 1, "enabledTools": [], "quickActions": [],
            "homeLayouts": { "active": 0, "layouts": [{ "name": "Default", "split": 0.72, "panels": [] }] },
        });
        s.settings.preferences = serde_json::from_value(saved).ok();
        // Grabbed at Health's title (y 430), dragged up over Now's top half.
        drag_step(
            &mut s,
            PanelId::Health,
            rune::Phase::Down,
            false,
            [20.0, 430.0],
            [0.0, 0.0],
        );
        drag_step(
            &mut s,
            PanelId::Health,
            rune::Phase::Move,
            false,
            [20.0, 60.0],
            [0.0, -370.0],
        );
        assert_eq!(
            s.home.drag.and_then(|drag| drag.target),
            Some((Column::Main, 0))
        );
        drag_step(
            &mut s,
            PanelId::Health,
            rune::Phase::Up,
            false,
            [20.0, 60.0],
            [0.0, -370.0],
        );
        assert!(s.home.drag.is_none());
        assert_eq!(layout(&s)[0].panel, PanelId::Health);
        assert!(matches!(
            s.commands.sent.last(),
            Some(crate::app::state::Command::Call(_))
        ));
    }

    #[test]
    fn escape_during_a_drag_puts_nothing_anywhere() {
        let mut s = State::default();
        s.home.rects = rects();
        drag_step(
            &mut s,
            PanelId::Health,
            rune::Phase::Down,
            false,
            [20.0, 430.0],
            [0.0, 0.0],
        );
        drag_step(
            &mut s,
            PanelId::Health,
            rune::Phase::Move,
            false,
            [20.0, 60.0],
            [0.0, -370.0],
        );
        drag_step(
            &mut s,
            PanelId::Health,
            rune::Phase::Up,
            true,
            [20.0, 60.0],
            [0.0, -370.0],
        );
        assert_eq!(layout(&s), default_layout());
        assert!(s.commands.sent.is_empty());
    }

    #[test]
    fn done_saves_the_layout_and_a_saved_one_reads_back() {
        let mut s = State::default();
        let saved_json = serde_json::json!({
            "revision": 3,
            "enabledTools": [],
            "quickActions": [],
            "homeLayouts": { "active": 0, "layouts": [{ "name": "Default", "split": 0.72, "panels": [
                { "id": "activity", "column": "main", "visible": true, "filter": { "kind": "all" } },
                { "id": "chat", "column": "side", "visible": true },
            ]}]},
        });
        let Ok(preferences) = serde_json::from_value(saved_json) else {
            panic!("preferences parse");
        };
        s.settings.preferences = Some(preferences);
        adopt(&mut s);
        assert_eq!(layout(&s)[0].panel, PanelId::Activity);
        assert!(
            layout(&s)
                .iter()
                .any(|slot| slot.panel == PanelId::Chat && slot.visible)
        );
        set_visible(&mut s, PanelId::Chat, false);
        save_layout(&mut s);
        let Some(crate::app::state::Command::Call(call)) = s.commands.sent.last() else {
            panic!("a save was sent");
        };
        let body = call.body.clone().unwrap_or_default();
        assert_eq!(body["expectedRevision"], 3);
        let panels = &body["homeLayouts"]["layouts"][0]["panels"];
        assert_eq!(panels[0]["id"], "activity");
        assert_eq!(panels[1]["visible"], false);
    }

    #[test]
    fn a_saved_layout_missing_a_panel_gains_it_from_the_default() {
        let mut s = State::default();
        s.home.layouts.current_mut().slots = vec![Slot {
            panel: PanelId::Activity,
            column: Column::Main,
            visible: true,
        }];
        let slots = layout(&s);
        assert_eq!(slots.len(), default_layout().len());
        assert_eq!(slots[0].column, Column::Main);
    }

    fn loaded() -> State {
        let mut s = State::default();
        let saved = serde_json::json!({
            "revision": 5, "enabledTools": [], "quickActions": [],
            "homeLayouts": { "active": 0, "layouts": [{ "name": "Default", "split": 0.72, "panels": [] }] },
        });
        s.settings.preferences = serde_json::from_value(saved).ok();
        s
    }

    /// The layouts last saved: waiting behind the save in flight, else sent.
    fn saved_layouts(s: &State) -> serde_json::Value {
        if let Some(layouts) = s
            .settings
            .queued
            .as_ref()
            .and_then(|queued| queued.layouts.clone())
        {
            return layouts;
        }
        match s.commands.sent.last() {
            Some(crate::app::state::Command::Call(call)) => call
                .body
                .as_ref()
                .map_or(serde_json::Value::Null, |body| body["homeLayouts"].clone()),
            _ => serde_json::Value::Null,
        }
    }

    #[test]
    fn dragging_the_divider_resizes_within_both_minimums_saves_and_resets_on_double_click() {
        let mut s = loaded();
        // A row 1414 wide: 1400 to share.
        s.home.rects.columns = Some([0.0, 0.0, 1414.0, 800.0]);
        let mut start = 0.0;
        divide(&mut s, rune::Phase::Down, false, 1, 0.0, &mut start);
        assert_eq!(s.home.divider, Divider::Dragging);
        divide(&mut s, rune::Phase::Move, false, 1, -280.0, &mut start);
        assert_eq!(s.home.layouts.current().split.share(), 0.52);
        // Far right: the side column keeps 320.
        divide(&mut s, rune::Phase::Move, false, 1, 600.0, &mut start);
        assert_eq!(s.home.layouts.current().split.share(), 0.771);
        assert!(s.commands.sent.is_empty(), "saved only on release");
        divide(&mut s, rune::Phase::Up, false, 1, 600.0, &mut start);
        assert_eq!(s.home.divider, Divider::Rest);
        assert_eq!(saved_layouts(&s)["layouts"][0]["split"], 0.771);

        // Escape puts the split back without saving.
        let sent = s.commands.sent.len();
        divide(&mut s, rune::Phase::Down, false, 1, 0.0, &mut start);
        divide(&mut s, rune::Phase::Move, false, 1, -500.0, &mut start);
        divide(&mut s, rune::Phase::Up, true, 1, -500.0, &mut start);
        assert_eq!(s.home.layouts.current().split.share(), 0.771);
        assert_eq!(s.commands.sent.len(), sent);
        assert!(s.settings.queued.is_none());

        // A double-click puts back the default, ignoring the rest of that press.
        divide(&mut s, rune::Phase::Down, false, 2, 0.0, &mut start);
        divide(&mut s, rune::Phase::Move, false, 2, 300.0, &mut start);
        divide(&mut s, rune::Phase::Up, false, 2, 300.0, &mut start);
        assert_eq!(s.home.layouts.current().split, Split::default());
        assert_eq!(saved_layouts(&s)["layouts"][0]["split"], 0.72);
    }

    #[test]
    fn a_filter_names_what_its_feed_lists_in_the_title_and_saves() {
        use stream_contract::TwitchStreamActivityKind as Kind;
        let mut s = loaded();
        assert_eq!(title(&s, PanelId::Activity), "Activity");
        set_filter(
            &mut s,
            Feed::First,
            ActivityFilter::All.toggled(Kind::Subscribe),
        );
        assert_eq!(title(&s, PanelId::Activity), "Activity · Subs");
        assert_eq!(
            saved_layouts(&s)["layouts"][0]["panels"][3]["filter"],
            serde_json::json!({ "kind": "only", "kinds": ["subscribe"] })
        );
        assert_eq!(title(&s, PanelId::Stats), "Stream stats");
    }

    #[test]
    fn activity_feeds_are_added_up_to_four_and_an_extra_one_hidden_is_gone() {
        let mut s = loaded();
        s.home.customizing = true;
        assert_eq!(feeds_shown(&layout(&s)), 1);
        add_feed(&mut s);
        add_feed(&mut s);
        add_feed(&mut s);
        let slots = layout(&s);
        assert_eq!(feeds_shown(&slots), 4);
        let side: Vec<PanelId> = slots
            .iter()
            .filter(|slot| slot.column == Column::Side && slot.visible)
            .map(|slot| slot.panel)
            .collect();
        assert_eq!(
            side,
            [
                PanelId::Activity,
                PanelId::Stats,
                PanelId::Activity2,
                PanelId::Activity3,
                PanelId::Activity4
            ]
        );
        add_feed(&mut s);
        assert_eq!(layout(&s).len(), default_layout().len() + 3, "four at most");
        s.home.layouts.current_mut().set_filter(
            Feed::Third,
            ActivityFilter::All.toggled(stream_contract::TwitchStreamActivityKind::Raid),
        );
        set_visible(&mut s, PanelId::Activity3, false);
        assert!(
            !layout(&s)
                .iter()
                .any(|slot| slot.panel == PanelId::Activity3)
        );
        assert_eq!(
            s.home.layouts.current().filter(Feed::Third),
            ActivityFilter::All
        );
        // The first feed hidden comes back through "Activity feed" before another extra one.
        set_visible(&mut s, PanelId::Activity, false);
        add_feed(&mut s);
        assert!(shown(&s, PanelId::Activity));
        assert!(
            !layout(&s)
                .iter()
                .any(|slot| slot.panel == PanelId::Activity3)
        );
    }

    #[test]
    fn the_strip_and_its_dialogs_are_wired_on_screen() {
        use crate::app::scenes::SCENES;
        use crate::app::state::Command;
        let mut state = State::default();
        if let Some((_, setup)) = SCENES.iter().find(|(name, _)| *name == "home-quick-strip") {
            setup(&mut state);
        }
        let mut rt = rune::Runtime::new(
            crate::testing::shell(state),
            crate::testing::shelled!(crate::app::view::view),
            (1600.0, 2400.0),
            rune::Env::new(true, 1.0),
        );
        for frame in 0..4 {
            rt.frame(f64::from(frame) / 60.0);
        }
        let press = |rt: &mut rune::Runtime<Shell>, key: &str| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        };
        assert!(
            rt.find("columns-divider").is_some(),
            "side by side, once measured"
        );
        press(&mut rt, "quick-clear_chat");
        assert_eq!(
            rt.state.stream().home.dialog,
            Some(HomeDialog::ConfirmClear)
        );
        press(&mut rt, "quick-confirm");
        let cleared = rt.state.stream().commands.sent.iter().any(|command| {
            matches!(command, Command::Call(call)
                if call.path == "/api/moderation/1001/actions"
                    && call.body == Some(serde_json::json!({ "kind": "clear" })))
        });
        assert!(cleared);
        press(&mut rt, "layout-switcher");
        assert_eq!(rt.state.stream().home.menu, Some(HomeMenu::Layouts));
    }

    #[test]
    fn the_chat_height_stays_readable_and_within_the_page() {
        assert_eq!(ChatHeight::default(), ChatHeight(600.0));
        assert_eq!(ChatHeight::new(10.0), ChatHeight(ChatHeight::MIN));
        assert_eq!(ChatHeight::new(9000.0), ChatHeight(ChatHeight::MAX));
        assert_eq!(ChatHeight::new(f32::NAN), ChatHeight::default());
        let height = ChatHeight::default();
        assert_eq!(height.within(None), 600.0);
        assert_eq!(height.within(Some(1000.0)), 600.0);
        assert_eq!(height.within(Some(500.0)), 380.0, "a short window caps it");
        assert_eq!(height.within(Some(200.0)), 240.0, "never below the floor");
    }

    #[test]
    fn dragging_the_chat_panels_bottom_edge_resizes_it() {
        use crate::app::scenes::SCENES;
        let mut state = State::default();
        if let Some((_, setup)) = SCENES.iter().find(|(name, _)| *name == "home-chat") {
            setup(&mut state);
        }
        // Tall enough that the page leaves room for the taller panel.
        let mut rt = rune::Runtime::new(
            crate::testing::shell(state),
            crate::testing::shelled!(crate::app::view::view),
            (1600.0, 1400.0),
            rune::Env::new(true, 1.0),
        );
        for frame in 0..4 {
            rt.frame(f64::from(frame) / 60.0);
        }
        let (x, y) = rt.find("home-chat-resize").expect("the handle");
        rt.pointer_down(x, y);
        rt.pointer_move(x, y + 50.0);
        rt.pointer_move(x, y + 100.0);
        rt.pointer_up(x, y + 100.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.stream().home.chat_height, ChatHeight(700.0));
        let body = rt
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("home-chat-body"))
            .expect("the chat body");
        assert_eq!(body.rect[3], 700.0);
    }
}
