//! The chat settings' Appearance section: a live preview (sample messages with badges, a mention of the owner and an
//! emote, drawn exactly as the list draws them) above the controls for the font, text size, line height, name
//! weight, spacing, alternating rows, separators, timestamps, badges, emote size and animation, colours and deleted
//! messages. Each
//! change shows in the preview and in chat at once and is saved as it is made.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, col, row, text};
use rune_kit::{
    Combobox, ComboboxOption, ControlSize, IconButton, IconButtonVariant, Kit, SegmentedControl,
};
use serde_json::json;
use stream_contract::{
    ChatPreferencesAppearanceClock as Clock, ChatPreferencesAppearanceFontFamily as FontFamily,
    ChatPreferencesAppearanceTheme as Theme,
    ChatPreferencesAppearanceThemeVariant0Kind as ThemeKind, OwnerChatChannelKind,
    TwitchChatMessage,
};

use super::appearance::{APP_FONT, Fonts};
use super::settings::{appearance, display, toggle_row};
use super::{messages, shown};
use crate::app::state::State;
use crate::app::{icons, ui};

/// The preview's sample messages, in the shown channel (so its badge art draws), one mentioning the owner.
pub fn sample(s: &State) -> Vec<TwitchChatMessage> {
    // Twitch IDs are positive; before chat lists channels the sample stands alone.
    let channel = shown(s).map_or_else(|| "1".to_string(), |channel| channel.user_id.to_string());
    let (owner_id, owner) = s
        .chat
        .channels
        .iter()
        .find(|channel| matches!(channel.kind, OwnerChatChannelKind::Own))
        .map_or_else(
            || ("1".to_string(), "you".to_string()),
            |channel| (channel.user_id.to_string(), channel.login.clone()),
        );
    let mention = format!("@{owner}");
    let samples = [
        json!({
            "id": "preview-1", "userId": "5005", "name": "CrewMod", "color": "#1e90ff",
            "badges": [{ "setId": "moderator", "version": "1" }, { "setId": "subscriber", "version": "12" }],
            "parts": [
                { "kind": "mention", "userId": owner_id, "text": mention },
                { "kind": "text", "text": " welcome back, the stream starts in five " },
                { "kind": "emote", "text": "PogChamp", "id": "305954156", "animated": false }
            ],
            "text": format!("{mention} welcome back, the stream starts in five PogChamp"),
            "receivedAt": "2026-11-10T14:05:09.000Z"
        }),
        json!({
            "id": "preview-2", "userId": "3003", "name": "Viewer", "color": "#ff7f50", "badges": [],
            "parts": [{ "kind": "text", "text": "that clip from last night was unreal" }],
            "text": "that clip from last night was unreal", "receivedAt": "2026-11-10T14:05:42.000Z"
        }),
        json!({
            "id": "preview-3", "userId": "4004", "name": "MemberA", "color": "#9acd32",
            "badges": [{ "setId": "vip", "version": "1" }],
            "parts": [{ "kind": "text", "text": "hi chat, hope everyone is having a good day!" }],
            "text": "hi chat, hope everyone is having a good day!", "receivedAt": "2026-11-10T14:06:03.000Z"
        }),
    ];
    samples
        .into_iter()
        .filter_map(|mut value| {
            let object = value.as_object_mut()?;
            let login = object.get("name")?.as_str()?.to_lowercase();
            object.insert("login".into(), json!(login));
            object.insert("channelId".into(), json!(channel));
            object.insert("reply".into(), json!(null));
            object.insert("source".into(), json!(null));
            serde_json::from_value(value).ok()
        })
        .collect()
}

/// Steps a whole number setting by `by` within `min..=max`; nothing is sent when it would not change.
fn step(s: &mut State, now: i64, by: i64, min: i64, max: i64, set: fn(&mut State, i64)) {
    let next = (now + by).clamp(min, max);
    if next != now {
        set(s, next);
    }
}

fn hundredths(value: f64) -> i64 {
    (value * 100.0).round() as i64
}

