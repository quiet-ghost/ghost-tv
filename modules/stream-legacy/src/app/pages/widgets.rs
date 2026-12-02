//! The OBS hunt widget (`/api/hunt-overlay`): appearance, which hunt it shows, and its private browser-source link.
//! Every change names the configuration revision it was made against. The link's secret is only fetched to copy it.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, TextEdit, col, row};
use rune_kit::{Button, ButtonVariant, Checkbox, Kit, TextInput};
use serde_json::{Value, json};
use stream_contract::{
    HuntOverlayExpected, HuntOverlayLink, HuntOverlayManagement,
    HuntOverlayManagementConfiguration, HuntOverlayManagementConfigurationConfiguredLink,
    HuntOverlayManagementRuntime, HuntOverlaySettings, HuntOverlaySettingsMetricsItem as Metric,
    HuntOverlaySettingsSectionsItem as Section, HuntOverlayView,
};

use crate::app::state::{Call, Command, Purpose as AppPurpose, State};
use crate::app::{overlay, theme, ui};
use crate::service::client::{Method, ServiceError, parse};

/// Statistics the widget can show, with the labels the overlay uses (`huntOverlayMetricLabels`).
const METRICS: [(Metric, &str); 16] = [
    (Metric::StartCost, "Start cost"),
    (Metric::Winnings, "Winnings"),
    (Metric::Total, "Total bonuses"),
    (Metric::Remaining, "Remaining bonuses"),
    (Metric::RunAverageX, "Run average"),
    (Metric::RequiredX, "Required average"),
    (Metric::Opened, "Opened bonuses"),
    (Metric::Pnl, "Hunt PnL"),
    (Metric::BreakEven, "Still needed"),
    (Metric::CurrentAverage, "Average win"),
    (Metric::RequiredAverage, "Required win"),
    (Metric::TotalX, "Cumulative X"),
    (Metric::LowestX, "Lowest multiplier"),
    (Metric::ProjectedWinnings, "Estimated winnings"),
    (Metric::ProjectedPnl, "Estimated PnL"),
    (Metric::AdditionalBonuses, "Estimated extra bonuses"),
];
const SECTIONS: [(Section, &str); 4] = [
    (Section::Opening, "Current / next game"),
    (Section::PreviousResult, "Previous win"),
    (Section::Highlights, "Best win / multiplier"),
    (Section::Games, "Game list"),
];
const COLORS: [&str; 5] = ["Background", "Panel", "Text", "Muted text", "Accent"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    Load,
    Change,
    Copy,
    /// The overlay drawn with the draft settings.
    Preview,
}

/// The appearance form: the saved settings, with colours and numbers as editable text.
pub struct Draft {
    pub settings: HuntOverlaySettings,
    pub colors: [TextEdit; 5],
    pub opacity: TextEdit,
    pub text_scale: TextEdit,
    pub row_count: TextEdit,
}

impl Draft {
    fn from(settings: &HuntOverlaySettings) -> Self {
        let c = &settings.colors;
        Self {
            settings: settings.clone(),
            colors: [
                TextEdit::new(c.background.to_string()),
                TextEdit::new(c.panel.to_string()),
                TextEdit::new(c.text.to_string()),
                TextEdit::new(c.muted.to_string()),
                TextEdit::new(c.accent.to_string()),
            ],
            opacity: TextEdit::new(format!("{}", settings.opacity)),
            text_scale: TextEdit::new(format!("{}", settings.text_scale)),
            row_count: TextEdit::new(settings.row_count.to_string()),
        }
    }

