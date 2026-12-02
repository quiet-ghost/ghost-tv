//! Headless scenes of chat emotes. Scenes have no network, so each emote's art is drawn here as a simple face in the
//! provider's spirit (a wide one for 7TV's wide emote, rain for the zero-width one) and stacks are composed exactly
//! as the fetcher composes them. `chat-emotes-animated` plays multi-frame art: catJAM bobs and changes colour, the rain
//! falls (so both its stacks move), and a native animated Twitch emote blinks.

use image::{Rgba, RgbaImage};
use rune::Pixels;
use serde_json::{Value, json};

use super::emotes;
use super::{Purpose, apply, receive};
use crate::app::images;
use crate::app::images::animation::{self, Animation, Layer};
use crate::app::state::State;
use crate::app::{scenes, settings};
use crate::service::chat::ChatEvent;

/// One sample emote: provider, scope, name, picker group, zero-width, width in heights, colour.
struct Sample(
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    bool,
    u32,
    [u8; 3],
);

const SAMPLES: [Sample; 10] = [
    Sample(
        "twitch",
        "user",
        "Kappa",
        "Twitch",
        false,
        1,
        [0xe0, 0xde, 0xf4],
    ),
    Sample(
        "twitch",
        "user",
        "memberaHype",
        "MemberA",
        false,
        1,
        [0xc4, 0xa7, 0xe7],
    ),
    Sample(
        "twitch",
        "user",
        "ghostWave",
        "SampleViewer",
        false,
        1,
        [0x9c, 0xcf, 0xd8],
    ),
    Sample(
        "7tv",
        "channel",
        "catJAM",
        "Channel",
        false,
        1,
        [0xf6, 0xc1, 0x77],
    ),
    Sample(
        "7tv",
        "channel",
        "RainTime",
        "Channel",
        true,
        1,
        [0x9c, 0xcf, 0xd8],
    ),
    Sample(
        "7tv",
        "channel",
        "widepeepoHappy",
        "Channel",
        false,
        3,
        [0x8e, 0xc0, 0x7c],
    ),
    Sample(
        "7tv",
        "global",
        "EZ",
        "Global",
        false,
        1,
        [0xeb, 0xbc, 0xba],
    ),
    Sample(
        "bttv",
        "global",
        "monkaS",
        "Global",
        false,
        1,
        [0x8e, 0xc0, 0x7c],
    ),
    Sample(
        "bttv",
        "channel",
        "Clap",
        "Channel",
        false,
        1,
        [0xf6, 0xc1, 0x77],
    ),
    Sample(
        "ffz",
        "global",
        "LULW",
        "Global",
        false,
        1,
        [0xeb, 0x6f, 0x92],
    ),
];

/// The native Twitch emote in the scene's messages.
const POGCHAMP: &str = "305954156";

fn host(provider: &str) -> &'static str {
    match provider {
        "twitch" => "https://static-cdn.jtvnw.net/emoticons/v2",
        "7tv" => "https://cdn.7tv.app/emote",
        "bttv" => "https://cdn.betterttv.net/emote",
        _ => "https://cdn.frankerfacez.com/emote",
    }
}

fn still(sample: &Sample) -> String {
    format!("{}/{}/2x_static.webp", host(sample.0), sample.2)
}

/// The art chat draws: the animated 2× for 7TV's (animated) samples, else the still.
fn drawn(sample: &Sample) -> String {
    if sample.0 == "7tv" {
        format!("{}/{}/2x.webp", host(sample.0), sample.2)
    } else {
        still(sample)
    }
}

fn emote_json(sample: &Sample) -> Value {
    let base = format!("{}/{}", host(sample.0), sample.2);
    json!({
        "name": sample.2, "provider": sample.0, "scope": sample.1, "group": sample.3,
        "images": {
            "small": format!("{base}/1x.webp"), "large": format!("{base}/2x.webp"),
            "still": format!("{base}/1x_static.webp"), "largeStill": format!("{base}/2x_static.webp")
        },
        "animated": sample.0 == "7tv", "zeroWidth": sample.4, "listed": true
    })
}