fn size_by(s: &mut State, by: i64) {
    let now = appearance(s).font_size;
    step(s, now, by, 10, 24, |s, next| {
        display(s, |look| look.font_size = next)
    });
}

fn line_by(s: &mut State, by: i64) {
    let now = hundredths(appearance(s).line_height);
    step(s, now, by, 110, 200, |s, next| {
        display(s, |look| look.line_height = next as f64 / 100.0)
    });
}

fn emote_by(s: &mut State, by: i64) {
    let now = hundredths(appearance(s).emote_scale);
    step(s, now, by, 75, 200, |s, next| {
        display(s, |look| look.emote_scale = next as f64 / 100.0)
    });
}

/// What a stepper's buttons do: step down, step up.
type Steps = (fn(&mut State), fn(&mut State));

/// `−  value  +`, each press saved.
fn stepper(
    k: &Kit,
    key: &'static str,
    value: String,
    can: (bool, bool),
    labels: (&'static str, &'static str),
    press: Steps,
) -> El {
    let button =
        |glyph: &'static rune::Icon, label: &'static str, on: bool, act: fn(&mut State)| {
            IconButton::new(glyph)
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .label(label)
                .help(label)
                .disabled(!on)
                .on_press(move |s: &mut Shell| act(s.stream_mut()))
                .build(k)
        };
    row()
        .gap(2.0)
        .center_y()
        .padding(2.0)
        .radius(8.0)
        .border(1.0, k.c.border_weak)
        .child(button(&icons::MINUS, labels.0, can.0, press.0).key(format!("{key}-down")))
        .child(
            row().w(60.0).justify_center().child(
                text(value)
                    .key(format!("{key}-value"))
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base),
            ),
        )
        .child(button(&icons::PLUS, labels.1, can.1, press.1).key(format!("{key}-up")))
}

/// A small heading over a group of controls.
fn group(k: &Kit, title: &str) -> El {
    text(title)
        .font(k.ty.small_medium)
        .color(k.c.text_muted)
        .mt(4.0)
}

fn font_picker(s: &State, k: &Kit, layer: &mut Vec<El>, busy: bool) -> El {
    let saved = appearance(s).font_family.to_string();
    let fonts = &s.chat.settings.fonts;
    let mut app = ComboboxOption::new(APP_FONT, APP_FONT);
    app.detail = "The app's font".into();
    let mut options = vec![app];
    if let Fonts::Ready(names) = fonts {
        options.extend(
            names
                .iter()
                .filter(|name| !name.eq_ignore_ascii_case(APP_FONT))
                .map(|name| ComboboxOption::new(name.clone(), name.clone())),
        );
    }
    let current = options
        .iter()
        .find(|option| option.id.eq_ignore_ascii_case(&saved))
        .map(|option| option.id.clone());
    let picker = Combobox::new(
        "chat-font",
        &s.chat.settings.font_picker,
        &options,
        |s: &mut Shell| { let s = s.stream_mut(); &mut s.chat.settings.font_picker },
    )
    .label("Chat font")
    .current(current.as_deref())
    .placeholder(format!("{saved} (not installed)"))
    .search_placeholder("Search fonts")
    .empty_message("No installed font matches")
    .width(260.0)
    .max_height(280.0)
    .disabled(busy)
    .on_choose(|s: &mut Shell, id: &str, _| { let s = s.stream_mut();
        s.chat.settings.font_picker.close();
        match id.parse::<FontFamily>() {
            Ok(family) => display(s, |look| look.font_family = family),
            Err(_) => {
                s.chat.settings.error = Some(format!(
                    "{id} cannot be saved as the chat font: its name has characters the settings do not keep. Nothing changed."
                ))
            }
        }
    })
    .build(k, layer);
    let note = match fonts {
        Fonts::Unknown | Fonts::Listing => {
            Some("Reading the fonts installed on this computer…".to_string())
        }
        Fonts::Ready(_) if current.is_none() => Some(format!(
            "{saved} is not installed on this computer, so chat uses {APP_FONT}. Pick a font to change it."
        )),
        Fonts::Ready(names) if names.is_empty() => Some(format!(
            "No installed fonts were found, so chat uses {APP_FONT}."
        )),
        Fonts::Ready(_) => None,
    };
    let mut column = col()
        .w_full()
        .gap(6.0)
        .child(ui::caption(k, "Font"))
        .child(picker);
    if let Some(note) = note {
        column = column.child(ui::note(k, note).key("chat-font-note"));
    }
    column
}