    /// The settings to save, or what to fix first.
    fn settings(&self) -> Result<HuntOverlaySettings, String> {
        fn color<T: std::str::FromStr>(edit: &TextEdit, label: &str) -> Result<T, String> {
            edit.text
                .trim()
                .parse()
                .map_err(|_| format!("{label} must be a six-digit hex colour such as #c4a7e7."))
        }
        let color_at = |index: usize| (&self.colors[index], COLORS[index]);
        let number = |edit: &TextEdit, label: &str, min: f64, max: f64| {
            edit.text
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|value| (min..=max).contains(value))
                .ok_or_else(|| format!("{label} must be between {min} and {max}."))
        };
        let mut settings = self.settings.clone();
        settings.colors.background = {
            let (edit, label) = color_at(0);
            color(edit, label)?
        };
        settings.colors.panel = {
            let (edit, label) = color_at(1);
            color(edit, label)?
        };
        settings.colors.text = {
            let (edit, label) = color_at(2);
            color(edit, label)?
        };
        settings.colors.muted = {
            let (edit, label) = color_at(3);
            color(edit, label)?
        };
        settings.colors.accent = {
            let (edit, label) = color_at(4);
            color(edit, label)?
        };
        settings.opacity = number(&self.opacity, "Opacity", 0.0, 1.0)?;
        settings.text_scale = number(&self.text_scale, "Text size", 0.8, 1.3)?;
        settings.row_count = number(&self.row_count, "Visible games", 3.0, 12.0)? as i64;
        Ok(settings)
    }
}

#[derive(Default)]
pub struct WidgetsPage {
    pub management: Option<HuntOverlayManagement>,
    pub draft: Option<Draft>,
    pub url: Option<String>,
    pub busy: bool,
    pub error: Option<String>,
    /// The overlay as it would look with the draft settings (a sample hunt when nothing is on stream).
    pub preview: Option<HuntOverlayView>,
}

/// Re-draws the preview with the draft settings; a draft that does not validate keeps the last preview.
pub fn refresh_preview(s: &mut State) {
    let Some(Ok(settings)) = s.widgets.draft.as_ref().map(Draft::settings) else {
        return;
    };
    send(
        s,
        Purpose::Preview,
        Method::Post,
        "/preview/view",
        Some(json!({ "settings": settings })),
    );
}

fn send(s: &mut State, purpose: Purpose, method: Method, rest: &str, body: Option<Value>) {
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Widgets(purpose),
        method,
        path: format!("/api/hunt-overlay{rest}"),
        body,
    }));
}

pub fn load(s: &mut State) {
    send(s, Purpose::Load, Method::Get, "", None);
}

fn expected(s: &State) -> Value {
    let expected = match s.widgets.management.as_ref().map(|m| &m.configuration) {
        Some(HuntOverlayManagementConfiguration::Configured { revision, .. }) => {
            HuntOverlayExpected::Configured(*revision)
        }
        _ => HuntOverlayExpected::Unconfigured,
    };
    serde_json::to_value(expected).unwrap_or(Value::Null)
}

fn change(s: &mut State, method: Method, rest: &str, mut body: Value) {
    body["expected"] = expected(s);
    s.widgets.busy = true;
    s.widgets.error = None;
    send(s, Purpose::Change, method, rest, Some(body));
}

fn save(s: &mut State) {
    let Some(draft) = &s.widgets.draft else {
        return;
    };
    match draft.settings() {
        Ok(settings) => change(s, Method::Put, "/settings", json!({ "settings": settings })),
        Err(message) => s.widgets.error = Some(message),
    }
}

/// Shows a hunt on the widget, or hides it (`None`), against the configuration revision last read.
pub fn show(s: &mut State, hunt: Option<String>) {
    change(s, Method::Put, "/target", json!({ "huntId": hunt }));
}

fn toggle_metric(s: &mut State, metric: Metric) {
    let Some(draft) = &mut s.widgets.draft else {
        return;
    };
    let metrics = &mut draft.settings.metrics;
    match metrics.iter().position(|item| *item == metric) {
        Some(index) => {
            metrics.remove(index);
        }
        None => metrics.push(metric),
    }
    refresh_preview(s);
}

