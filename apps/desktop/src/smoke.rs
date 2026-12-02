//! `GHOST_TV_SMOKE="<query>"` searches, opens the first result, plays it
//! for `GHOST_TV_SMOKE_SECS` (default 20), prints what happened and quits. A live end-to-end
//! check (worker, thumbnails, embedded playback) without anyone clicking.
//!
//! `GHOST_TV_SMOKE_BROWSE_SECS` lingers on the results first; `GHOST_TV_SMOKE_HOVER=1`
//! resolves the first result as a hover would, and clicks once it's resolved (the fast path).
//!
//! Debug builds only: a release build ignores every `GHOST_TV_SMOKE*` variable.

use ghost_module_youtube::Page;
use crate::app::{App, Route};
use media_core::Paging;
use ghost_player::Playback;
use rune::Tx;
use std::time::{Duration, Instant};

pub enum Smoke {
    Search { query: String, started: Instant },
    Results { started: Instant },
    Watching { started: Instant, clicked: Instant, first_frame: Option<f64>, secs: f64, reported: u64 },
}

/// A smoke variable's value, given only to a debug build.
fn allowed<T>(value: Option<T>, debug_build: bool) -> Option<T> {
    value.filter(|_| debug_build)
}

/// Whether `name` asks for a smoke mode in this build.
fn asked(name: &str) -> bool {
    allowed(std::env::var_os(name), cfg!(debug_assertions)).is_some()
}

fn env_f64(name: &str, default: f64) -> f64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

impl Smoke {
    pub fn from_env() -> Option<Self> {
        let query = allowed(std::env::var("GHOST_TV_SMOKE").ok(), cfg!(debug_assertions)).filter(|q| !q.trim().is_empty())?;
        Some(Smoke::Search { query, started: Instant::now() })
    }
}

/// Each thread's CPU ticks by name (threads of one name summed).
fn thread_ticks() -> std::collections::BTreeMap<String, u64> {
    let mut out = std::collections::BTreeMap::new();
    let Ok(tasks) = std::fs::read_dir("/proc/self/task") else { return out };
    for task in tasks.flatten() {
        let stat = std::fs::read_to_string(task.path().join("stat")).unwrap_or_default();
        let Some((head, rest)) = stat.rsplit_once(')') else { continue };
        let name = head.split_once('(').map_or("?", |(_, n)| n).to_owned();
        let f: Vec<&str> = rest.split_whitespace().collect();
        let t = f.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) + f.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        *out.entry(name).or_insert(0) += t;
    }
    out
}

/// The threads that took the most CPU since `before`, as "name 3.1%" over `secs`.
fn busiest(before: &std::collections::BTreeMap<String, u64>, secs: f64) -> String {
    let mut d: Vec<(String, u64)> = thread_ticks().into_iter().map(|(n, t)| (n.clone(), t.saturating_sub(before.get(&n).copied().unwrap_or(0)))).collect();
    d.sort_by_key(|(_, t)| std::cmp::Reverse(*t));
    d.iter().take(6).map(|(n, t)| format!("{n} {:.1}%", *t as f64 / 100.0 / secs * 100.0)).collect::<Vec<_>>().join(", ")
}

fn ticks() -> u64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let f: Vec<&str> = stat.rsplit_once(')').map_or("", |(_, r)| r).split_whitespace().collect();
    f.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) + f.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0)
}

