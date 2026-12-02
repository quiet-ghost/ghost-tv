# Twitch plan

How Twitch fits into ghost-tv, and what streamlink-twitch-gui does that's worth taking. Twitch
v1 (live only) was built on 2026-11-29; [Status](#status-v1-built-2026-11-29) says what and
how it was checked. The research and plan below it were written on 2026-11-28, against
streamlink-twitch-gui `master` ([`35859bf`][stg]), Streamlink `master` ([`fb90fa3`][sl]) and the
installed Streamlink 8.6.2 (`/usr/bin/streamlink`, Arch `extra`).

[stg]: https://github.com/streamlink/streamlink-twitch-gui/tree/35859bf38dc3b35504b13a0128dda664e17845d1
[sl]: https://github.com/streamlink/streamlink/tree/fb90fa321f1d285001b3a4564ff82f45d4f2ead9

## Status (v1, built 2026-11-29)

### Decisions

| Question | Owner's answer |
| --- | --- |
| Twitch app type | **Public** (no secret). Every Twitch page needs sign-in (device code). ghost-tv's own app's client id is built in (DEV-679, DEV-822); `TWITCH_CLIENT_ID` overrides it for development. |
| Entitlements | Sign-in should carry the account's perks (Turbo, subs) into playback. See [Sign-in and entitlements](#sign-in-and-entitlements). |
| Modes | Two modes, YouTube and Twitch, switched at the top of the guide. Search, the guide and feeds are per mode. Twitch opens on Following. |
| Pop-out / PiP | Not in v1. It's the next UX item: see [Pop-out](#pop-out--pip-next). |
| Chat | A "Chat" button that runs `chatterino -c <login>`, shown only when Chatterino is installed. |
| Scope | Live only: no VODs or clips. |
| Streamlink flags | The flags of the owner's working streamlink-twitch-gui (below). |

### What was built

- **Playback** (`apps/desktop/src/twitch/relay.rs`). `streamlink --stdout` writes into a pipe the app
  creates, and libmpv (in-process) reads its other end as `fdclose://N` (`Playback::play_pipe`).
  With mpv in its own window (the fallback), mpv reads the pipe as stdin `-`. The flags are the
  owner's streamlink-twitch-gui ones:
  ```
  --twitch-supported-codecs=h264,h265,av1 --twitch-low-latency --webbrowser true
  --webbrowser-headless true --hls-live-edge 2 --stream-segment-threads 8 --retry-open 1
  --retry-streams 1   [--webbrowser-executable <the sign-in browser>] [--stream-sorting-excludes >{cap}p60]
  --config <private run file> --loglevel info --logformat "[{name}][{levelname}] {message}"
  --stdout -- twitch.tv/<login> best
  ```
  - `--twitch-disable-ads` is left out on purpose. Since Streamlink 7.5.0 ads are always filtered,
    the flag only prints "has been disabled and will be removed in the future" (seen in every
    run), and once it's removed, a command line that still has it fails.
  - `--webbrowser true --webbrowser-headless true` lets Streamlink compute a Twitch
    client-integrity token in a headless Chromium when Twitch asks for one. Without it, those
    channels don't open. ghost-tv passes the same browser it uses for sign-in.
  - mpv gets each file with `cache=yes,force-seekable=yes,hr-seek=yes,hr-seek-framedrop=yes`,
    the same as STG's mpv arguments, so pausing and ←/j seek within what's been received.
- **Streamlink's log drives the page.** The app reads stderr:
  - "Available streams" fills the quality menu.
  - "Opening stream" says which stream is playing.
  - "Waiting for streams…" shows "<login> isn't live right now. Waiting for the stream to start…"
    (`--retry-streams 1` keeps asking).
  - "Waiting for pre-roll ads…" shows the pre-roll notice.
  - "Detected advertisement break of N seconds" and "Filtering out segments…" show
    "Ad break · about N s…", counting down, until "Resuming stream output".
  - Errors are shown in Streamlink's own words. Unknown lines are ignored.
- **Lifecycle.** Leaving or switching a stream drops its `Relay`, which SIGTERMs Streamlink at
  once (it then exits through its own cleanup and closes any headless browser), SIGKILLs it
  after 3 s, and reaps it on a thread. Streamlink also gets `PR_SET_PDEATHSIG` (SIGKILL), so a
  crashed or killed ghost-tv takes it along. It was SIGTERM at first, but Streamlink catches
  SIGTERM and one was found hung in its shutdown for over an hour after its ghost-tv was gone.
  A SIGKILLed Streamlink can't close a headless browser it has open; it only opens one briefly
  at the start of a run for Twitch's client-integrity token. Without that, a Streamlink waiting for an offline
  channel never writes, never gets EPIPE, and lives on (found in testing and fixed). A stream
  that stops after playing restarts up to 3 times, 2 s apart. "Go to live" and a quality change
  start Streamlink again.
- **Quality.** The existing quality menu works for Twitch: it lists the heights Streamlink
  offers, and a choice restarts Streamlink with `best` capped by `--stream-sorting-excludes
  >{h}p60`. Auto caps by the player's size.
- **Opening a channel.** A `twitch.tv/<login>` link in search works in either mode. In Twitch
  mode, a bare channel name works too.
- **Modes** (`apps/desktop/src/platform.rs`, `apps/desktop/src/ui/twitch.rs`).
  - `Settings::mode` is saved with the other settings.
  - `Video::platform` (`YouTube` | `TwitchLive { login }`) says how a card plays. The worker's
    videos and old `queue.json` files read as YouTube, so YouTube's path is unchanged.
  - Pages switch the mode as they open (Back across modes works).
- **Sign-in and Following** (`apps/desktop/src/twitch/{auth,helix}.rs`).
  - Device-code sign-in with scope `user:read:follows`. The account is a pure state machine
    under test: code, polling, `slow_down`, expiry, validation, refresh, revocation.
  - Tokens go in the keyring entry `ghost-tv.twitch-session`. `vault.rs` now takes a slot.
  - Tokens are validated on launch and hourly, as Twitch requires. Helix `streams/followed`
    feeds the grid's cards: a 960×540 preview, title, "45.2K viewers · Category", and a LIVE badge.
  - Card keys carry a 10-minute window, so the previews in the thumbnail cache stay fresh.
    `static-cdn.jtvnw.net` was added to the thumbnail hosts.
- **`scripts/dev`** loads only `TWITCH_*` lines from `.env`. They're read as plain `KEY=value`
  (never run as shell), are never printed, and the environment wins.

### How it was checked

- `cargo build` and `cargo clippy --all-targets`: no warnings. `cargo test -p ghost-tv`: 86 pass.
  New tests cover:
  - argument building
  - every log line
  - stream heights
  - the live state machine (ad break, pre-roll, offline, restart)
  - channel links and names
  - card keys
  - Helix and OAuth responses
  - the device-flow state machine
  - the mode switch
  - Twitch links in search
  - the Following and code pages
- `GHOST_TV_SMOKE=twitch.tv/xqc` (YouTube worker off, so no YouTube traffic):
  - first frame 1.8 s after the click, 1080p60 at 60 fps
  - the GPU-only frame path with NVDEC, AAC audio
  - nothing left running after quitting
- `summit1g` offered 1440p60 (enhanced broadcasting, HEVC/AV1) and played it on NVDEC.
  `GHOST_TV_SMOKE_QUALITY=720` switched to 720p60 and was playing 1280×720 again within ~2 s.
- Sign-in, live: restored tokens from the keyring checked out (the owner's account), and
  Following listed the 7 live followed channels with their previews.
- `--scene twitch` and `--scene twitch-code` render the Following grid and the code page
  headless.

### Ad skipping, observed

I ran the owner's exact streamlink-twitch-gui command (with `--twitch-disable-ads`), at
`--loglevel info`, against the big channels that were live, with stdout thrown away:

| Run | Channels | With the owner's `config.twitch` | With `--no-config` | Stream time |
| --- | --- | --- | --- | --- |
| 1 (10 min) | xqc, hasanabi; summit1g | 2 | 1 | 30 min |
| 2 (40 min) | xqc, summit1g; summit1g, moistcr1tikal (ended at 24 min) | 2 | 2 | 144 min |

- **About 2 h 54 min of stream time, and not one ad line in any log.** No "Detected advertisement
  break", "Filtering out segments and pausing stream output" or "Waiting for pre-roll ads". That
  includes the runs with `--no-config`, which don't use the owner's account header.
- Every run logged `[plugins.twitch][info] Will skip ad segments`, so filtering is always armed.
- So in this window Twitch put no ads into these streams for this client, signed in or not, and
  the filter never had to act. The owner's "never see ads" matches, but this test didn't exercise
  the filter itself.
- What we have: Streamlink's own implementation (`TwitchHLSStreamWriter.should_filter_segment`,
  [twitch.py#L266-L271][tw-writer]), and ghost-tv's tests that each ad log line becomes the
  right notice.
- To see an actual break: leave `GHOST_TV_STREAMLINK_LOG=1` on while watching. A break shows
  the notice and the log lines above.

A typical run's log (xqc, run 2):

```
00:22:14 [cli][info] Found matching plugin twitch for URL twitch.tv/xqc
00:22:14 [streamlinkdeprecation][warning] The --twitch-disable-ads plugin argument has been disabled and will be removed in the future
00:22:15 [cli][info] Available streams: audio_only, 160p30 (worst), 360p30, 480p30, 720p60, 1080p60 (best)
00:22:15 [cli][info] Opening stream: 1080p60 (hls)
00:22:15 [plugins.twitch][info] Will skip ad segments
00:22:15 [plugins.twitch][info] Low latency streaming (HLS live edge: 2)
01:02:14 [cli][info] Stream ended
Interrupted! Exiting...
```

### Sign-in and entitlements

- **Two tokens are needed; one person-facing sign-in can give both (next slice).**
  - The device-flow token (our client id) is what Helix accepts for the catalog.
  - Twitch's playback-token endpoint (GQL, used inside Streamlink) only honours the
    **twitch.tv web** `auth-token` cookie: Streamlink's docs say third-party authentication "could
    not be sent while acquiring streaming access tokens… Only authentication data generated by
    Twitch's website was accepted" ([twitch.rst][twdoc-auth]).
  - So Turbo or a sub removing ads needs the web token, passed as
    `twitch-api-header=Authorization=OAuth <token>`.
- **Today:** ghost-tv's runs pass `--config <private file>` but not `--no-config`.
  - Streamlink then skips the user's general config, but still loads their **Twitch plugin
    config** (`~/.config/streamlink/config.twitch`, [`main.py` `setup_config_args`][slcfg]).
  - The owner's file already has a `twitch-api-header` line, so the account header they use with
    STG applies to ghost-tv's playback too.
  - That's why this respects the user's config rather than running `--no-config`: with
    `--no-config`, Streamlink 8.6 ignores `--config` too. That would remove the only way to hand
    it a secret without putting it on the command line, and drop the header the owner already
    relies on.
  - ghost-tv's own flags come later on the command line, so they win over the config.
- **Next slice: capture the web token at sign-in.**
  - Open the activation URL in the throwaway browser profile `signin.rs` already makes for YouTube.
  - The person signs in to twitch.tv there (needed anyway to authorize the device), then presses
    Activate.
  - The app gets the device-flow tokens by polling, as now, and reads that profile's `auth-token`
    cookie for twitch.tv, as `sidecars/youtube-worker/src/browser-session.ts` does for youtube.com.
  - The web token goes to a second keyring entry and into each run's 0600 `--config` file
    (`Relay::spawn`'s `config_lines` is already there for it), never onto argv.
  - One browser window, one sign-in, both tokens.
  - It needs the worker to read twitch.tv cookies. The worker is being edited for search
    suggestions right now, so this waits.

[slcfg]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink_cli/main.py#L794-L834

### Pop-out / PiP (next)

The owner wants to keep watching while searching. I recommend an **in-app mini-player** first,
with "Pop out to mpv" as an extra:

- **In-app mini-player.**
  - Separate "now playing" from the route: the playing video and its `Start` (with a Twitch
    `Relay`) live outside `Route::Watch`, so leaving the watch page no longer stops playback.
  - Browse pages draw the same `NativeSurface` in a ~400×225 box pinned bottom-right. It has
    play/pause, close, and click to go back to the watch page.
  - One mpv and the GPU-only frame path stay as they are; nothing new to install.
  - The work is mostly in `app.rs` (`leave_watch` no longer stops) and a small `ui/mini.rs`.
- **Pop out to mpv (a separate OS window).**
  - Twitch: restart the stream with mpv's own window (`play_pipe` already has the external path).
    YouTube: hand mpv its resolved URLs.
  - A tiling window manager can float and pin it. It's cheap, but it leaves the app's controls and quality menu
    behind.
- **A second Rune window holding the player** isn't worth it before Rune supports several
  windows with a shared native surface.

### Browse, Streams, Channels, search and channel pages (built 2026-11-29)

The owner asked for more than Following: browse by game, streams, channels, as streamlink-twitch-gui
and twitch.tv have them. The guide's Twitch entries are now Following, Browse, Streams and
Channels (`ui::twitch::nav`, the one list the open guide and the rail both draw; icons `BROWSE`,
`BROADCAST`, `CHANNELS` in `ui/icons.rs`). Each is a `Source` (`TwitchBrowse`,
`TwitchCategory { id, name, language }`, `TwitchStreams { language }`, `TwitchChannels`,
`TwitchSearch(q)`, `TwitchChannel { login }`), so the back stack, Refresh, paging and the palette
work as for every other page.

| Page | Helix | Notes |
| --- | --- | --- |
| Browse | `games/top?first=60&after=` | Box art from the `{width}x{height}` template at the drawn size (3:4). **No viewer counts:** `games/top` has none, and summing a `streams?game_id=` page per category would be 60 more calls a page, so they're left out (STG leaves them out too). |
| Category | `streams?game_id=&language=&first=40&after=` | Helix already sorts by viewers. Language chips: All, the locale's language (`LC_ALL`/`LC_MESSAGES`/`LANG`), then en es pt de fr ru ja ko. A chip replaces the page (no Back step) and is kept for the next category and Streams this session. |
| Streams | `streams?language=&first=40&after=` | The same cards as Following. |
| Channels | `channels/followed?user_id=&first=100&after=` + one `streams?user_id=…` (≤100 ids) per page | Every followed channel, offline too. Live first (most viewers), then Twitch's order (newest follow first). Avatars from `users` in batches of 100 (`avatars.rs`). |
| Search | `search/channels?query=&first=40&after=` + `search/categories?query=&first=24` (first page only) | Sections "Channels" (live first) and "Categories". `search/channels` gives the profile image (no `users` call) but no viewer count. Its cursor is followed until a page comes back empty. The search field's suggestions in Twitch mode ask the same with 5 channels and 3 categories, after the usual 150 ms rest, cached per query. |
| Channel page | `users?login=`, `streams?user_id=`, `channels?broadcaster_id=`, `channels/followers?broadcaster_id=&first=1` (`total`), `channels/followed?user_id=&broadcaster_id=`, `subscriptions/user?broadcaster_id=&user_id=` | One call on the API thread runs these in a row. Only `users` must succeed: the rest fail soft (an expired token still fails the page, so it refreshes). |

- **Banners:** Helix has no profile banner. The page shows `offline_image_url` (1920×1080,
  often empty) as a 6.2:1 banner when there is one, and nothing otherwise.
- **Follow and Subscribe are read-only.** "Following" (with the date in the data) comes from
  `channels/followed?broadcaster_id=`. "Subscribed · Tier 1" (or "· gift") comes from
  `subscriptions/user`: 200 means subscribed, 404 means not. The buttons open
  `twitch.tv/<login>` and `twitch.tv/subs/<login>`, because Helix has no follow, unfollow,
  subscribe or gift endpoint.
- **Scope added:** `user:read:subscriptions` (`helix::SCOPES`). Tokens from earlier sign-ins
  don't have it: `/validate`'s `scopes` are kept on `auth::User`, the subscription isn't asked,
  and the button reads "Subscribe" until the owner signs in to Twitch again. The owner's current
  token has only `user:read:follows`, so the owner needs to reconnect.
- **Search in Twitch mode.** Signed in, the top field searches Twitch. A twitch.tv link still
  plays the channel. Signed out (or without a client id), a bare name still plays the channel,
  as before.
- **Channel pages** open from a card's avatar or name, the watch page's channel row, Channels,
  search results and suggestions. An offline channel shows its last title and category, and
  "Wait for the stream" (Streamlink's `--retry-streams` waits for it to start).
- **Palette:** Following, Browse categories, Live streams, Channels you follow, and "Open on
  twitch.tv" on a channel page or Twitch stream. Its last row reads "Search Twitch for …".
- **Code:** `twitch/helix.rs`. Each Helix GET is a `Get` (path and query, no token). `run`
  composes the multi-GET pages over a `fetch` closure, so tests run them on canned answers.
  `list` reads any `data`/`pagination`/`total` answer. Then `twitch/mod.rs` (`Listing`, `Page`,
  `Matches`, languages), `feed.rs` (`receive_twitch`, `same_page`, `language`),
  `ui/twitch_pages.rs` (Browse, Channels and search as virtual rows, and the headers) and
  `suggest.rs` (Twitch matches).

Checked:

- `cargo build`: no warnings. `cargo clippy --all-targets`: nothing new in these files.
- `cargo test -p ghost-tv`: the new tests pass. They cover Helix parsing for `games/top`,
  `streams`, `channels/followed` (with the live batch), `search/channels` and
  `search/categories`, a channel page (users, followers total, stream, follow, subscription
  200/404/no scope, a missing channel, soft failures), list status handling, paging and dedupe,
  `same_page`, the language chips and locale, calls per page and sign-in state, the guide
  entries, scenes for every page, opening from cards, chips and the category link with Back,
  search submit, the watch page's channel row, the palette and Twitch suggestions.
- Headless scenes: `twitch-browse`, `twitch-category`, `twitch-streams`, `twitch-channels`,
  `twitch-search`, `twitch-suggest`, `twitch-channel`, `twitch-channel-offline`.
- Live, with the saved session and a throwaway test, since removed:
  - `games/top`: 60 categories and a cursor.
  - Just Chatting in English: 38 streams and a cursor.
  - Top streams: 40, and page 2 is 40.
  - Followed channels: 91, 10 of them live, in one page.
  - `search/channels?query=summit`: 10 channels, all with images, plus 5 categories.
  - summit1g's page: 6.4M followers, offline, last title and category, Following since 2015,
    an offline image.
  - TwitchDev: not followed. The subscription is unknown, because the token lacks the scope.
  - A missing login reads "There's no Twitch channel called …".

### Next round (asked for by the owner; on hold)

On hold until an architecture plan reconciles this with the owner's other Rune app, which already
has Twitch auth (twurple), Helix, EventSub and native chat, so nothing gets built twice.

- **Avatars:** Helix `users?id=…` (up to 100 ids a call), `profile_image_url`, cached like
  thumbnails. Shown on stream cards, Following and channel pages.
- **Browse:** `games/top` (box art `{width}x{height}`) → a category page from
  `streams?game_id=…`, paginated.
- **Channel pages:**
  - From Helix: `users` (display name, description, avatar, `offline_image_url`),
    `channels/followers?broadcaster_id=` (`total`, the follower count), `streams?user_login=`
    (live now) and `channels` (title, category).
  - Not from Helix: banners (Helix has no profile banner; the offline image is the nearest) and
    channel **panels** (no Helix endpoint at all).
- **Follow / subscribe / gift.** Twitch's [API reference](https://dev.twitch.tv/docs/api/reference/),
  checked 2026-11-29:
  - Following can only be *read*: Get Followed Channels (with a `broadcaster_id` filter it checks
    one channel) and Get Channel Followers.
  - Subscriptions are read-only too: Check User Subscription (`user:read:subscriptions`) and the
    broadcaster's own list.
  - There's no follow, unfollow, subscribe or gift endpoint.
  - The honest version: read-only "Following" and "Subscribed" states, with Follow, Subscribe
    and Gift buttons that open the channel's twitch.tv page (`/subs/<login>` for subscribing and
    gifting) in the browser.
  - The only in-app follow is Twitch's private GQL follow mutation with the web `auth-token`. It's
    outside the developer agreement, and Twitch can break it or act on accounts that use it. Not
    done without the owner's OK.
- **The account row:** the Twitch sign-in state plugs into the account menu another change is
  adding (`ui/account.rs`), replacing v1's top-bar button.

### Left for later

- The web-token capture (above).
- Channel pages' VODs and clips tabs (live only so far), teams, and panels (Helix has none).
- A settings section for the Streamlink flags (low latency, codecs, live edge). v1 uses the
  owner's flags as constants.
- Go-live notifications, embedded chat, VODs and clips, Kick.

## Summary

- **Playback:** run the system `streamlink` as a relay, the way yt-dlp is run now:
  `streamlink -O twitch.tv/<login> best`, with its stdout on a pipe the app creates. libmpv runs
  in our process, so it reads the pipe's read end directly as `fdclose://<fd>`. You get
  Streamlink's ad filtering (always on since 7.5.0) and its low-latency prefetching. No ports, no
  Python in the app. Handing mpv the URL from `--stream-url` would skip both features, so it's
  only for VODs, where seeking matters and live ad filtering doesn't apply.
- **Catalog:** use the official **Helix** API, called from Rust (`ureq` is already a
  dependency). Use Twitch's GQL only through Streamlink's own playback-token requests, never for
  browsing.
- **Auth:** sign in to Twitch with the **Device Code flow**: show a code, open
  `twitch.tv/activate`, poll. There's no redirect server. Keep the tokens in the keyring the way
  `vault.rs` keeps the YouTube session.
  - The owner's client **secret** is only needed to browse while signed out (an app access token
    from the client-credentials flow). That's fine for personal builds. Never ship it in a binary.
  - A **Public** client needs no secret, but then every Twitch page requires sign-in.
    streamlink-twitch-gui has required sign-in since 2.0.0.
- **First slice:** paste `twitch.tv/<login>` into the search box. It plays in the embedded player
  with ads filtered, low latency, and a notice during ad breaks. Then add quality and settings,
  sign-in and Following, Browse and search, VODs, then chat and notifications.

## What streamlink-twitch-gui does

It's an NW.js/Ember app (last release v2.5.3, 2024-11-04). It shows the Helix catalog and
launches `streamlink` with an external player. It builds the command line from one table,
[`parameters.js#L20-L107`][params], and gets the defaults from
[`settings/streaming/fragment.js#L29-L39`][defaults].

[params]: https://github.com/streamlink/streamlink-twitch-gui/blob/35859bf38dc3b35504b13a0128dda664e17845d1/src/app/services/streaming/provider/parameters.js#L20-L107
[defaults]: https://github.com/streamlink/streamlink-twitch-gui/blob/35859bf38dc3b35504b13a0128dda664e17845d1/src/app/data/models/settings/streaming/fragment.js#L29-L39
[tw]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink/plugins/twitch.py
[argp]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink_cli/argparser.py
[twdoc]: https://streamlink.github.io/cli/plugins/twitch.html

### Flags

| Flag | What it does | STG | ghost-tv default |
| --- | --- | --- | --- |
| `--twitch-disable-ads` | **No-op since Streamlink 7.5.0.** The plugin always filters ad segments ([changelog][cl754]; the argument is hidden at [`twitch.py#L763-L767`][tw-dep]). STG no longer passes it. | not passed | don't pass it (it only prints a deprecation warning) |
| `--twitch-disable-hosting`, `--twitch-disable-reruns` | Removed in Streamlink 5.0.0 and 6.5.0 ([`#L768-L777`][tw-dep]). | — | — |
| `--twitch-low-latency` | Prefetches `EXT-X-TWITCH-PREFETCH` segments and caps `--hls-live-edge` at 2. Also sets `--hls-segment-stream-data` ([`#L778-L794`][tw-ll], [`#L274-L290`][tw-reader]). The broadcaster has to enable low latency. Streams without it can buffer. | off ([`#L25-L28`][params]) | **on**, with mpv's probing and buffering cut for pipes (measure it) |
| `--hls-live-edge N` | How many segments behind the live edge to start. Default 3 ([argparser][argp-edge]). | 3, Advanced | 3, Advanced (low latency lowers it to 2) |
| `--stream-segment-threads N` | Parallel segment downloads, 1–10. | 1, Advanced | not passed (1) |
| `--retry-open N` | Tries to open the stream N times. | 1 | 2 |
| `--retry-streams S` | Re-fetches the stream list every S s until the channel is live. | 1 | not passed. Helix already says whether the channel is live, so an offline channel should fail fast. A "wait for live" button can add it later. |
| `--stream-sorting-excludes` | Caps `best`, e.g. `>720p30`. STG has quality presets ([`-qualities.js#L16-L51`][qual]). | per preset | from `Quality::cap`: `best` with `>{cap}p60`. Audio only is `audio_only`. |
| `--twitch-supported-codecs` | Asks for HEVC/AV1 "enhanced broadcasting" renditions (up to 1440p). Default `h264` ([`#L795-L815`][tw-codec], added in 8.0.0). | not exposed | `h264,h265,av1` (mpv decodes these in hardware here). Setting: "Higher quality (HEVC/AV1)". |
| `--twitch-auth-token` / `--twitch-api-header` | Sends a **twitch.tv web** `auth-token`, so Turbo or a sub removes ads at the source. Helix tokens don't work for this ([docs][twdoc-auth], [`#L816-L838`][tw-auth]). | removed in v1.x | optional (slice 7). Kept in the keyring and passed through a 0600 config file, never on argv. |
| `--twitch-access-token-param` | Changes the access-token request (e.g. `playerType`). Community workarounds for ads use it. | custom params | not passed. Possible Advanced "extra args" later. |
| `--webbrowser*` | Streamlink opens Chromium to compute a client-integrity token when Twitch asks for one ([docs][twdoc-ci]). | on, headless ([`fragment.js#L29-L31`][defaults]) | pass the browser `signin.rs` already finds, with `--webbrowser-headless` |
| `--player-passthrough hls` | Gives the player the HLS URL. **No ad filtering, no prefetch.** | option | never for live |
| `--player-fifo` / `--player-continuous-http` / stdin | How the stream reaches the player. STG's default is stdin. | stdin | stdout pipe → `fdclose://` (see below) |

[cl754]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/CHANGELOG.md#L240-L254
[tw-dep]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink/plugins/twitch.py#L763-L777
[tw-ll]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink/plugins/twitch.py#L778-L794
[tw-reader]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink/plugins/twitch.py#L274-L290
[tw-codec]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink/plugins/twitch.py#L795-L815
[tw-auth]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink/plugins/twitch.py#L816-L858
[argp-edge]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink_cli/argparser.py#L1116-L1134
[qual]: https://github.com/streamlink/streamlink-twitch-gui/blob/35859bf38dc3b35504b13a0128dda664e17845d1/src/app/data/models/stream/-qualities.js#L16-L51
[twdoc-auth]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/docs/cli/plugins/twitch.rst#L4-L31
[twdoc-ci]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/docs/cli/plugins/twitch.rst#L133-L149

### Features worth taking

- **Followed live channels and notifications.** STG polls Helix `streams/followed` every 60 s
  and backs off to 120 s after errors ([`notification.json#L10-L14`][notif]). Then it shows a
  desktop notification.
- **Browsing:** top games (`helix/games/top`) → a game's streams, top streams, search for
  channels and categories, channel pages, teams ([Helix models][models]).
- **Chat:** STG only opens chat elsewhere: the browser popout
  `twitch.tv/popout/{login}/chat`, a Chromium app window, Chatterino or Chatty
  ([`twitch.json#L4-L8`][twjson], [`chat.json`][chatjson]). It has no embedded chat.
- **Per-channel settings:** quality, low latency and chat app, per channel.
- **Not in STG:** VODs and clips, and Featured since 2.0.0. It shows no stream
  resolution or game viewer counts because Helix doesn't return them
  ([changelog v2.0.0][stg200]).
- **Login:** STG uses the implicit grant with its own client id and a server on
  `localhost:65432` ([`twitch.json#L13-L30`][twjson]). Twitch now recommends PKCE or the Device
  Code flow for apps that can't keep a secret ([Twitch OAuth docs][oauth]).

[notif]: https://github.com/streamlink/streamlink-twitch-gui/blob/35859bf38dc3b35504b13a0128dda664e17845d1/src/config/notification.json#L10-L14
[models]: https://github.com/streamlink/streamlink-twitch-gui/tree/35859bf38dc3b35504b13a0128dda664e17845d1/src/app/data/models/twitch
[twjson]: https://github.com/streamlink/streamlink-twitch-gui/blob/35859bf38dc3b35504b13a0128dda664e17845d1/src/config/twitch.json
[chatjson]: https://github.com/streamlink/streamlink-twitch-gui/blob/35859bf38dc3b35504b13a0128dda664e17845d1/src/config/chat.json
[stg200]: https://github.com/streamlink/streamlink-twitch-gui/blob/35859bf38dc3b35504b13a0128dda664e17845d1/CHANGELOG.md#L134-L159
[oauth]: https://dev.twitch.tv/docs/authentication/getting-tokens-oauth/

## Playback handoff

### How ad filtering works

Twitch stitches ads into the live HLS playlist. Streamlink marks ad segments using the
`EXT-X-DATERANGE` ad classes and segment titles ([`twitch.py#L135-L198`][tw-parse]). Its writer
drops them ([`#L266-L271`][tw-writer]) and **pauses the output** until real content comes back
([`hls.py#L258-L293`][hls-pause]). The pause also stops the read timeout from firing.

The viewer sees the picture freeze and then a buffering state for the length of the break. Then
the stream resumes after a discontinuity ([docs][twdoc-ads]). Pre-rolls mean the first frame
waits for them to end ("Waiting for pre-roll ads to finish, be patient").

Streamlink logs this, and the app can read it from stderr and show a notice ("Ad break, about
30 s"):

- `Detected advertisement break of N seconds`
- `Filtering out segments and pausing stream output`
- `Resuming stream output`
- `Available streams: …`
- `Opening stream: 1080p60 (hls)`

These lines come from [`twitch.py#L229-L262`][tw-log] and the CLI's `main.py`.

[tw-parse]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink/plugins/twitch.py#L135-L198
[tw-writer]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink/plugins/twitch.py#L266-L271
[tw-log]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink/plugins/twitch.py#L229-L262
[hls-pause]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink/stream/hls/hls.py#L258-L293
[twdoc-ads]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/docs/cli/plugins/twitch.rst#L57-L91

### Options

| | (a) `--stream-url` / `--json` → mpv plays the URL | (b1) `-O` → pipe → `fdclose://N` | (b2) `--player-external-http` → mpv plays `http://127.0.0.1:port/` |
| --- | --- | --- | --- |
| Ads | **Not filtered.** FFmpeg's HLS demuxer plays the ad segments and the discontinuities. | filtered | filtered |
| Low latency | no. FFmpeg ignores the prefetch tags. | yes | yes |
| Latency | ~live edge + mpv cache | lowest (no extra hop) | about the same as b1, plus a loopback HTTP hop |
| CPU | none extra | one Python process relaying ~6–8 Mb/s (expect a few % of a core; measure) | the same as b1 |
| Seeking and DVR | Twitch's live playlist holds seconds, so there's little DVR either way. **VODs: full seeking.** | none (a non-seekable stream) | none |
| Quality switch | new URL, instant | respawn Streamlink (~2–3 s) | respawn, or a new request |
| Reconnect | mpv/FFmpeg reconnect | the pipe hits EOF when Streamlink exits. The app respawns it. | continuous mode re-opens on each request |
| Exposure | none | none: an anonymous pipe, CLOEXEC except in the child | a TCP port. It binds **all interfaces** unless `--player-external-http-interface 127.0.0.1` ([argparser][argp-http]). Any local user can read it. The port has to be parsed from logs. |

[argp-http]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink_cli/argparser.py#L646-L700

**Recommendation:**

- **Live: (b1).** Create the pipe with `std::io::pipe()` (std ≥ 1.87, no new dependency). The
  child gets the writer as stdout. The parent gives the reader to libmpv with
  `into_raw_fd()` → `loadfile fdclose://N`, so mpv closes it ([mpv manual: `fd://`,
  `fdclose://`][mpv-fd]). A reader thread parses stderr into events. Leaving the watch page kills
  the child.
- **VODs: (a).** Get the variant URLs from `streamlink --json`, then play them the way YouTube
  plays (seek, resume, quality switch).
- **External-mpv fallback** (when the embedded renderer fails): run `streamlink --player mpv` with
  the same flags. Streamlink then launches mpv itself.

[mpv-fd]: https://mpv.io/manual/stable/#protocols

## Catalog and auth

| | Helix ([reference](https://dev.twitch.tv/docs/api/reference/)) | GQL with the web client id (`kimne78…`, [`twitch.py#L348`][tw-cid]) |
| --- | --- | --- |
| Status | documented, versioned, rate-limited per token | undocumented. Persisted-query hashes change without notice (Streamlink had to fix them again in 8.x, [#6720/#6721][cl-gql]). |
| Auth | a token is needed for everything: an app token (needs the secret) or a user token | anonymous works |
| Data | streams, followed streams, top games, search for channels and categories, users, videos (VODs), clips. No resolution or fps. | everything the website shows |
| ToS | what Twitch's developer agreement covers | outside it. Playback uses it anyway, inside Streamlink. That's the cost of any third-party Twitch player. |

[tw-cid]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink/plugins/twitch.py#L347-L366
[cl-gql]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/CHANGELOG.md#L213

**Recommendation:** Helix for everything in the catalog.

- **Sign-in:** the Device Code flow. `POST id.twitch.tv/oauth2/device` with scope
  `user:read:follows` (add chat scopes later). Open `verification_uri` with `xdg-open`, show
  `user_code`, and poll `oauth2/token` at `interval` ([docs][oauth]).
  - Public clients get one-time refresh tokens. A refresh token expires after 30 days unused, and
    access tokens after about 4 h.
  - Twitch requires apps to call `/validate`: on start, and hourly after that.
- **Do we need the owner's client id and secret?**
  - The **client id**, yes. It goes on every Helix call. It isn't secret, but keep it out of git
    anyway: read `TWITCH_CLIENT_ID` from the environment.
  - The **client secret** only for an *app access token* (client credentials). That allows
    Top/Browse/Search/Channel pages without signing in, and Kick would work the same way.
  - Twitch only allows client credentials for **Confidential** clients. A Public client can only
    use the Device Code flow or PKCE, with no secret ([docs][oauth]).
  - So: in personal builds, read `TWITCH_CLIENT_SECRET` from the environment when it's set, and
    browse signed out. In a distributed build, use a Public client id and require sign-in.
- **Storing them:**
  - `.env` is already gitignored (`.gitignore`: `.env`, `.env.*`). Today it holds only
    `YOUTUBE_*` names, and nothing reads it: `scripts/dev` doesn't load it.
  - Add `TWITCH_CLIENT_ID=` and `TWITCH_CLIENT_SECRET=` to it. Have `scripts/dev` export it
    when present (`set -a; . ./.env; set +a`).
  - The app reads both once at startup and never logs, shows or writes them to `settings.json`.
  - User tokens (access, refresh, expiry, login) go in the keyring as service
    `ghost-tv.twitch-session`. Make `vault.rs` take a service name instead of a constant.
  - The optional web `auth-token`, which removes ads for Turbo or subs, goes under a separate
    service `ghost-tv.twitch-web-token`. It grants full account access, so the UI says that.
  - It's captured the same way as the YouTube session: the throwaway browser profile in
    `signin.rs` / `browser-session.ts`, reading `twitch.tv` cookies.
  - It reaches Streamlink through a 0600 `--config` file in `$XDG_RUNTIME_DIR`, deleted when the
    process exits, like `CookieFile` in `resolve.rs`. Passing `--config` stops Streamlink from
    loading the user's main config, though `config.twitch` still loads.
    [`--args-from-stdin`][argp-stdin] replaces the file once a release ships it. It's on `master`
    but not in 8.6.2/8.6.3.

[argp-stdin]: https://github.com/streamlink/streamlink/blob/fb90fa321f1d285001b3a4564ff82f45d4f2ead9/src/streamlink_cli/argparser.py#L286-L302

## Architecture

Keep mpv, the grid, `Feed`/`Paging` and the watch page. What changes is identity (which platform
an item is from), where catalog data comes from, and how a stream gets to mpv.

```
apps/desktop/src/
  platform.rs        Platform { YouTube, Twitch }; MediaId (below)
  twitch/
    mod.rs           Client: one thread, request ids → Reply, the same contract as worker.rs
    helix.rs         typed requests/replies: streams, followed, games/top, search, users, videos
    auth.rs          Device Code flow, refresh, hourly validate; app token when a secret is set
    relay.rs         streamlink child + pipe + stderr reader → RelayEvent; args built by a pure fn
    types.rs         LiveStream, Category, Vod, TwitchUser (serde from Helix)
  vault.rs           Secret { service, account }: YouTube session, Twitch tokens
  resolve.rs         unchanged (yt-dlp); later `twitch::vod` resolves VODs via `streamlink --json`
  playback.rs        play(&Media, start): Media::Urls(Stream) | Media::Pipe(OwnedFd)
```

The types (sketch):

```rust
/// What a card or the watch page plays. Replaces the YouTube-only `Video::video_id: String`.
#[serde(tag = "platform")]  // queue.json: a bare `video_id` reads as YouTube (custom Deserialize)
pub enum MediaId { YouTube { id: String }, TwitchLive { login: String }, TwitchVod { id: String } }

pub enum Source {                       // feed.rs; YouTube variants unchanged
    Section(Section), Search(String), Channel { .. }, Playlist { .. },
    Twitch(TwitchSource),
}
pub enum TwitchSource {
    Following, TopLive, Categories, Category { id: String, name: String },
    Search(String), Channel { login: String, tab: TwitchTab /* Live | Videos */ },
}

pub enum RelayEvent {                   // parsed from streamlink's stderr
    Qualities(Vec<String>), Opened(String), PrerollWait, AdBreak { seconds: u32 },
    Paused, Resumed, NotLowLatency, Exited(Result<(), String>),
}

#[serde(default)]
pub struct TwitchSettings {             // settings.rs: Settings { twitch: TwitchSettings, .. }
    pub low_latency: bool,              // true
    pub codecs: Codecs,                 // H264Only | All (default All)
    pub live_edge: u8,                  // 3 (Advanced)
    pub retry_open: u8,                 // 2
    pub ad_free_token: bool,            // false: use the web auth-token when one is saved
}
```

The smallest refactor:

- **Ids:** rename `Video::video_id` → `Video::id: MediaId`. That touches about 80 places,
  mechanically: `app.rs` 33, `watch.rs` 13, `resolve.rs` 13, `grid.rs` 7, …
  - `Resolver` keeps `&str` keys. `App::start_for` matches on `MediaId`: YouTube → `Resolver`,
    TwitchLive → `relay::spawn`, TwitchVod → the VOD resolver.
- **Start:** `Start` gains `Relaying { relay, events }`. `Started` holds the relay so dropping it
  kills the child.
- **Account:** the YouTube `Account` stays as it is. Add `App::twitch: TwitchAccount { Restoring,
  SignedOut, Authorizing { user_code, uri, poll }, SignedIn { user, .. } }`.
- **UI:**
  - Sidebar: a "Twitch" group under YouTube's, with Following (live count), Browse and Top live.
  - Category cards: a new card kind, like the playlist cards.
  - Search: results come per platform, with chips "YouTube · Twitch" above them. Don't merge
    rankings.
  - A pasted `twitch.tv/<login>` or `twitch.tv/videos/<id>` opens directly.
- **Watch page (Twitch live):** viewers, uptime, category, the ad-break notice, and a Chat button
  (popout or Chatterino). The quality menu uses `RelayEvent::Qualities`.
- **Kick, later:** a third `Platform`.
  - Catalog: Kick's official public API ([docs.kick.com](https://docs.kick.com/)), OAuth 2.1:
    client credentials for an app token, PKCE for a user token. Its client secret is required.
  - Playback: the same relay, through Streamlink's `kick` plugin (`--kick-low-latency`). That
    plugin sometimes needs the browser for a JS challenge.
  - Nothing above is Twitch-only except `helix.rs`, `auth.rs` and the log parser.

## Phases

Each slice ships on its own. Tests go first where the logic is pure: argument building, log
parsing, URL parsing, settings migration.

1. **Tracer bullet: paste and play.** `twitch.tv/<login>` in search → watch page → relay → libmpv.
   No Helix yet; the title is the login.
   - Unit tests: `relay::args(&TwitchSettings, cap, login)`, log-line fixtures → `RelayEvent`,
     URL detection.
   - Accept:
     - It plays embedded, with `Opened(..)` logged.
     - Leaving the page leaves no `streamlink` process (`pgrep -x streamlink` is empty).
     - During an ad break the notice shows and playback resumes on its own.
     - An offline channel shows "<login> isn't live" (Streamlink's `No playable streams found`).
     - Without `streamlink`: "Install streamlink (pacman -S streamlink) to watch Twitch".
     - Streamlink older than 7.5: a warning that ads won't be filtered. Check with
       `streamlink --version` once at start.
     - Measure click → first frame, with and without low latency, and the latency against the
       twitch.tv web player.
2. **Quality and settings.** The quality menu comes from `Available streams` and switching
   respawns Streamlink. Add a Settings "Twitch" section (low latency, HEVC/AV1, Advanced: live
   edge, retry). Accept: an old `settings.json` still loads (serde default), and a switch plays
   again within ~3 s.
3. **Sign-in and Following.** Device Code sign-in, keyring tokens, refresh and hourly validate. A
   Following grid from `streams/followed` with thumbnails (`{width}x{height}` template).
   - Accept: sign-in survives a restart.
   - Revoking the app on twitch.tv signs the app out at the next validate.
   - No token appears in logs: grep the `GHOST_TV_MPV_LOG` output and stderr.
4. **Browse and search.** Top categories → a category's streams, Top live, channel and category
   search, and a channel page (live status, Videos tab from `videos?user_id=`). Signed out works
   only when a secret is configured. Otherwise show "Sign in to Twitch to browse".
5. **VODs.** `streamlink --json twitch.tv/videos/<id>` → variant URLs → mpv directly. Seeking and
   resume work as on YouTube. Accept: seeking works, and a `-l debug` Streamlink run on the same
   VOD logs no `Discarding segment` (so a direct URL isn't missing an ad filter).
6. **Chat and notifications.** The Chat button opens the popout in the browser, or Chatterino
   when installed (setting). Poll `streams/followed` every 60 s while signed in and send a
   desktop notification on go-live. Accept: one notification per go-live, none at launch for
   channels already live.
7. **Ad-free via account (optional).** Capture the web `auth-token` through the browser
   sign-in, keep it in the keyring and pass it through the 0600 config. Accept: with Turbo or a
   sub, no `Detected advertisement break` lines over a session.

Later: embedded read-only chat (IRC over WebSocket, anonymous `justinfan` login). It needs a
WebSocket dependency, so decide when it gets there. After that, emotes, then Kick.

## Risks

| Risk | Check |
| --- | --- |
| A Twitch change (GQL hashes, the integrity token) breaks Streamlink before Arch updates it | Show Streamlink's own `error:` line. Smoke test with `GHOST_TV_SMOKE=twitch:<login>`, the counterpart of the YouTube smoke test. |
| Streamlink launches Chromium for an integrity token, which is slow or shows a window | Pass `--webbrowser-executable` and `--webbrowser-headless`. Trigger it once by hand with `--twitch-force-client-integrity`. |
| libmpv reading a pipe: startup probing, `fdclose` ownership, how the cache behaves during a long ad pause, fMP4 timestamps after the discontinuity | Slice 1, manually on a channel that runs ads. Try `demuxer-lavf-probe-info=nostreams` and a short `demuxer-lavf-analyzeduration` per file, and watch `GHOST_TV_MPV_LOG=all=info`. |
| Pre-rolls delay the first frame by 15–30 s | Show the pre-roll notice. The real fix is slice 7. |
| Low latency buffers on streams that aren't low latency | Count stalls. On `NotLowLatency` and repeated stalls, respawn without it. Keep the setting. |
| Streamlink's log text isn't an API | Fixture tests for each line. Lines we don't recognise are ignored, and without them only the notices are missing: playback carries on. |
| Secrets leak: argv is readable by other users, the environment by the same user, plus logs | Never put a token on argv. Use a 0600 temp config. Never log request bodies. `Request::method()`-style diagnostics only. |
| The CPU cost of the Python relay | Measure in slice 1 with the README's method (whole-process CPU over 15 s). |
| Helix limits: rate limit, no resolution or fps | Read the `Ratelimit-Remaining` headers. Don't poll more than every 60 s. Quality comes from Streamlink, not Helix. |
| EventSub WebSocket limits for go-live alerts | Not planned. STG polls, and so will we. Check the cost limits only if polling turns out not to be enough. |

## Open questions for the owner

1. Is your Twitch app **Confidential** (it has a secret) or **Public**? Do you want to browse
   Twitch signed out? That needs the secret, so personal builds only. Or is sign-in-required fine,
   which allows a Public client and can be shipped?
2. Defaults: low latency **on** and HEVC/AV1 **on**? Both are tunable after slice 1's
   measurements.
3. Do you have Turbo or subs? That decides whether slice 7, ad-free via the web token, is worth
   doing.
4. Search: per-platform chips (proposed), or one merged list?
5. Chat: is a browser popout or Chatterino fine at first, with embedded chat later?
6. VODs and clips in the first version, or live only?
7. Where should a Twitch session land: Following, or Browse?