fn toggle_section(s: &mut State, section: Section) {
    let Some(draft) = &mut s.widgets.draft else {
        return;
    };
    let sections = &mut draft.settings.sections;
    match sections.iter().position(|item| *item == section) {
        Some(index) => {
            sections.remove(index);
        }
        None => sections.push(section),
    }
    refresh_preview(s);
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    let page = &mut s.widgets;
    let parsed = |value: Value| {
        serde_json::from_value::<HuntOverlayManagement>(
            value.get("management").cloned().unwrap_or(value),
        )
    };
    match purpose {
        Purpose::Load | Purpose::Change => {
            page.busy = false;
            match result {
                Ok(value) => {
                    if let Ok(link) = serde_json::from_value::<HuntOverlayLink>(value.clone()) {
                        page.url = Some(link.url);
                    }
                    match parsed(value) {
                        Ok(management) => {
                            let settings = match &management.configuration {
                                HuntOverlayManagementConfiguration::Configured {
                                    settings, ..
                                }
                                | HuntOverlayManagementConfiguration::Unconfigured { settings } => {
                                    settings
                                }
                            };
                            page.draft = Some(Draft::from(settings));
                            page.management = Some(management);
                            refresh_preview(s);
                        }
                        Err(error) => {
                            page.error = Some(ServiceError::Protocol(error.to_string()).message())
                        }
                    }
                }
                Err(error) => page.error = Some(error.message()),
            }
        }
        Purpose::Preview => match parse(result) {
            Ok(preview) => page.preview = Some(preview),
            Err(error) => page.error = Some(error.message()),
        },
        Purpose::Copy => match result.and_then(|value| {
            serde_json::from_value::<HuntOverlayLink>(value)
                .map_err(|error| ServiceError::Protocol(error.to_string()))
        }) {
            Ok(link) => page.url = Some(link.url),
            Err(error) => page.error = Some(error.message()),
        },
    }
}

fn button<F: Fn(&mut Shell) + 'static>(
    k: &Kit,
    label: &str,
    variant: ButtonVariant,
    disabled: bool,
    f: F,
) -> El {
    Button::new(label)
        .variant(variant)
        .disabled(disabled)
        .on_press(f)
        .build(k)
}

fn target(s: &State, management: &HuntOverlayManagement, k: &Kit) -> El {
    let busy = s.widgets.busy;
    let shown = match &management.configuration {
        HuntOverlayManagementConfiguration::Configured { target_hunt_id, .. } => *target_hunt_id,
        HuntOverlayManagementConfiguration::Unconfigured { .. } => None,
    };
    let active = s
        .live
        .as_ref()
        .and_then(|live| live.hunt.as_ref()?.active.as_ref());
    let status = match (shown, active) {
        (None, _) => "Hidden: the browser source is transparent.".to_string(),
        (Some(id), Some(hunt)) if hunt.id == id => {
            format!("Showing the active hunt: {}", hunt.title)
        }
        (Some(_), _) => "Showing a saved hunt from history.".to_string(),
    };
    let mut buttons = row().gap(8.0);
    if let Some(hunt) = active {
        let id = hunt.id.to_string();
        buttons = buttons.child(
            button(
                k,
                "Show active hunt",
                ButtonVariant::Contrast,
                busy || shown == Some(hunt.id),
                move |s| {
                    let s = s.stream_mut();
                    show(s, Some(id.clone()))
                },
            )
            .key("show-widget"),
        );
    }
    buttons = buttons.child(
        button(
            k,
            "Hide widget",
            ButtonVariant::Outline,
            busy || shown.is_none(),
            |s| {
                let s = s.stream_mut();
                show(s, None)
            },
        )
        .key("hide-widget"),
    );
    ui::panel(k)
        .key("widget-target")
        .child(ui::section(k, "On stream"))
        .child(ui::line(k, "widget-status", status))
        .child(buttons)
}