/// A face `wide` heights wide in `color`: a rounded body, two eyes and a smile.
fn face(wide: u32, color: [u8; 3]) -> RgbaImage {
    let side = 56u32;
    let (w, h) = (side * wide, side);
    let mut image = RgbaImage::new(w, h);
    let radius = side as f32 / 2.0 - 2.0;
    let dark = Rgba([0x19, 0x17, 0x24, 255]);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // A stadium: the circle stretched along x for wide emotes.
            let cx = fx.clamp(radius + 2.0, w as f32 - radius - 2.0);
            let distance = ((fx - cx).powi(2) + (fy - h as f32 / 2.0).powi(2)).sqrt();
            let alpha = (radius + 0.5 - distance).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let eye = |ex: f32| ((fx - ex).powi(2) + (fy - 22.0).powi(2)).sqrt() < 4.5;
            let middle = w as f32 / 2.0;
            let smile = {
                let dy = fy - 30.0;
                let dx = (fx - middle) / (8.0 * wide as f32).max(8.0);
                dy > 0.0 && (dx * dx * 64.0 + dy * dy - 100.0).abs() < 18.0 && dy < 12.0
            };
            let pixel = if eye(middle - 10.0) || eye(middle + 10.0) || smile {
                dark
            } else {
                Rgba([color[0], color[1], color[2], (alpha * 255.0) as u8])
            };
            image.put_pixel(x, y, pixel);
        }
    }
    image
}

/// Rain over a transparent ground: what the zero-width emote draws over its base.
fn rain() -> RgbaImage {
    rain_at(0)
}

/// The rain fallen `drop` pixels.
fn rain_at(drop: u32) -> RgbaImage {
    let mut image = RgbaImage::new(56, 56);
    // Bold streaks, so they still read at the line's height.
    for (x0, y0) in [
        (4u32, 0u32),
        (20, 10),
        (36, 2),
        (48, 18),
        (10, 30),
        (30, 34),
        (44, 40),
    ] {
        for step in 0..14u32 {
            for thick in 0..4u32 {
                let (x, y) = (x0 + step / 3 + thick, (y0 + step + drop) % 56);
                if x < 56 && y < 56 {
                    image.put_pixel(x, y, Rgba([0x31, 0x74, 0x8f, 255]));
                }
            }
        }
    }
    image
}

fn pixels(image: RgbaImage) -> Pixels {
    let pixels = Pixels::new();
    pixels.set(image.width(), image.height(), image.into_raw());
    pixels
}

fn art(sample: &Sample) -> RgbaImage {
    if sample.4 {
        rain()
    } else {
        face(sample.5, sample.6)
    }
}

