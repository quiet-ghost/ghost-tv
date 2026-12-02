//! What the window shows: the connection to this device's service, owner sign-in, hosting, the live workspace from
//! the event stream, and each tool page. Background threads change it only through `AppHandle::update`.

use std::sync::mpsc::Sender;

use rune_kit::shell::PaneState;
use stream_contract::{
    CallsValue, GiveawaysValue, GrantsValue, HostEventChange, HostEventSnapshot, HostRemoteStatus,
    HostSignInStatus, HuntValue, OptionalTool, ToolGrant, TwitchOverview, WidgetTargetValue,
};

use super::account::Account;
use super::images::Images;
use super::onboarding::Onboarding;
use super::pages::ante::{self, AntePage};
use super::pages::calls::{self, CallsPage};
use super::pages::chat::{self, ChatPage};
use super::pages::giveaways::{self, GiveawaysPage};
use super::pages::home::{self, HomePage};
use super::pages::hunts::{self, HuntsPage};
use super::pages::imports::{self, ImportsPage};
use super::pages::members::{self, MembersPage};
use super::pages::moderation::{self, ModerationPage};
use super::pages::obs::{self, ObsPanel};
use super::pages::panel_rewards::{self, RewardsPanel};
use super::pages::panel_whispers::{self, WhispersPanel};
use super::pages::picker::{self, PickerPage};
use super::pages::reports::{self, ReportsPage};
use super::pages::wallet::{self, WalletPage};
use super::pages::widgets::{self, WidgetsPage};
use super::pages::workspaces::{self, WorkspacesPage};
use super::settings::{self, Settings};
use crate::service::client::{Method, ServiceError, UploadFile};
use crate::service::events::StreamEvent;

/// A page's request to the service; the result returns to `State::receive` with the same purpose.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub purpose: Purpose,
    pub method: Method,
    pub path: String,
    pub body: Option<serde_json::Value>,
}

/// What an upload sends: a file still to read (the worker reads it, off the window's thread), or bytes read before.
#[derive(Clone, Debug, PartialEq)]
pub enum UploadSource {
    Path(std::path::PathBuf),
    Read(UploadFile),
}

/// A page's file upload (`multipart/form-data`). The result returns with the exact bytes sent, so a later commit
/// can send the same file the preview checked.
#[derive(Clone, Debug, PartialEq)]
pub struct Upload {
    pub purpose: Purpose,
    pub path: String,
    pub fields: Vec<(String, String)>,
    pub file: UploadSource,
}

/// Which page asked, and why; it decides how a result is applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    Giveaways(giveaways::Purpose),
    Calls(calls::Purpose),
    Hunts(hunts::Purpose),
    Picker(picker::Purpose),
    Ante(ante::Purpose),
    Widgets(widgets::Purpose),
    Members(members::Purpose),
    Reports(reports::Purpose),
    Imports(imports::Purpose),
    Wallet(wallet::Purpose),
    Workspaces(workspaces::Purpose),
    /// The shown channel's stream status, read with this device owner's own Twitch sign-in.
    Overview,
    Chat(chat::Purpose),
    Moderation(moderation::Purpose),
    Settings(settings::Purpose),
    /// This device's OBS, through this device's own service.
    Obs(obs::Purpose),
    /// The owner's stream manager on this device's own channel.
    Home(home::Purpose),
    /// The owner's channel point rewards and their queue, on this device's own channel.
    Rewards(panel_rewards::Purpose),
    /// The owner's whispers, with their own sign-in.
    Whispers(panel_whispers::Purpose),
}

impl Purpose {
    /// Whether this device's own service answers it, whichever workspace is on screen: joined workspaces live
    /// there, and Twitch reads use this person's own token, which a host never holds (specs/standalone-host.md).
    pub fn local(&self) -> bool {
        matches!(
            self,
            Purpose::Workspaces(_)
                | Purpose::Overview
                | Purpose::Chat(_)
                | Purpose::Moderation(_)
                | Purpose::Settings(_)
                | Purpose::Obs(_)
                | Purpose::Home(_)
                | Purpose::Rewards(_)
                | Purpose::Whispers(_)
        )
    }
}