fn link(s: &State, management: &HuntOverlayManagement, k: &Kit) -> El {
    let busy = s.widgets.busy;
    let mut panel = ui::panel(k)
        .key("widget-link")
        .child(ui::section(k, "OBS browser source"));
    if matches!(
        management.runtime,
        HuntOverlayManagementRuntime::SetupRequired
    ) {
        return panel.child(ui::paragraph(
            k,
            "The widget's public listener is not set up on this service (HUNT_OVERLAY_PUBLIC_ORIGIN and HUNT_OVERLAY_KEY). Links can be generated once it is.",
        ));
    }
    let active = matches!(
        &management.configuration,
        HuntOverlayManagementConfiguration::Configured {
            link: HuntOverlayManagementConfigurationConfiguredLink::Active,
            ..
        }
    );
    panel = panel.child(ui::paragraph(
        k,
        "Add the link to OBS as a Browser Source (1200 × 800). Anyone with it can see the widget, so treat it like a password; regenerating replaces it.",
    ));
    if let Some(url) = &s.widgets.url {
        let copied = url.clone();
        panel = panel
            .child(
                rune::text(url.clone())
                    .key("widget-url")
                    .selectable(true)
                    .wrap()
                    .w_full()
                    .font(k.ty.mono)
                    .color(k.c.text_base),
            )
            .child(
                Button::new("Copy to clipboard")
                    .variant(ButtonVariant::Outline)
                    .on_press_tx(move |_: &mut Shell, tx| tx.copy(copied.clone()))
                    .build(k),
            );
    }
    let mut buttons = row().gap(8.0).child(
        button(
            k,
            if active {
                "Regenerate link"
            } else {
                "Generate link"
            },
            ButtonVariant::Contrast,
            busy,
            |s| {
                let s = s.stream_mut();
                change(s, Method::Post, "/link", json!({}))
            },
        )
        .key("generate-link"),
    );
    if active {
        buttons = buttons
            .child(
                button(k, "Show link", ButtonVariant::Outline, busy, |s| {
                    let s = s.stream_mut();
                    send(s, Purpose::Copy, Method::Post, "/link/copy", None)
                })
                .key("show-link"),
            )
            .child(button(k, "Disable link", ButtonVariant::Ghost, busy, |s| {
                let s = s.stream_mut();
                s.widgets.url = None;
                change(s, Method::Delete, "/link", json!({}))
            }));
    }
    panel.child(buttons)
}

fn appearance(s: &State, draft: &Draft, k: &Kit) -> El {
    let mut panel = ui::panel(k)
        .key("widget-appearance")
        .child(ui::section(k, "Appearance"));
    let mut colors = row().gap(8.0);
    for (index, label) in COLORS.iter().enumerate() {
        colors = colors.child(
            col().gap(4.0).w(110.0).child(ui::caption(k, *label)).child(
                TextInput::new(&draft.colors[index])
                    .on_edit(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        &mut draft_mut(s).colors[index]
                    })
                    .on_submit(|s: &mut Shell, _| {
                        let s = s.stream_mut();
                        refresh_preview(s)
                    })
                    .build(k)
                    .w(110.0),
            ),
        );
    }
    panel = panel.child(colors);
    let number = |label: &str, edit: &TextEdit, f: fn(&mut State) -> &mut TextEdit| {
        col().gap(4.0).w(160.0).child(ui::caption(k, label)).child(
            TextInput::new(edit)
                .on_edit(move |s: &mut Shell| f(s.stream_mut()))
                .on_submit(|s: &mut Shell, _| {
                    let s = s.stream_mut();
                    refresh_preview(s)
                })
                .build(k)
                .w(160.0),
        )
    };
    panel = panel.child(
        row()
            .gap(8.0)
            .child(number("Opacity (0–1)", &draft.opacity, |s| {
                &mut draft_mut(s).opacity
            }))
            .child(number("Text size (0.8–1.3)", &draft.text_scale, |s| {
                &mut draft_mut(s).text_scale
            }))
            .child(number("Visible games (3–12)", &draft.row_count, |s| {
                &mut draft_mut(s).row_count
            })),
    );
    panel = panel.child(ui::caption(k, "Statistics, in this order"));
    let mut metrics = col().gap(4.0);
    for (metric, label) in METRICS {
        let on = draft.settings.metrics.contains(&metric);
        metrics = metrics.child(
            Checkbox::new(on)
                .label(label)
                .on_toggle(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    toggle_metric(s, metric)
                })
                .build(k),
        );
    }
    panel = panel.child(metrics).child(ui::caption(k, "Sections"));
    let mut sections = col().gap(4.0);
    for (section, label) in SECTIONS {
        let on = draft.settings.sections.contains(&section);
        sections = sections.child(
            Checkbox::new(on)
                .label(label)
                .on_toggle(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    toggle_section(s, section)
                })
                .build(k),
        );
    }
    panel.child(sections).child(
        row()
            .gap(8.0)
            .child(
                button(
                    k,
                    "Save appearance",
                    ButtonVariant::Contrast,
                    s.widgets.busy,
                    |s: &mut Shell| save(s.stream_mut()),
                )
                .key("save-appearance"),
            )
            .child(button(
                k,
                "Discard changes",
                ButtonVariant::Ghost,
                s.widgets.busy,
                |s: &mut Shell| load(s.stream_mut()),
            )),
    )
}