/// Chat with 7TV, BTTV, FFZ and zero-width emotes in its messages, their art drawn here.
pub fn emotes(s: &mut State) {
    scenes::chat(s);
    let message = |id: &str, user: &str, name: &str, color: &str, parts: Value| {
        let text: String = parts
            .as_array()
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(|part| part["text"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        json!({
            "id": id, "channelId": "1001", "userId": user, "name": name, "login": name.to_lowercase(),
            "text": text, "color": color, "badges": [], "parts": parts, "reply": null, "source": null,
            "receivedAt": "2026-11-10T12:01:00.000Z"
        })
    };
    let frame = json!({ "kind": "full", "snapshot": {
        "channelId": "1001", "epoch": "00000000-0000-4000-8000-000000000001", "revision": 9, "receivedCount": 5,
        "retainedBytes": 900, "state": "live", "gaps": 0, "messages": [
            message("e1", "3003", "Viewer", "#ff7f50", json!([{ "kind": "text", "text": "catJAM catJAM the bonus is coming" }])),
            message("e2", "4004", "MemberA", "#9acd32", json!([
                { "kind": "emote", "text": "PogChamp", "id": POGCHAMP, "animated": false },
                { "kind": "text", "text": " RainTime nice hit EZ Clap" }
            ])),
            message("e3", "5005", "CrewMod", "#1e90ff", json!([{ "kind": "text", "text": "LULW that was close monkaS" }])),
            message("e4", "6006", "Caster", "#c4a7e7", json!([
                { "kind": "mention", "userId": "1001", "text": "@sampleviewer" },
                { "kind": "text", "text": " widepeepoHappy RainTime thanks for the stream" }
            ]))
        ]
    }});
    if let Ok(frame) = serde_json::from_value(frame) {
        apply(s, ChatEvent::Frame(Box::new(frame)));
    }
    let set = json!({
        "channelId": "1001",
        "emotes": SAMPLES.iter().map(emote_json).collect::<Vec<_>>(),
        "providers": [
            { "provider": "twitch", "scope": "user", "state": { "kind": "ready", "count": 3 } },
            { "provider": "7tv", "scope": "global", "state": { "kind": "ready", "count": 1 } },
            { "provider": "7tv", "scope": "channel", "state": { "kind": "ready", "count": 3 } },
            { "provider": "bttv", "scope": "global", "state": { "kind": "ready", "count": 1 } },
            { "provider": "bttv", "scope": "channel", "state": { "kind": "ready", "count": 1 } },
            { "provider": "ffz", "scope": "global", "state": { "kind": "ready", "count": 1 } },
            { "provider": "ffz", "scope": "channel", "state": { "kind": "unavailable", "message": "FrankerFaceZ did not answer. Chat stays readable; it is asked again on reconnect." } }
        ]
    });
    receive(s, Purpose::Emotes("1001".into()), Ok(set));
    // The art, as the fetcher would have loaded it, and the stacks as it composes them.
    for sample in &SAMPLES {
        s.images.insert(&still(sample), pixels(art(sample)));
        s.images.insert(&drawn(sample), pixels(art(sample)));
    }
    let pog = face(1, [0xf6, 0xc1, 0x77]);
    s.images
        .insert(&images::emote_url(POGCHAMP, false), pixels(pog.clone()));
    let rain_url = drawn(&SAMPLES[4]);
    let stacks = [
        (images::emote_url(POGCHAMP, false), pog),
        (drawn(&SAMPLES[5]), face(SAMPLES[5].5, SAMPLES[5].6)),
    ];
    for (base, image) in stacks {
        if let Some(stacked) = images::compose(&[image, rain()]) {
            s.images
                .insert(&images::stack(&base, &[&rain_url]), pixels(stacked));
        }
    }
    let preferences = json!({
        "revision": 1,
        "enabledTools": ["hunts", "game-picker", "ante-prices", "reports", "imports", "account"],
        "homeLayouts": { "active": 0, "layouts": [{ "name": "Default", "split": 0.72, "panels": [] }] },
        "quickActions": ["poll", "prediction", "ad", "raid", "shoutout", "marker", "clip"],
        "recentEmotes": []
    });
    settings::receive(s, settings::Purpose::Load, Ok(preferences));
}

/// `image` moved `dy` pixels down, on a canvas of its own size.
fn shifted(image: &RgbaImage, dy: i64) -> RgbaImage {
    let mut out = RgbaImage::new(image.width(), image.height());
    image::imageops::overlay(&mut out, image, 0, dy);
    out
}

/// catJAM's eight frames, 0.1 s each: it bobs and its colour cycles from gold to rose to foam.
fn jam() -> Option<Animation> {
    let colors = [
        [0xf6, 0xc1, 0x77],
        [0xeb, 0x6f, 0x92],
        [0x9c, 0xcf, 0xd8],
        [0xc4, 0xa7, 0xe7],
    ];
    let frames = (0..8)
        .map(|index: usize| {
            let bob = [0i64, -4, -8, -4, 0, 4, 8, 4][index];
            (shifted(&face(1, colors[index / 2]), bob), 0.1)
        })
        .collect();
    Animation::new(frames, None)
}

/// The rain's six frames, 0.08 s each, falling a step each.
fn falling() -> Option<Animation> {
    let frames = (0..6).map(|index| (rain_at(index * 9), 0.08)).collect();
    Animation::new(frames, None)
}

/// A native emote that blinks: eyes open for 0.4 s, shut for 0.2 s.
fn blink() -> Option<Animation> {
    let open = face(1, [0xa3, 0xbe, 0x8c]);
    let mut shut = open.clone();
    for y in 17..28 {
        for x in 0..56 {
            if shut.get_pixel(x, y)[3] == 255 && shut.get_pixel(x, y)[0] == 0x19 {
                shut.put_pixel(x, y, Rgba([0xa3, 0xbe, 0x8c, 255]));
            }
        }
    }
    Animation::new(vec![(open, 0.4), (shut, 0.2)], None)
}

/// The native animated Twitch emote in the animated scene.
const BLINK: &str = "emotesv2_blink";

/// `chat-emotes` with moving art: catJAM, the rain (and so both stacks over it) and a native animated emote play.
/// Render it at two `--at` times to see different frames.
pub fn animated(s: &mut State) {
    emotes(s);
    let add = json!({
        "kind": "delta", "channelId": "1001", "epoch": "00000000-0000-4000-8000-000000000001", "baseRevision": 9,
        "revision": 10, "receivedCount": 6, "retainedBytes": 1000, "state": "live", "gaps": 0, "removed": [],
        "added": [{
            "id": "e5", "channelId": "1001", "userId": "7007", "name": "Blinker", "login": "blinker",
            "text": "blinkWave catJAM catJAM", "color": "#a3be8c", "badges": [], "reply": null, "source": null,
            "receivedAt": "2026-11-10T12:02:00.000Z",
            "parts": [
                { "kind": "emote", "text": "blinkWave", "id": BLINK, "animated": true },
                { "kind": "text", "text": " catJAM catJAM" }
            ]
        }]
    });
    if let Ok(frame) = serde_json::from_value(add) {
        apply(s, ChatEvent::Frame(Box::new(frame)));
    }
    // The samples fit the frame budget; one that did not would stay still, as the fetcher keeps it.
    let moving = [
        (drawn(&SAMPLES[3]), jam()),
        (drawn(&SAMPLES[4]), falling()),
        (images::emote_url(BLINK, true), blink()),
    ];
    for (url, animation) in moving {
        if let Some(animation) = animation {
            s.images.insert_animation(&url, animation);
        }
    }
    let rain_url = drawn(&SAMPLES[4]);
    let bases = [
        (
            images::emote_url(POGCHAMP, false),
            face(1, [0xf6, 0xc1, 0x77]),
        ),
        (drawn(&SAMPLES[5]), face(SAMPLES[5].5, SAMPLES[5].6)),
    ];
    for (base, image) in bases {
        let Some(rain) = falling() else { continue };
        let layers = [Layer::Still(image), Layer::Moving(rain)];
        if let Some(Layer::Moving(stacked)) = animation::stack(&layers, images::compose) {
            s.images
                .insert_animation(&images::stack(&base, &[&rain_url]), stacked);
        }
    }
}

fn typing(s: &mut State, text: &str) {
    s.chat.main.composer.replace_text(text);
    s.chat.main.composer.focused = true;
}

/// The picker open with a search, an emote under the pointer.
pub fn picker(s: &mut State) {
    emotes(s);
    typing(s, "that was clean ");
    emotes::toggle_picker(s, super::ChatView::Main, "1001");
    if let Some(picker) = &mut s.chat.emotes.picker {
        picker.search.replace_text("a");
    }
    emotes::hover_for_scene(s, "7TV:widepeepoHappy");
}

/// Typing `:ha`: the emotes it matches, with their art.
pub fn complete(s: &mut State) {
    emotes(s);
    typing(s, "gg :ha");
}

/// Typing `@`: the channel's recent chatters.
pub fn mention(s: &mut State) {
    emotes(s);
    typing(s, "thanks @");
}