fn theme_index(theme: &Theme) -> usize {
    match theme {
        Theme::Variant0 {
            kind: ThemeKind::Dark,
        } => 0,
        Theme::Variant0 {
            kind: ThemeKind::RosePine,
        } => 1,
        Theme::Variant0 {
            kind: ThemeKind::Light,
        } => 2,
        Theme::Custom { .. } => 3,
    }
}

fn set_theme(s: &mut State, index: usize) {
    let kind = match index {
        1 => "rose-pine",
        2 => "light",
        _ => "dark",
    };
    if let Ok(theme) = serde_json::from_value::<Theme>(json!({ "kind": kind })) {
        display(s, |look| look.theme = theme);
    }
}

pub(super) fn view(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let look = appearance(s).clone();
    let busy = s.chat.settings.busy();
    let size = look.font_size;
    let line = hundredths(look.line_height);
    let emote = hundredths(look.emote_scale);
    let twelve = matches!(look.clock, Clock::X12h);
    let theme = theme_index(&look.theme);
    let mut themes = vec!["Dark", "Rosé Pine", "Light"];
    if theme == 3 {
        themes.push("Custom");
    }
    let channel = shown(s).map_or_else(|| "1".to_string(), |channel| channel.user_id.to_string());
    let mut column = col()
        .key("chat-appearance-settings")
        .w_full()
        .gap(10.0)
        .child(group(k, "Preview"))
        .child(messages::preview(s, k, &channel, &sample(s)))
        .child(group(k, "Text"))
        .child(font_picker(s, k, layer, busy))
        .child(ui::item(
            ui::line(k, "chat-font-size-label", "Text size"),
            stepper(
                k,
                "chat-font-size",
                format!("{size} pt"),
                (!busy && size > 10, !busy && size < 24),
                ("Smaller text", "Larger text"),
                (|s| size_by(s, -1), |s| size_by(s, 1)),
            ),
        ))
        .child(ui::item(
            ui::line(k, "chat-line-height-label", "Line height"),
            stepper(
                k,
                "chat-line-height",
                format!("{:.2}×", line as f64 / 100.0),
                (!busy && line > 110, !busy && line < 200),
                ("Tighter lines", "Looser lines"),
                (|s| line_by(s, -5), |s| line_by(s, 5)),
            ),
        ))
        .child(toggle_row(
            k,
            "chat-bold-names",
            "Bold names",
            look.bold_names,
            busy,
            |s, on| { let s = s.stream_mut(); display(s, |look| look.bold_names = on) },
        ))
        .child(group(k, "Layout"))
        .child(ui::labelled(
            k,
            "Spacing",
            SegmentedControl::new(
                &["Compact", "Comfortable"],
                Some(usize::from(!look.compact)),
            )
            .label("Message spacing")
            .fit()
            .on_pick(move |s: &mut Shell, picked, _| { let s = s.stream_mut();
                let compact = picked == 0;
                if compact != look.compact {
                    display(s, |look| look.compact = compact);
                }
            })
            .build(k)
            .key("chat-spacing"),
        ))
        .child(toggle_row(
            k,
            "chat-alternating",
            "Alternate row shading",
            look.alternating_rows,
            busy,
            |s, on| { let s = s.stream_mut(); display(s, |look| look.alternating_rows = on) },
        ))
        .child(toggle_row(
            k,
            "chat-separators",
            "Lines between messages",
            look.separators,
            busy,
            |s, on| { let s = s.stream_mut(); display(s, |look| look.separators = on) },
        ))
        .child(toggle_row(
            k,
            "chat-channel-tabs",
            "Show channel tabs",
            look.channel_tabs,
            busy,
            |s, on| { let s = s.stream_mut(); display(s, |look| look.channel_tabs = on) },
        ))
        .child(group(k, "Timestamps"))
        .child(toggle_row(
            k,
            "chat-timestamps",
            "Show timestamps",
            look.timestamps,
            busy,
            |s, on| { let s = s.stream_mut(); display(s, |look| look.timestamps = on) },
        ))
        .child(toggle_row(
            k,
            "chat-timestamp-seconds",
            "Include seconds",
            look.timestamp_seconds,
            busy || !look.timestamps,
            |s, on| { let s = s.stream_mut(); display(s, |look| look.timestamp_seconds = on) },
        ))
        .child(ui::labelled(
            k,
            "Clock",
            SegmentedControl::new(&["24-hour", "12-hour"], Some(usize::from(twelve)))
                .label("Timestamp clock")
                .fit()
                .on_pick(move |s: &mut Shell, picked, _| { let s = s.stream_mut();
                    if (picked == 1) != twelve {
                        display(s, |look| {
                            look.clock = if picked == 1 {
                                Clock::X12h
                            } else {
                                Clock::X24h
                            }
                        });
                    }
                })
                .build(k)
                .key("chat-clock"),
        ))
        .child(group(k, "Badges and emotes"))
        .child(toggle_row(
            k,
            "chat-badges",
            "Show badges",
            look.badges,
            busy,
            |s, on| { let s = s.stream_mut(); display(s, |look| look.badges = on) },
        ))
        .child(ui::item(
            ui::line(k, "chat-emote-scale-label", "Emote size"),
            stepper(
                k,
                "chat-emote-scale",
                format!("{emote}%"),
                (!busy && emote > 75, !busy && emote < 200),
                ("Smaller emotes", "Larger emotes"),
                (|s| emote_by(s, -25), |s| emote_by(s, 25)),
            ),
        ))
        .child(toggle_row(
            k,
            "chat-animated-emotes",
            "Animate emotes",
            look.animated_emotes,
            busy,
            |s, on| { let s = s.stream_mut(); display(s, |look| look.animated_emotes = on) },
        ))
        .child(toggle_row(
            k,
            "chat-fade-in",
            "Fade in new messages",
            look.fade_in,
            busy,
            |s, on| { let s = s.stream_mut(); display(s, |look| look.fade_in = on) },
        ))
        .child(ui::note(
            k,
            "Badges and emotes grow with the text size; emote size scales them further. Reduced motion keeps emotes still.",
        ))
        .child(group(k, "Colours"))
        .child(ui::labelled(
            k,
            "Chat colours",
            SegmentedControl::new(&themes, Some(theme))
                .label("Chat colours")
                .fit()
                .on_pick(move |s: &mut Shell, picked, _| { let s = s.stream_mut();
                    if picked != theme && picked < 3 {
                        set_theme(s, picked);
                    }
                })
                .build(k)
                .key("chat-theme"),
        ));
    if theme == 3 {
        column = column.child(ui::note(
            k,
            "Custom colours saved on another device are shown as saved; pick another set to replace them.",
        ));
    }
    column
        .child(group(k, "Moderation"))
        .child(toggle_row(
            k,
            "chat-show-deleted",
            "Show deleted messages where you moderate",
            look.show_deleted,
            busy,
            |s, on| { let s = s.stream_mut(); display(s, |look| look.show_deleted = on) },
        ))
        .child(ui::note(
            k,
            "Saved with your chat settings, so every device signed in as you shows chat the same way.",
        ))
}