/// The appearance form; it exists whenever its inputs are on screen.
fn draft_mut(s: &mut State) -> &mut Draft {
    s.widgets
        .draft
        .get_or_insert_with(|| Draft::from(&default_settings()))
}

fn default_settings() -> HuntOverlaySettings {
    serde_json::from_value(json!({
        "colors": { "background": "#191724", "panel": "#1f1d2e", "text": "#e0def4", "muted": "#908caa", "accent": "#c4a7e7" },
        "opacity": 0.96, "textScale": 1, "rowCount": 4,
        "metrics": ["start-cost", "winnings", "total", "remaining", "run-average-x", "required-x"],
        "sections": ["opening", "previous-result", "highlights", "games"]
    }))
    .unwrap_or_else(|_| unreachable!("the default widget settings are valid"))
}

/// The overlay as viewers would see it, at the page's width.
pub fn preview(s: &State, k: &Kit) -> El {
    let mut panel = ui::panel(k).key("widget-preview");
    let header = match &s.widgets.preview {
        Some(preview) if preview.sample => ui::item(
            ui::titled(
                k,
                "Preview",
                "Nothing is on stream, so a sample hunt shows how the widget looks.",
            ),
            ui::badge(k, "Sample", theme::rose().gold),
        ),
        Some(_) => ui::item(
            ui::titled(
                k,
                "Preview",
                "What the OBS browser source shows right now, with the settings below.",
            ),
            ui::badge(k, "Live", theme::rose().foam),
        ),
        None => ui::titled(k, "Preview", "Drawing the widget…"),
    };
    panel = panel.child(header);
    if let Some(preview) = &s.widgets.preview {
        panel = panel.child(
            row()
                .w_full()
                .justify_center()
                .padding(16.0)
                .radius(k.radius.md)
                .fill(theme::stage())
                .child(overlay::view(k, preview, 760.0)),
        );
    }
    panel
}

pub fn view(s: &State, k: &Kit) -> El {
    let mut page = col().w_full().gap(16.0);
    match (&s.widgets.management, &s.widgets.draft) {
        (Some(management), Some(draft)) => {
            page = page
                .child(preview(s, k))
                .child(target(s, management, k))
                .child(link(s, management, k))
                .child(appearance(s, draft, k));
        }
        _ => page = page.child(ui::paragraph(k, "Loading the widget settings…")),
    }
    if let Some(error) = &s.widgets.error {
        page = page.child(ui::error_text(k, "widget-error", error));
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_parse_and_validation_names_the_field_to_fix() {
        let mut draft = Draft::from(&default_settings());
        assert!(draft.settings().is_ok());
        draft.colors[4] = TextEdit::new("purple");
        assert!(draft.settings().expect_err("invalid").contains("Accent"));
        draft.colors[4] = TextEdit::new("#c4a7e7");
        draft.row_count = TextEdit::new("40");
        assert!(
            draft
                .settings()
                .expect_err("invalid")
                .contains("Visible games")
        );
    }

    #[test]
    fn changes_carry_the_configuration_revision() {
        let mut s = State::default();
        let management: HuntOverlayManagement = serde_json::from_value(json!({
            "runtime": "ready",
            "configuration": { "kind": "configured", "revision": 7, "settings": default_settings(), "link": "active", "targetHuntId": null }
        }))
        .expect("management");
        receive(
            &mut s,
            Purpose::Load,
            Ok(serde_json::to_value(&management).expect("json")),
        );
        assert!(s.widgets.draft.is_some());
        toggle_metric(&mut s, Metric::Pnl);
        save(&mut s);
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("no call")
        };
        assert_eq!(
            (call.method, call.path.as_str()),
            (Method::Put, "/api/hunt-overlay/settings")
        );
        let body = call.body.as_ref().expect("body");
        assert_eq!(
            body["expected"],
            json!({ "kind": "configured", "revision": 7 })
        );
        assert!(
            body["settings"]["metrics"]
                .as_array()
                .is_some_and(|items| items.contains(&json!("pnl")))
        );
    }
}