pub fn step(s: &mut App, tx: &mut Tx) {
    tx.wake_after(Duration::from_millis(100));
    let Some(smoke) = s.smoke.take() else { return };
    s.smoke = match smoke {
        Smoke::Search { query, started } => {
            s.search.text = query;
            s.submit_search();
            // A twitch.tv link (`GHOST_TV_SMOKE=twitch.tv/<login>`) opens the stream at once.
            if matches!(s.route(), Route::Watch(_)) {
                eprintln!("smoke: opened a Twitch stream ({:.0} ms after launch)", started.elapsed().as_secs_f64() * 1000.0);
                let secs = env_f64("GHOST_TV_SMOKE_SECS", 20.0);
                s.smoke = Some(Smoke::Watching { started, clicked: Instant::now(), first_frame: None, secs, reported: 0 });
                return;
            }
            eprintln!("smoke: searching ({:.0} ms after launch)", started.elapsed().as_secs_f64() * 1000.0);
            Some(Smoke::Results { started })
        }
        Smoke::Results { started } => match s.feed.as_ref().map(|f| (&f.paging, f.videos.first().cloned())) {
            Some((Paging::Ready { .. }, Some(first))) => {
                let hover = std::env::var_os("GHOST_TV_SMOKE_HOVER").is_some();
                if hover && let Some(r) = &mut s.youtube.resolver {
                    r.want(&first.video_id);
                }
                let resolved = s.youtube.resolver.as_ref().is_some_and(|r| r.get(&first.video_id).is_some());
                let browsing = started.elapsed().as_secs_f64() < env_f64("GHOST_TV_SMOKE_BROWSE_SECS", 0.0);
                if browsing || (hover && !resolved && started.elapsed().as_secs_f64() < 15.0) {
                    Some(Smoke::Results { started })
                } else {
                    eprintln!(
                        "smoke: {} results; opening “{}” ({} path) {:.0} ms after launch",
                        s.feed.as_ref().map_or(0, |f| f.videos.len()),
                        first.title,
                        if resolved { "pre-resolved" } else { "resolve on click" },
                        started.elapsed().as_secs_f64() * 1000.0,
                    );
                    s.watch(first);
                    let secs = env_f64("GHOST_TV_SMOKE_SECS", 20.0);
                    Some(Smoke::Watching { started, clicked: Instant::now(), first_frame: None, secs, reported: 0 })
                }
            }
            Some((Paging::Failed(m), _)) => {
                eprintln!("smoke: search failed: {m}");
                tx.quit();
                None
            }
            _ => Some(Smoke::Results { started }),
        },
        Smoke::Watching { started, clicked, mut first_frame, secs, mut reported } => {
            let watched = clicked.elapsed().as_secs_f64();
            let player = s.playback.as_ref().and_then(Playback::player);
            if first_frame.is_none()
                && let Some(p) = player
                && p.status().time > 0.0
            {
                first_frame = Some(watched);
                eprintln!("smoke: playing {:.0} ms after the click", watched * 1000.0);
            }
            if watched < secs {
                // `GHOST_TV_SMOKE_QUALITY=720` switches quality halfway, to check the switch
                // keeps the position.
                let switch = std::env::var("GHOST_TV_SMOKE_QUALITY").ok().and_then(|q| {
                    media_core::Quality::ALL.into_iter().find(|x| x.height().is_some_and(|h| h.to_string() == q))
                });
                if let Some(q) = switch
                    && watched >= secs / 2.0
                    && s.settings.quality != q
                {
                    eprintln!("smoke: switching to {} at {:.1}s", q.label(), player.map_or(0.0, |p| p.status().time));
                    s.set_quality(q);
                }
                // `GHOST_TV_SMOKE_CHANNEL=1`: open the video's channel once its details arrive.
                if std::env::var_os("GHOST_TV_SMOKE_CHANNEL").is_some()
                    && let Some(id) = s.youtube.details.as_ref().and_then(|d| d.info.ready()).and_then(|d| d.channel_id.clone())
                {
                    eprintln!("smoke: opening channel {id} at {watched:.1}s");
                    s.open_channel(&id);
                    s.smoke = None;
                    return;
                }
                // `GHOST_TV_SMOKE_LIVE=1`: two minutes back at the halfway mark, then back to live.
                if std::env::var_os("GHOST_TV_SMOKE_LIVE").is_some() {
                    let half = (secs / 2.0) as u64;
                    if watched as u64 == half && reported < half {
                        eprintln!("smoke: seeking 120 s back (window {:?})", s.dvr());
                        s.seek_live(120.0);
                    }
                    if watched as u64 == half + 4 && reported < half + 4 {
                        eprintln!("smoke: going live");
                        s.go_live();
                    }
                }
                // `GHOST_TV_SMOKE_MINI=1`: a third on the watch page, a third in the mini-player
                // over the page, a third in it while pages are browsed; the CPU each third took.
                if std::env::var_os("GHOST_TV_SMOKE_MINI").is_some() {
                    mini_phases(s, watched, secs, reported);
                }
                let player = s.playback.as_ref().and_then(Playback::player);
                if let Some(p) = player
                    && watched as u64 > reported
                {
                    reported = watched as u64;
                    let st = p.status();
                    let stats = p.take_stats();
                    eprintln!(
                        "smoke: t={watched:.0}s {:?} pos {:.1}s of {:.1}s (live −{:.0}s) hwdec {} | {} frames at {}x{} ({}, {} skipped, {} paced, render {:.2} ms, handoff {:.2} ms)",
                        st.phase, st.time, st.duration.unwrap_or(0.0), s.live_behind(), st.hwdec, stats.frames, stats.size[0], stats.size[1],
                        if stats.zero_copy { "GPU only" } else { "CPU readback" }, stats.skipped, stats.paced, mean(&stats.render_ms), mean(&stats.readback_ms)
                    );
                    if let Some(crate::app::Start::Relayed(live)) = s.start() {
                        eprintln!(
                            "smoke:   twitch {:?} opened {:?} offers {:?} audio {:?} notice {:?}",
                            live.phase, live.opened, live.qualities, p.property("audio-codec-name"), live.notice()
                        );
                    }
                }
                s.smoke = Some(Smoke::Watching { started, clicked, first_frame, secs, reported });
                return;
            }
            if let Some(p) = player {
                let st = p.status();
                eprintln!(
                    "smoke: after {watched:.0}s: {:?}, position {:.1}s, video {:?}, audio {:?}, hwdec {}, dropped {}, CPU time {:.1}s total, route watch={}",
                    st.phase, st.time, (st.video_size, st.duration, p.property("seekable"), p.property("demuxer-cache-time"), p.property("playlist-count")), p.property("audio-codec-name"), st.hwdec, st.dropped_frames,
                    ticks() as f64 / 100.0, matches!(s.route(), Route::Watch(_)),
                );
            } else {
                eprintln!("smoke: no embedded player ({:?})", s.playback.as_ref().and_then(Playback::external_reason));
            }
            let rss_mb = std::fs::read_to_string("/proc/self/statm")
                .ok()
                .and_then(|m| m.split_whitespace().nth(1).and_then(|p| p.parse::<f64>().ok()))
                .map_or(0.0, |pages| pages * 4096.0 / 1_048_576.0);
            eprintln!("smoke: done {:.1}s after launch, RSS {rss_mb:.0} MB", started.elapsed().as_secs_f64());
            tx.quit();
            None
        }
    };
}