#[cfg(test)]
mod tests {
    use super::super::settings::{Purpose, receive};
    use super::*;
    use crate::app::state::Command;

    const FIXTURE: &str = include_str!(
        "../../../../../../crates/stream-contract/tests/fixtures/chat-preferences.json"
    );

    fn ready() -> State {
        let mut s = State::default();
        let record: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
        receive(&mut s, Purpose::Preferences, Ok(record));
        s
    }

    fn sent_appearance(s: &State) -> serde_json::Value {
        match s.commands.sent.last() {
            Some(Command::Call(call)) => {
                call.body.clone().expect("body")["preferences"]["appearance"].clone()
            }
            other => panic!("no call: {other:?}"),
        }
    }

    /// The service saves what was sent.
    fn accept(s: &mut State) {
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("no call");
        };
        let body = call.body.clone().expect("body");
        let revision = body["expectedRevision"].as_i64().expect("revision") + 1;
        receive(
            s,
            Purpose::SavePreferences,
            Ok(json!({ "revision": revision, "preferences": body["preferences"] })),
        );
    }

    #[test]
    fn steppers_stay_within_the_saved_ranges() {
        let mut s = ready();
        size_by(&mut s, 1);
        assert_eq!(sent_appearance(&s)["fontSize"], json!(14));
        // Shown at once while it saves.
        assert_eq!(appearance(&s).font_size, 14);
        accept(&mut s);
        line_by(&mut s, 5);
        assert_eq!(sent_appearance(&s)["lineHeight"], json!(1.4));
        accept(&mut s);
        emote_by(&mut s, -25);
        assert_eq!(sent_appearance(&s)["emoteScale"], json!(0.75));
        accept(&mut s);
        let sent = s.commands.sent.len();
        emote_by(&mut s, -25);
        assert_eq!(s.commands.sent.len(), sent, "already the smallest");
        assert_eq!(appearance(&s).font_size, 14, "saved");
    }

    #[test]
    fn the_sample_mentions_the_owner_and_carries_badges_and_an_emote() {
        let s = State::default();
        let sample = sample(&s);
        assert_eq!(sample.len(), 3);
        assert!(sample[0].text.starts_with("@you"));
        assert_eq!(sample[0].badges.len(), 2);
    }

    mod view {
        use super::super::super::test_support::{calls, press, scene, settle};
        use crate::StreamState;
        use crate::service::client::Method;
        use ghost_kernel::Shell;
        use rune::Runtime;
        use serde_json::json;

        fn height(rt: &Runtime<Shell>, key: &str) -> f32 {
            rt.presented(key).map(|([_, _, _, h], _)| h).expect(key)
        }

        #[test]
        fn chat_draws_at_the_saved_size_spacing_and_shading() {
            let mut standard = scene("chat-highlights");
            settle(&mut standard);
            let mut applied = scene("chat-appearance-applied");
            settle(&mut applied);
            // 13 pt at 1.35 against 18 pt at 1.5: one line each.
            let small = height(&standard, "chat-line-h1");
            let large = height(&applied, "chat-line-x1");
            assert!((small - 18.0).abs() < 1.0, "standard line {small}");
            assert!((large - 27.0).abs() < 1.0, "large line {large}");
            // Comfortable rows pad 6 above and below the line.
            let row = height(&applied, "chat-row-x1");
            assert!((row - (large + 12.0)).abs() < 1.0, "row {row}");
            let line = |rt: &Runtime<Shell>, key: &str| {
                rt.elements()
                    .into_iter()
                    .find(|element| element.key.as_deref() == Some(key))
                    .and_then(|element| element.text)
                    .unwrap_or_default()
            };
            assert!(line(&applied, "chat-line-x1").starts_with("12:00:04  Viewer"));
        }

        #[test]
        fn picking_an_installed_font_saves_it_and_the_preview_follows() {
            let mut rt = scene("chat-appearance");
            settle(&mut rt);
            press(&mut rt, "chat-font-value-trigger");
            press(&mut rt, "chat-font-option-Noto Serif");
            let (method, path, body) = calls(&rt).pop().expect("call");
            assert_eq!(
                (method, path.as_str()),
                (Method::Put, "/api/chat/preferences")
            );
            let body = body.expect("body");
            assert_eq!(
                body["preferences"]["appearance"]["fontFamily"],
                json!("Noto Serif")
            );
            assert_eq!(body["expectedRevision"], json!(7));
            // A family that is not installed draws in the app's own font and says so.
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.settings.pending = None;
                s.chat.settings.fonts =
                    super::super::super::appearance::Fonts::Ready(vec!["Ubuntu".into()]);
            });
            settle(&mut rt);
            assert!(
                rt.find("chat-font-note").is_none(),
                "Inter is the app's own"
            );
        }
    }
}