/// Which install the window shows: this device's own, or one it joined (by saved workspace ID).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    Local,
    Remote(String),
}

/// Requests from the window to the service worker.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Find or start the service again after a failure.
    Reconnect,
    StartSignIn,
    /// Log the owner out of Twitch on this device (`DELETE /api/host/sign-in`).
    SignOut,
    StartHosting,
    StopHosting,
    /// Stop the service and close the app.
    Quit,
    /// Stop the service and the worker, keeping the app: streamer tools were turned off.
    Shutdown,
    Call(Call),
    Upload(Upload),
    /// Runs a call after a delay (polling something the stream does not carry).
    Later {
        after: std::time::Duration,
        call: Call,
    },
    /// Shows another workspace; the worker reconnects to it.
    Switch(Target),
    /// Downloads an image (an emote) for the window to draw.
    FetchImage(String),
    /// Lists the installed font families for chat appearance, off the window's thread.
    ListFonts,
}

/// The sending half of the worker's queue; absent in headless tests and scenes, where commands are recorded.
#[derive(Default)]
pub struct Commands {
    sender: Option<Sender<Command>>,
    #[cfg(test)]
    pub sent: Vec<Command>,
}

impl Commands {
    pub fn new(sender: Sender<Command>) -> Self {
        Self {
            sender: Some(sender),
            #[cfg(test)]
            sent: Vec::new(),
        }
    }

    /// Whether a worker takes these commands (a windowed run with streamer tools on).
    pub fn connected(&self) -> bool {
        self.sender.is_some()
    }

    pub fn send(&mut self, command: Command) {
        #[cfg(test)]
        self.sent.push(command.clone());
        if let Some(sender) = &self.sender {
            // A closed queue means the worker has exited; the app is quitting.
            sender.send(command).ok();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    Connecting,
    Connected { origin: String },
    Failed { message: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamStatus {
    Live,
    Interrupted(String),
    Closed(String),
}

/// The live workspace, as the latest snapshot plus changes. Domains the grants hide are `None`.
#[derive(Clone, Debug)]
pub struct Live {
    pub grants: GrantsValue,
    pub hunt: Option<HuntValue>,
    pub widget_target: Option<WidgetTargetValue>,
    pub giveaways: Option<GiveawaysValue>,
    pub calls: Option<CallsValue>,
}

impl Live {
    fn from_snapshot(snapshot: HostEventSnapshot) -> Self {
        let domains = snapshot.domains;
        Self {
            grants: domains.grants.value,
            hunt: domains.hunt.map(|domain| domain.value),
            widget_target: domains.widget_target.map(|domain| domain.value),
            giveaways: domains.giveaways.map(|domain| domain.value),
            calls: domains.calls.map(|domain| domain.value),
        }
    }

    fn apply(&mut self, change: HostEventChange) {
        match change {
            HostEventChange::Grants { value, .. } => self.grants = value,
            HostEventChange::Hunt { value, .. } => self.hunt = Some(value),
            HostEventChange::WidgetTarget { value, .. } => self.widget_target = Some(value),
            HostEventChange::Giveaways { value, .. } => self.giveaways = Some(value),
            HostEventChange::Calls { value, .. } => self.calls = Some(value),
        }
    }

    pub fn can(&self, grant: ToolGrant) -> bool {
        self.grants.grants.contains(&grant)
    }
}

/// Which action is waiting for the service, so its button shows progress and is not pressed twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pending {
    SignIn,
    SigningOut,
    Hosting,
    Quitting,
}

/// The pages in the sidebar. Tool pages appear only when the session's grants include them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Home,
    Chat,
    Reports,
    Imports,
    Wallet,
    Giveaways,
    Calls,
    Hunts,
    Picker,
    Ante,
    Widgets,
    Members,
    Workspaces,
}

impl Page {
    /// Sidebar order.
    pub const ALL: [Page; 13] = [
        Page::Home,
        Page::Chat,
        Page::Reports,
        Page::Imports,
        Page::Wallet,
        Page::Giveaways,
        Page::Calls,
        Page::Hunts,
        Page::Picker,
        Page::Ante,
        Page::Widgets,
        Page::Members,
        Page::Workspaces,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Page::Home => "Home",
            Page::Chat => "Chat",
            Page::Reports => "Reports",
            Page::Imports => "Imports",
            Page::Wallet => "Account",
            Page::Giveaways => "Giveaways",
            Page::Calls => "Game calls",
            Page::Hunts => "Bonus hunts",
            Page::Picker => "Game picker",
            Page::Ante => "Ante prices",
            Page::Widgets => "Widgets",
            Page::Members => "Members",
            Page::Workspaces => "Join a workspace",
        }
    }

    /// One line under the page title.
    pub fn description(self) -> &'static str {
        match self {
            Page::Home => {
                "Your stream, its health and quick actions, in place of Twitch's Stream Manager."
            }
            Page::Chat => "Read and send chat with your own Twitch sign-in.",
            Page::Reports => "Profit, RTP and every bet from your imported history.",
            Page::Imports => {
                "Add Rainbet bet and wallet exports. Nothing changes until you confirm."
            }
            Page::Wallet => "Deposits, withdrawals, rewards and the balance check.",
            Page::Giveaways => "Keyword giveaways in chat, drawn fairly and claimed live.",
            Page::Calls => "Viewers call games in chat; spin for the next one.",
            Page::Hunts => "Collect bonuses, open them on stream and track the hunt.",
            Page::Picker => {
                "Random picks from the Rainbet catalogue; every eligible game has an equal chance."
            }
            Page::Ante => {
                "Sourced ante costs for every indexed slot, from your base stake and currency."
            }
            Page::Widgets => "The OBS overlay: what it shows and how it looks.",
            Page::Members => "Invite crew and choose which tools they can use.",
            Page::Workspaces => "Join a streamer's workspace from their invite link.",
        }
    }