/// `GHOST_TV_SMOKE_MINI`'s steps, once a second (`reported` is the last second reported).
fn mini_phases(s: &mut App, watched: f64, secs: f64, reported: u64) {
    use std::sync::Mutex;
    // The CPU ticks and time at the start of the current third.
    /// The process's ticks, when, which third, and each thread's ticks.
    type Mark = (u64, Instant, &'static str, std::collections::BTreeMap<String, u64>);
    static MARK: Mutex<Option<Mark>> = Mutex::new(None);
    let second = watched as u64;
    if second <= reported {
        return;
    }
    let third = (secs / 3.0).max(1.0) as u64;
    let phase = match second / third {
        0 => "watch page",
        1 => "mini-player",
        _ => "mini-player + browsing",
    };
    let mut mark = MARK.lock().unwrap_or_else(|e| e.into_inner());
    // A few seconds into each third, once the stream (or the page under the card) has settled,
    // start counting.
    let settled = second == 3 || second == third + 3 || second == 2 * third + 3;
    if let Some((t0, at, name, threads)) = mark.as_ref()
        && *name != phase
    {
        let secs = at.elapsed().as_secs_f64();
        let cpu = (ticks() - t0) as f64 / 100.0 / secs * 100.0;
        eprintln!("smoke: CPU {name}: {cpu:.1}% of a core over {secs:.1}s ({})", busiest(threads, secs));
        *mark = None;
    }
    if second == third && phase == "mini-player" {
        eprintln!("smoke: to the mini-player at {watched:.1}s");
        s.minimize();
    }
    // Browsing: another page every two seconds.
    if phase == "mini-player + browsing" && second.is_multiple_of(2) {
        use crate::feed::Source;
        let pages = match s.settings.mode {
            crate::platform::Mode::Twitch => [Source::Twitch(ghost_module_twitch::Page::Browse), Source::Twitch(ghost_module_twitch::Page::Streams { language: None }), Source::Twitch(ghost_module_twitch::Page::Following)],
            crate::platform::Mode::YouTube => [Source::YouTube(Page::Search("lofi".into())), Source::YouTube(Page::Search("linux".into())), Source::YouTube(Page::Search("rust".into()))],
        };
        s.open(pages[(second / 2) as usize % 3].clone());
    }
    if mark.is_none() && (settled || second + 1 >= secs as u64) {
        *mark = Some((ticks(), Instant::now(), phase, thread_ticks()));
    }
    if second + 1 >= secs as u64
        && let Some((t0, at, name, threads)) = mark.take()
    {
        let secs = at.elapsed().as_secs_f64().max(0.01);
        let cpu = (ticks() - t0) as f64 / 100.0 / secs * 100.0;
        eprintln!("smoke: CPU {name}: {cpu:.1}% of a core over {secs:.1}s ({})", busiest(&threads, secs));
    }
}

fn mean(v: &[f32]) -> f32 {
    if v.is_empty() { 0.0 } else { v.iter().sum::<f32>() / v.len() as f32 }
}

/// `GHOST_TV_SMOKE_TWITCH_SIGN_IN=1`: starts Twitch's device sign-in once the saved one (if any)
/// has been checked, prints the code to enter at twitch.tv/activate, then reports the account and
/// how many followed channels are live. Never prints tokens or the client id.
pub fn twitch_sign_in(s: &mut App) {
    use ghost_module_twitch::auth::Account;
    use std::sync::atomic::{AtomicU8, Ordering};
    // 0 idle, 1 asked, 2 code printed, 3 signed in, 4 reported.
    static STAGE: AtomicU8 = AtomicU8::new(0);
    if !asked("GHOST_TV_SMOKE_TWITCH_SIGN_IN") {
        return;
    }
    let stage = STAGE.load(Ordering::Relaxed);
    match &s.twitch.account {
        Account::SignedOut { notice } if stage == 0 => {
            if let Some(n) = notice {
                eprintln!("smoke: twitch signed out: {n}");
            }
            eprintln!("smoke: twitch starting the device sign-in");
            s.twitch_sign_in();
            STAGE.store(1, Ordering::Relaxed);
        }
        Account::SignedOut { notice } if stage < 3 && stage > 0 => {
            eprintln!("smoke: twitch sign-in ended: {notice:?}");
            STAGE.store(4, Ordering::Relaxed);
        }
        Account::Authorizing { device, .. } if stage < 2 => {
            eprintln!("smoke: twitch code {} — enter it at https://www.twitch.tv/activate (expires in {} min)", device.user_code, device.expires_in / 60);
            STAGE.store(2, Ordering::Relaxed);
        }
        Account::SignedIn { user, .. } if stage < 3 => {
            eprintln!("smoke: twitch signed in as {}", user.login);
            STAGE.store(3, Ordering::Relaxed);
        }
        Account::SignedIn { .. } if stage == 3 => {
            if let Some(f) = s.feed.as_ref().filter(|f| f.source == crate::feed::Source::Twitch(ghost_module_twitch::Page::Following)) {
                match &f.paging {
                    Paging::Ready { cursor } => {
                        eprintln!("smoke: twitch following: {} live (more pages: {})", f.videos.len(), cursor.is_some());
                        for v in f.videos.iter().take(5) {
                            eprintln!("smoke:   {} — {} · {}", v.author, v.title.chars().take(60).collect::<String>(), v.metadata);
                        }
                        STAGE.store(4, Ordering::Relaxed);
                    }
                    Paging::Failed(m) => {
                        eprintln!("smoke: twitch following failed: {m}");
                        STAGE.store(4, Ordering::Relaxed);
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// `GHOST_TV_SMOKE_ACCOUNTS=1`: waits for the saved sign-ins to be checked, then reports each
/// account (signed in or not; never its name) and its picture as the top bar draws it: the URL's
/// host, and whether the image arrived and decoded. Quits once both pictures are settled, or after
/// `GHOST_TV_SMOKE_SECS` (default 45). Read-only: it signs nothing in or out and plays nothing.
pub fn accounts(s: &mut App, tx: &mut Tx) {
    use ghost_module_youtube::Account;
    use std::sync::OnceLock;
    static STARTED: OnceLock<Instant> = OnceLock::new();
    if !asked("GHOST_TV_SMOKE_ACCOUNTS") {
        return;
    }
    tx.wake_after(Duration::from_millis(250));
    let started = *STARTED.get_or_init(Instant::now);
    let scale = s.thumbs.as_ref().map_or(2.0, ghost_images::Images::scale);
    let youtube = match &s.youtube.account {
        Account::SignedIn { avatar, .. } => Some(avatar.clone()),
        Account::SignedOut { .. } => None,
        _ => return,
    };
    if s.twitch.account.busy() || s.twitch.web.busy() {
        return;
    }
    let twitch = s.twitch.account.user().map(|u| s.twitch.avatar(&u.login).map(|url| ghost_module_twitch::helix::avatar_sized(url, 40.0 * scale)));
    let decoded = |url: &Option<String>| s.thumbs.as_ref().is_some_and(|t| t.has_image(url.as_deref()));
    let settled = |picture: &Option<Option<String>>| picture.as_ref().is_none_or(|url| url.is_some() && decoded(url));
    let timeout = started.elapsed().as_secs_f64() > env_f64("GHOST_TV_SMOKE_SECS", 45.0);
    if !(settled(&youtube) && settled(&twitch)) && !timeout {
        return;
    }
    let report = |service: &str, picture: &Option<Option<String>>| match picture {
        None => eprintln!("smoke: {service} signed out"),
        Some(None) => eprintln!("smoke: {service} signed in, no picture URL (the initial shows)"),
        Some(Some(url)) => {
            let host = url.split('/').nth(2).unwrap_or("?");
            eprintln!("smoke: {service} signed in, picture from {host}: {}", if decoded(&Some(url.clone())) { "decoded" } else { "not decoded" });
        }
    };
    report("youtube", &youtube);
    report("twitch", &twitch);
    eprintln!("smoke: twitch perks {}, top bar shows the {} account", if s.twitch.web.login().is_some() { "on" } else { "off" }, s.settings.mode.label());
    tx.quit();
}

#[cfg(test)]
mod tests {
    use super::allowed;

    #[test]
    fn smoke_variables_reach_debug_builds_only() {
        assert_eq!(allowed(Some("lofi"), true), Some("lofi"));
        assert_eq!(allowed(Some("lofi"), false), None, "a release build ignores GHOST_TV_SMOKE*");
        assert_eq!(allowed(None::<&str>, true), None);
    }
}
