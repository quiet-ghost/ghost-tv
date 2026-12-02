# Experiment: Google and Twitch sign-in in opencode-rune's embedded CEF engine

Question: will Google and Twitch let a user sign in inside opencode-rune's CEF browser engine? If they do, ghost-tv could port that engine for logins. Today ghost-tv opens the user's installed Chromium-family browser on a throwaway profile instead (`apps/desktop/src/signin.rs`, `sidecars/youtube-worker/src/browser-session.ts`).

Status: **setup done, decisive test pending.** The owner has to type a real email. Nothing was typed into either sign-in form.

## Build (Linux desktop, rustup toolchain 1.99.1 called directly)

| Step | Command | Time | Disk |
|---|---|---|---|
| Engine (release) | `cargo build --locked --release --manifest-path apps/browser-engine/Cargo.toml` | 2 min 2 s (includes CEF 156.0.26 download, 333 MB) | 3.8 GB in `apps/browser-engine/target` |
| Desktop (debug) | `cargo build -p opencode-desktop` | 6 min 39 s | 9.6 GB in `target` (binary is 1 GB) |

Both built without problems. Runtime: Ozone X11 on XWayland, `transport=bgra` ("GBM couldn't make a linear buffer", so no dmabuf with the test machine's GPU driver). ANGLE runs on Vulkan on the desktop GPU. The Linux sandbox is off in this engine revision.

Note: in fixture mode the desktop app uses a mock browser unless `OPENCODE_BROWSER_LIVE_TEST=1` is set.

## What the engine presents (measured; nothing signed in)

Measured with a standalone engine instance driven over its socket. The test client (`tools/probe.ts` in the scratchpad) uses CDP `Runtime.evaluate` and `Page.captureScreenshot`.

- User-Agent: `Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36`. This is CEF's default; `emulation.rs` sends an empty override for desktop.
- Sec-CH-UA: `"Not:A-Brand";v="8", "Chromium";v="156"`, platform `"Linux"`, mobile `?0`. The full version list is `Chromium 156.0.8078.88`. There's no "Google Chrome" brand, which is the same as a distribution `chromium` build or Helium.
- `navigator.webdriver` is `false`. `window.chrome` is present (`loadTimes`, `csi`, `app`). There are 5 plugins, vendor is "Google Inc.", languages are `en-US,en`.
- WebGL reports the real GPU: `ANGLE (<vendor>, Vulkan 1.4.351 (<GPU model>))`, not a software renderer.
- bot.sannysoft.com flags nothing: WebDriver missing, Chrome object present, and every PHANTOM test is ok.
- There's no `X-Requested-With` header and no extra header or UA token that marks the engine as embedded.
- CEF flags that differ from a stock browser include `--disable-sync`, `--disable-component-update`, `--disable-background-networking`, and Safe Browsing and other Google services turned off. The full list is in `cef_runtime.rs`. Google's embedded-browser detection isn't public; this missing Chrome service traffic is the most likely signal it could use.
- Earlier reports: Google announced in 2019–2021 that it blocks sign-in from CEF and other embedded frameworks. Projects built on CEF or QtWebEngine still report "This browser or app may not be secure". Some get past it by presenting a different UA on `accounts.google.com` only. The engine could do the same per tab with `Emulation.setUserAgentOverride`.

Pages load normally. Screenshots are in the scratchpad (temporary; it can be cleared):

- `<scratch>/probe/run2/accounts_google_com_.png`: Google "Sign in" identifier page, normal.
- `<scratch>/probe/run2/www_twitch_tv_login.png`: Twitch "Log in to Twitch" form, normal.
- `<scratch>/probe/run2/bot_sannysoft_com_.png` and `<scratch>/probe/run1/httpbin_org_headers.png`: fingerprint and headers.
- Raw results: `<scratch>/probe/run1/results.json` and `<scratch>/probe/run2/results.json`.

Google decides only after an email is submitted, so these screenshots can't answer the question.

## Twitch `auth-token`: can the engine's cookie store read it?

Yes; the mechanism is verified. `HostMsg::ProfileCookiesList` makes `CefCookieManager::visit_all_cookies` (`cookies.rs`) return `EngineMsg::ProfileCookies`. The reply lists every cookie as a `WireCookie` with `host`, `name`, `value` and `http_only`. It includes HttpOnly cookies.

Tested on an anonymous twitch.tv visit, reading names and flags only: the list had `.twitch.tv` `unique_id_durable` (HttpOnly) and `api_token`, each with a non-empty value. After a login, `auth-token` on `.twitch.tv` comes back the same way, and Streamlink can use it.

The cookies are also on disk in `<profile>/Default/Cookies`. The engine runs with `--password-store=basic`, so they use the same v10/"peanuts" encryption that `sidecars/youtube-worker/src/browser-session.ts` already decrypts.

## For the owner: the decisive test

The app is running on **workspace 6**. Window class `opencode-rune`, title "OpenCode (Rune)". Its browser pane should already be open; if it isn't, focus the window and press **Ctrl+Alt+B**.

Don't confuse it with your own OpenCode (Rune) AppImage on workspace 4. The test app is the one on workspace 6, showing the fixture session "Fix flaky reconnect in the event stream".

The test uses a throwaway profile at `<scratch>/profile`. Delete that folder when you're done.

1. **Google.** Click the address bar ("Search or enter address"), type `accounts.google.com`, press Enter, enter your email, press **Next**.
   - "Couldn't sign you in — This browser or app may not be secure" means **blocked**.
   - A password prompt, passkey prompt or 2FA challenge means **allowed**. If you go on and reach myaccount.google.com, that's fully allowed.
   - Optional: also open `https://www.youtube.com/` afterwards and check that you're signed in there.
2. **Twitch.** Open a new tab with **+** next to the tab, type `www.twitch.tv/login`, press Enter, sign in with your username and password, then 2FA.
   - The form accepts the credentials and 2FA and you end up signed in on twitch.tv: **allowed**.
   - Captcha that keeps looping, "browser not supported", or an integrity error: **blocked**.
   - Optional: also try "Continue with Google", which tests Google again in a popup flow.

Relaunch if it was closed:

```sh
<scratch>/launch.sh &
```

This runs the debug desktop app in fixture mode with `OPENCODE_BROWSER_LIVE_TEST=1`, `OPENCODE_BROWSER_ENGINE_BIN` set to the release engine, and the throwaway profile. Then press Ctrl+Alt+B in that window.

## Result and recommendation

Owner's result (2026-11-29):

- **Google: allowed.** A fresh sign-in in the engine went through. Importing sessions from Helium (the engine's browser import) also left Google and YouTube signed in.
- **Twitch: struggled.** Signing in on twitch.tv/login in the engine didn't go through cleanly. Twitch's login page runs bot and integrity checks, which an embedded Chromium is likelier to trip than a real browser. Sessions imported from Helium did work.

Recommendation: don't port the engine for logins.

- It costs a 333 MB CEF download, about 13 GB to build here, and a second program to maintain. With the test machine's GPU driver its frames also go through the CPU.
- The one service it handles well (Google) already works with ghost-tv's real-browser sign-in. The one that matters most for playback rights (Twitch) is the one it struggles with.
- Sign-in stays as it is: a real Chromium-family browser in a throwaway profile (`apps/desktop/src/signin.rs`), extended to twitch.tv so Twitch's web `auth-token` (Turbo, sub benefits) reaches Streamlink. Twitch's catalog uses the device-code flow.
- Optional, opt-in: "Import from <browser>" copies only the google.com, youtube.com and twitch.tv cookies from an installed Chromium profile, the way the engine's Helium import did. That's one click with no login page. It reads the everyday browser profile, which the README currently promises never happens, so it must be an explicit choice.
- Revisit an embedded browser only if a feature needs pages inside the app, not for logins.