    pub fn icon(self) -> &'static rune::Icon {
        use super::icons;
        match self {
            Page::Home => &icons::HOME,
            Page::Chat => &icons::CHAT,
            Page::Reports => &icons::CHART,
            Page::Imports => &icons::UPLOAD,
            Page::Wallet => &icons::WALLET,
            Page::Giveaways => &icons::GIFT,
            Page::Calls => &icons::MEGAPHONE,
            Page::Hunts => &icons::TARGET,
            Page::Picker => &icons::DISC,
            Page::Ante => &icons::CALCULATOR,
            Page::Widgets => &icons::MONITOR,
            Page::Members => &icons::USERS,
            Page::Workspaces => &icons::PLUS,
        }
    }

    /// The sidebar group it sits in; `None` for pages reached another way (joining a workspace).
    pub fn group(self) -> Option<&'static str> {
        match self {
            Page::Home | Page::Chat => Some("Stream"),
            Page::Giveaways
            | Page::Calls
            | Page::Hunts
            | Page::Picker
            | Page::Ante
            | Page::Widgets => Some("Tools"),
            Page::Reports | Page::Imports | Page::Wallet => Some("Ledger"),
            Page::Members => Some("Crew"),
            Page::Workspaces => None,
        }
    }

    /// The element key of its sidebar row.
    pub fn key(self) -> &'static str {
        match self {
            Page::Home => "nav-home",
            Page::Chat => "nav-chat",
            Page::Reports => "nav-reports",
            Page::Imports => "nav-imports",
            Page::Wallet => "nav-wallet",
            Page::Giveaways => "nav-giveaways",
            Page::Calls => "nav-calls",
            Page::Hunts => "nav-hunts",
            Page::Picker => "nav-picker",
            Page::Ante => "nav-ante",
            Page::Widgets => "nav-widgets",
            Page::Members => "nav-members",
            Page::Workspaces => "nav-workspaces",
        }
    }

    /// The optional tool it shows, which the owner can turn off; `None` for pages that are always on.
    pub fn tool(self) -> Option<OptionalTool> {
        settings::TOOLS
            .iter()
            .find(|(_, page)| *page == self)
            .map(|(tool, _)| *tool)
    }

    /// The grant a member needs to see it.
    pub fn grant(self) -> Option<ToolGrant> {
        match self {
            Page::Home => None,
            // Chat runs on this device's own service, for every workspace.
            Page::Chat => None,
            Page::Reports => Some(ToolGrant::HistoryRead),
            Page::Imports => Some(ToolGrant::Imports),
            Page::Wallet => Some(ToolGrant::HistoryRead),
            Page::Giveaways => Some(ToolGrant::Giveaways),
            Page::Calls => Some(ToolGrant::Calls),
            Page::Hunts => Some(ToolGrant::Hunts),
            // Public catalogue tools: any signed-in session may use them; they read no betting history.
            Page::Picker | Page::Ante => None,
            Page::Widgets => Some(ToolGrant::Widgets),
            Page::Members => Some(ToolGrant::PairingsManage),
            Page::Workspaces => None,
        }
    }
}

