//! Home's Stream preview panel: Twitch's live thumbnail at 16:9 across the panel, fetched again about once a minute
//! while live and shown, or the channel's offline image; and a way to watch the stream in the browser.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, SurfaceFit, col, el, icon, row};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};
use stream_contract::{
    TwitchStreamBroadcast, TwitchStreamSnapshot, TwitchStreamSnapshotBroadcast as Broadcast,
};

use super::home;
use super::home_dashboard::{self, PanelId};
use crate::app::images;
use crate::app::state::{Page, State};
use crate::app::{icons, theme, ui};

/// Preview images kept: the one shown and the one loading after it.
const KEPT: usize = 2;

/// `url` for the minute of `fetched_at`, so Twitch's CDN serves a new frame once a minute and not on every snapshot.
pub fn minute_url(url: &str, fetched_at: &str) -> String {
    let minute: String = fetched_at
        .chars()
        .take(16)
        .filter(char::is_ascii_digit)
        .collect();
    let separator = if url.contains('?') { '&' } else { '?' };
    format!("{url}{separator}t={minute}")
}

/// Asks for the preview a snapshot calls for, while Home shows the panel: the live frame of this minute (forgetting
/// older frames), or the offline image.
pub fn refresh(s: &mut State) {
    if s.page != Page::Home || !home_dashboard::shown(s, PanelId::Preview) {
        return;
    }
    let Some(Ok(snapshot)) = &s.home.snapshot else {
        return;
    };
    let wanted = match &snapshot.broadcast {
        Broadcast::Ready {
            value: TwitchStreamBroadcast::Live { preview_url, .. },
        } => minute_url(preview_url, snapshot.fetched_at.as_str()),
        _ => {
            if let Some(url) = snapshot.offline_image_url.clone() {
                images::request(s, url);
            }
            return;
        }
    };
    if s.home.previews.last() == Some(&wanted) {
        return;
    }
    images::request(s, wanted.clone());
    s.home.previews.push(wanted);
    while s.home.previews.len() > KEPT {
        let old = s.home.previews.remove(0);
        images::forget(s, &old);
    }
}

fn frame(k: &Kit, picture: Option<rune::Pixels>, placeholder: &str) -> El {
    let inner = match picture {
        Some(pixels) => el()
            .w_full()
            .h_full()
            .radius(k.radius.md)
            .pixels_fit(&pixels, SurfaceFit::Fill),
        None => col()
            .w_full()
            .h_full()
            .gap(6.0)
            .center()
            .child(icon(&icons::TV, 28.0).color(k.c.icon_faint))
            .child(ui::caption(k, placeholder)),
    };
    col()
        .key("preview-frame")
        .w_full()
        .aspect_ratio(16.0 / 9.0)
        .radius(k.radius.md)
        .fill(k.c.layer_02)
        .child(inner)
}

pub fn body(s: &State, k: &Kit, snapshot: Option<&TwitchStreamSnapshot>) -> El {
    let Some(snapshot) = snapshot else {
        return ui::note(k, "Reading your channel from Twitch…");
    };
    let r = theme::rose();
    let picture = match &snapshot.broadcast {
        Broadcast::Ready {
            value:
                TwitchStreamBroadcast::Live {
                    uptime_seconds,
                    viewers,
                    ..
                },
        } => {
            // The newest frame that has arrived; the previous one stays until it does.
            let shown = s
                .home
                .previews
                .iter()
                .rev()
                .find_map(|url| s.images.pixels(url));
            col()
                .w_full()
                .child(frame(k, shown, "Loading the preview…"))
                .child(
                    row()
                        .gap(6.0)
                        .child(home::status(
                            k,
                            format!("LIVE {}", home::span(*uptime_seconds)),
                            r.love,
                        ))
                        .child(home::status(
                            k,
                            format!("{} watching", home::grouped(*viewers)),
                            r.subtle,
                        ))
                        .absolute(8.0, 8.0),
                )
        }
        _ => {
            let offline = snapshot
                .offline_image_url
                .as_ref()
                .and_then(|url| s.images.pixels(url));
            col()
                .w_full()
                .child(frame(k, offline, "Offline"))
                .child(home::status(k, "Offline".into(), r.subtle).absolute(8.0, 8.0))
        }
    };
    let url = format!("https://www.twitch.tv/{}", snapshot.login.as_str());
    col()
        .w_full()
        .gap(12.0)
        .key("preview")
        .child(picture)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    ui::caption(k, "Twitch updates the preview about once a minute.")
                        .wrap()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                )
                .child(
                    Button::new("Watch in browser")
                        .icon(&icons::EXTERNAL)
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .on_press_tx(move |s: &mut Shell, tx| {
                            let s = s.stream_mut();
                            if tx.open_url(&url).is_err() {
                                s.notice =
                                    Some(format!("Could not open the browser. Visit {url}."));
                            }
                        })
                        .build(k)
                        .key("preview-watch"),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::pages::home_dashboard::default_layout;
    use crate::app::state::Command;

    const SNAPSHOT: &str =
        include_str!("../../../../../crates/stream-contract/tests/fixtures/stream-snapshot.json");

    fn snapshot(fetched_at: &str) -> TwitchStreamSnapshot {
        let mut value: serde_json::Value = serde_json::from_str(SNAPSHOT).expect("fixture");
        value["fetchedAt"] = fetched_at.into();
        serde_json::from_value(value).expect("snapshot")
    }

    fn fetched(s: &State) -> Vec<String> {
        s.commands
            .sent
            .iter()
            .filter_map(|command| match command {
                Command::FetchImage(url) => Some(url.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_minute_marks_the_url() {
        assert_eq!(
            minute_url(
                "https://static-cdn.jtvnw.net/a-640x360.jpg",
                "2026-11-10T12:04:31.000Z"
            ),
            "https://static-cdn.jtvnw.net/a-640x360.jpg?t=202611101204"
        );
        assert_eq!(
            minute_url("https://x/a?b=1", "2026-11-10T12:04"),
            "https://x/a?b=1&t=202611101204"
        );
    }

    #[test]
    fn the_live_preview_is_fetched_once_a_minute_only_while_the_panel_shows() {
        // Home is the page a new window shows.
        let mut s = State::default();
        s.home.snapshot = Some(Ok(snapshot("2026-11-10T12:00:05.000Z")));
        // Hidden by default: nothing is fetched.
        refresh(&mut s);
        assert!(fetched(&s).is_empty());
        s.home.layouts.current_mut().slots = default_layout()
            .into_iter()
            .map(|slot| home_dashboard::Slot {
                visible: true,
                ..slot
            })
            .collect();
        refresh(&mut s);
        s.home.snapshot = Some(Ok(snapshot("2026-11-10T12:00:45.000Z")));
        refresh(&mut s);
        assert_eq!(fetched(&s).len(), 1, "the same minute is fetched once");
        for minute in 1..4 {
            s.home.snapshot = Some(Ok(snapshot(&format!("2026-11-10T12:0{minute}:05.000Z"))));
            refresh(&mut s);
        }
        assert_eq!(fetched(&s).len(), 4);
        // Only the shown frame and the next one are kept.
        assert_eq!(s.home.previews.len(), KEPT);
        assert!(s.home.previews[1].ends_with("t=202611101203"));
        s.page = Page::Chat;
        s.home.snapshot = Some(Ok(snapshot("2026-11-10T12:09:05.000Z")));
        refresh(&mut s);
        assert_eq!(
            fetched(&s).len(),
            4,
            "nothing is fetched while Home is not shown"
        );
    }
}