pub struct State {
    pub connection: Option<Connection>,
    pub sign_in: Option<HostSignInStatus>,
    pub remote: Option<HostRemoteStatus>,
    pub live: Option<Live>,
    pub stream: Option<StreamStatus>,
    pub pending: Option<Pending>,
    /// The last action's failure, shown until the next action.
    pub notice: Option<String>,
    pub page: Page,
    pub sidebar: PaneState,
    /// The account button's menu and the log-out confirmation.
    pub account: Account,
    pub giveaways: GiveawaysPage,
    pub calls: CallsPage,
    pub hunts: HuntsPage,
    pub picker: PickerPage,
    pub ante: AntePage,
    pub widgets: WidgetsPage,
    pub members: MembersPage,
    pub reports: ReportsPage,
    pub imports: ImportsPage,
    pub wallet: WalletPage,
    /// Kept across workspace switches: chat always comes from this device's own service.
    pub chat: ChatPage,
    /// A row to hold where it shows across the commit an answer causes (`Tx::keep_on_screen`): earlier chat put
    /// above the row on screen.
    pub keep_on_screen: Option<String>,
    pub images: Images,
    /// The first run, while it shows.
    pub onboarding: Option<Onboarding>,
    pub moderation: ModerationPage,
    /// The shown channel's stream status, or why it could not be read.
    pub overview: Option<Result<TwitchOverview, String>>,
    /// The owner's stream manager, kept across workspace switches: it is always this device's own channel.
    pub home: HomePage,
    pub workspaces: WorkspacesPage,
    /// The Settings modal and this install's tool preferences; kept across workspace switches.
    pub settings: Settings,
    /// This device's OBS; kept across workspace switches, like chat.
    pub obs: ObsPanel,
    /// Home's Rewards queue panel and its Manage rewards dialog; this device owner's own channel.
    pub rewards: RewardsPanel,
    /// The owner's whispers; kept across workspace switches, like chat.
    pub whispers: WhispersPanel,
    pub target: Target,
    pub commands: Commands,
    /// Whether the window has the keyboard focus; a hidden or minimised window has not. Chat marks what arrives while
    /// it is away.
    pub window_focused: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            connection: None,
            sign_in: None,
            remote: None,
            live: None,
            stream: None,
            pending: None,
            notice: None,
            page: Page::Home,
            sidebar: PaneState::new(220.0),
            account: Account::Closed,
            giveaways: GiveawaysPage::default(),
            calls: CallsPage::default(),
            hunts: HuntsPage::default(),
            picker: PickerPage::default(),
            ante: AntePage::default(),
            widgets: WidgetsPage::default(),
            members: MembersPage::default(),
            reports: ReportsPage::default(),
            imports: ImportsPage::default(),
            wallet: WalletPage::default(),
            chat: ChatPage::default(),
            keep_on_screen: None,
            images: Images::default(),
            onboarding: None,
            moderation: ModerationPage::default(),
            overview: None,
            home: HomePage::default(),
            workspaces: WorkspacesPage::default(),
            settings: Settings::default(),
            obs: ObsPanel::default(),
            rewards: RewardsPanel::default(),
            whispers: WhispersPanel::default(),
            target: Target::Local,
            commands: Commands::default(),
            window_focused: true,
        }
    }
}

impl State {
    pub fn with_commands(commands: Commands) -> Self {
        Self {
            connection: Some(Connection::Connecting),
            commands,
            ..Self::default()
        }
    }

    pub fn send(&mut self, command: Command, pending: Option<Pending>) {
        self.notice = None;
        self.pending = pending;
        self.commands.send(command);
    }

    /// Records the owner's sign-in; a device nobody has signed in on starts the first run, and an owner whose saved
    /// tokens stopped opening goes straight to signing in again.
    pub fn set_sign_in(&mut self, status: HostSignInStatus) {
        if settings::take_sign_in(self, &status) {
            return;
        }
        if matches!(status, HostSignInStatus::SignedIn { .. })
            && self.settings.preferences.is_none()
        {
            settings::load(self);
        }
        // The account button shows the owner's Twitch avatar, which chat's channel status carries.
        if matches!(status, HostSignInStatus::SignedIn { .. }) {
            chat::header::read_status(self);
        }
        if self.onboarding.is_none() {
            self.onboarding = match status {
                HostSignInStatus::SignedIn { .. } => None,
                // An owner who logged out signs in again, as one whose tokens stopped opening does.
                HostSignInStatus::Reconnect { .. }
                | HostSignInStatus::SignedOut { owner: Some(_) } => Some(Onboarding::reconnect()),
                _ => Some(Onboarding::start()),
            };
        }
        self.sign_in = Some(status);
    }

    /// Whether the shell can show: this device's owner signed in, or a joined workspace (whose host is signed in).
    pub fn signed_in(&self) -> bool {
        matches!(self.target, Target::Remote(_))
            || matches!(self.sign_in, Some(HostSignInStatus::SignedIn { .. }))
    }

    /// The channel the Twitch tools serve: this install's owner, or the joined workspace's host.
    pub fn channel(&self) -> Option<String> {
        if let Some(workspace) = workspaces::current(self) {
            return Some(workspace.host.user_id.to_string());
        }
        match &self.sign_in {
            Some(HostSignInStatus::SignedIn { owner }) if self.target == Target::Local => {
                Some(owner.user_id.to_string())
            }
            _ => None,
        }
    }

    /// The shown channel's Twitch login, for links such as its popout chat.
    pub fn channel_login(&self) -> Option<String> {
        if let Some(Ok(overview)) = &self.overview {
            return Some(overview.login.to_string());
        }
        if let Some(workspace) = workspaces::current(self) {
            return Some(workspace.host.login.clone());
        }
        match &self.sign_in {
            Some(HostSignInStatus::SignedIn { owner }) if self.target == Target::Local => {
                Some(owner.login.clone())
            }
            _ => None,
        }
    }

    /// Asks this device's own service for the shown channel's stream status.
    pub fn load_overview(&mut self) {
        if let Some(channel) = self.channel() {
            self.commands.send(Command::Call(Call {
                purpose: Purpose::Overview,
                method: Method::Get,
                path: format!("/api/overview/{channel}"),
                body: None,
            }));
        }
    }

    /// Shows another workspace: everything read from the previous one is dropped, then the worker reconnects.
    pub fn switch(&mut self, target: Target) {
        if self.target == target {
            return;
        }
        self.live = None;
        self.stream = None;
        self.page = Page::Home;
        self.giveaways = GiveawaysPage::default();
        self.calls = CallsPage::default();
        self.hunts = HuntsPage::default();
        self.picker = PickerPage::default();
        self.ante = AntePage::default();
        self.widgets = WidgetsPage::default();
        self.members = MembersPage::default();
        self.reports = ReportsPage::default();
        self.imports = ImportsPage::default();
        self.wallet = WalletPage::default();
        // The shown workspace decides the default chat channel again.
        self.chat.selected = None;
        self.overview = None;
        self.target = target.clone();
        self.send(Command::Switch(target), None);
    }

    pub fn apply_stream(&mut self, event: StreamEvent) {
        match event {
            StreamEvent::Snapshot(snapshot) => {
                self.live = Some(Live::from_snapshot(*snapshot));
                self.stream = Some(StreamStatus::Live);
                if self.overview.is_none() {
                    self.load_overview();
                }
                giveaways::refresh_browsed(self);
                calls::refresh_browsed(self);
                if self.page == Page::Hunts {
                    hunts::request_art(self);
                }
            }
            StreamEvent::Change(change) => {
                let giveaways_changed = matches!(*change, HostEventChange::Giveaways { .. });
                let calls_changed = matches!(*change, HostEventChange::Calls { .. });
                let widget_changed = matches!(*change, HostEventChange::WidgetTarget { .. });
                let hunt_changed = matches!(*change, HostEventChange::Hunt { .. });
                if let Some(live) = &mut self.live {
                    live.apply(*change);
                }
                if giveaways_changed {
                    giveaways::refresh_browsed(self);
                }
                if calls_changed {
                    calls::refresh_browsed(self);
                }
                // The hunts page toggles the widget too, so it needs the current configuration revision.
                if widget_changed && matches!(self.page, Page::Widgets | Page::Hunts) {
                    widgets::load(self);
                }
                if hunt_changed && matches!(self.page, Page::Hunts | Page::Widgets) {
                    widgets::refresh_preview(self);
                }
                if hunt_changed && self.page == Page::Hunts {
                    hunts::request_art(self);
                }
            }
            StreamEvent::Closed(closed) => self.stream = Some(StreamStatus::Closed(closed.message)),
            StreamEvent::Interrupted(reason) => {
                self.stream = Some(StreamStatus::Interrupted(reason))
            }
        }
    }

    /// Whether the owner left `page` on for this install. A joined workspace shows its host's tools by their grants.
    pub fn enabled(&self, page: Page) -> bool {
        if matches!(self.target, Target::Remote(_)) {
            return true;
        }
        page.tool()
            .is_none_or(|tool| settings::tool_enabled(self, tool))
    }

    /// Whether the sidebar lists `page`: enabled, and allowed by the session's grants.
    pub fn available(&self, page: Page) -> bool {
        self.enabled(page)
            && page
                .grant()
                .is_none_or(|grant| self.live.as_ref().is_some_and(|live| live.can(grant)))
    }

    /// Shows a page, loading what it needs that the stream does not carry. A page the owner turned off stays shut.
    pub fn open(&mut self, page: Page) {
        if !self.enabled(page) {
            return;
        }
        self.page = page;
        if page == Page::Home {
            home::opened(self);
        }
        if page == Page::Hunts && self.hunts.history.is_none() {
            hunts::load_history(self);
        }
        // The hunts page shows the stream widget's preview too.
        if page == Page::Hunts {
            widgets::load(self);
            hunts::request_art(self);
        }
        if page == Page::Widgets {
            widgets::load(self);
        }
        // The catalogue tools load once, and again after a failure.
        if page == Page::Picker && !matches!(self.picker.catalog, Some(Ok(_))) {
            picker::load(self);
        }
        if page == Page::Ante && !matches!(self.ante.view, Some(Ok(_))) {
            ante::load(self);
        }
        if page == Page::Reports && self.reports.report.is_none() {
            reports::load(self);
        }
        if page == Page::Imports {
            imports::load(self);
        }
        if page == Page::Wallet {
            wallet::load(self);
        }
        if page == Page::Chat
            && let Some(channel) = chat::shown(self).map(|channel| channel.user_id.to_string())
        {
            moderation::load(self, &channel, false);
        }
        if page == Page::Members {
            members::load(self);
        }
        if page == Page::Workspaces {
            workspaces::load(self);
        }
    }

    /// A page's upload came back, with the bytes it sent.
    pub fn uploaded(
        &mut self,
        purpose: Purpose,
        result: Result<(UploadFile, serde_json::Value), ServiceError>,
    ) {
        // Only imports upload files.
        if let Purpose::Imports(purpose) = purpose {
            imports::uploaded(self, purpose, result);
        }
    }

    /// A call came back, with the commit's transaction: answers that hold a row in place say so.
    pub fn deliver(
        &mut self,
        tx: &mut rune::Tx,
        purpose: Purpose,
        result: Result<serde_json::Value, ServiceError>,
    ) {
        self.receive(purpose, result);
        if let Some(key) = self.keep_on_screen.take() {
            tx.keep_on_screen(key);
        }
    }

    /// A page's call came back.
    pub fn receive(&mut self, purpose: Purpose, result: Result<serde_json::Value, ServiceError>) {
        match purpose {
            Purpose::Giveaways(purpose) => giveaways::receive(self, purpose, result),
            Purpose::Calls(purpose) => calls::receive(self, purpose, result),
            Purpose::Hunts(purpose) => hunts::receive(self, purpose, result),
            Purpose::Picker(purpose) => picker::receive(self, purpose, result),
            Purpose::Ante(purpose) => ante::receive(self, purpose, result),
            Purpose::Widgets(purpose) => widgets::receive(self, purpose, result),
            Purpose::Members(purpose) => members::receive(self, purpose, result),
            Purpose::Reports(purpose) => reports::receive(self, purpose, result),
            Purpose::Imports(purpose) => imports::receive(self, purpose, result),
            Purpose::Wallet(purpose) => wallet::receive(self, purpose, result),
            Purpose::Chat(purpose) => chat::receive(self, purpose, result),
            Purpose::Moderation(purpose) => moderation::receive(self, purpose, result),
            Purpose::Overview => {
                self.overview =
                    Some(crate::service::client::parse(result).map_err(|error| error.message()));
            }
            Purpose::Workspaces(purpose) => workspaces::receive(self, purpose, result),
            Purpose::Settings(purpose) => settings::receive(self, purpose, result),
            Purpose::Obs(purpose) => obs::receive(self, purpose, result),
            Purpose::Home(purpose) => home::receive(self, purpose, result),
            Purpose::Rewards(purpose) => panel_rewards::receive(self, purpose, result),
            Purpose::Whispers(purpose) => panel_whispers::receive(self, purpose, result),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNAPSHOT: &str =
        include_str!("../../../../crates/stream-contract/tests/fixtures/event-snapshot.json");

    #[test]
    fn applies_a_snapshot_then_changes() {
        let mut state = State::default();
        let snapshot: HostEventSnapshot = serde_json::from_str(SNAPSHOT).expect("fixture");
        state.apply_stream(StreamEvent::Snapshot(Box::new(snapshot)));
        assert_eq!(state.stream, Some(StreamStatus::Live));
        assert!(state.live.as_ref().is_some_and(|live| live.hunt.is_some()));
        let change: HostEventChange =
            serde_json::from_str(r#"{"domain":"hunt","revision":3,"value":{"active":null}}"#)
                .expect("change");
        state.apply_stream(StreamEvent::Change(Box::new(change)));
        assert!(
            state
                .live
                .as_ref()
                .is_some_and(|live| live.hunt.as_ref().is_some_and(|hunt| hunt.active.is_none()))
        );
        state.apply_stream(StreamEvent::Interrupted("dropped".into()));
        assert_eq!(
            state.stream,
            Some(StreamStatus::Interrupted("dropped".into()))
        );
        // The last known workspace stays visible while reconnecting.
        assert!(state.live.is_some());
    }
}
