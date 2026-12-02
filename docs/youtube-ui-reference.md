# YouTube UI reference

Inspected the live site in an isolated, temporary Helium profile. The user's browser
profile and cookies were not used. Findings reflect the current rendered page, not an
assumption that Twitch's screens map directly to YouTube.

## Search

Reference: <https://www.youtube.com/results?search_query=NASA>

- Persistent global search input, a page-level Filters control, and scrolling results.
- Search uses horizontal result rows and can include channel highlights; Home uses a grid.
- The current filter dialog has **Type**, **Duration**, **Upload date**, **Features**, and
  **Prioritize** groups. Prioritize is **Relevance / Popularity**, not an invented rating sort.
- Duration choices are **Under 3 minutes / 3–20 minutes / Over 20 minutes**.
- Upload date is **Today / This week / This month / This year**.
- Feature choices include Live, 4K, HD, Subtitles/CC, Creative Commons, 360°, VR180, 3D,
  HDR, Location, and Purchased.

The worker already accepts video/playlist type, duration, upload date, relevance/popularity
and Live/4K/HD/Subtitles filters (`sidecars/youtube-worker/src/worker-protocol.ts`); the Rune app does not
expose a Filters control yet. Applying filters starts a new feed; later pages keep the
filtered continuation.

## Home and account pages

- <https://www.youtube.com/> shows a search-first empty state in a fresh signed-out profile;
  that is not a personalized recommendation feed. The app's Home stays account-backed.
- <https://www.youtube.com/feed/subscriptions> shows a sign-in prompt when logged out.
  Subscriptions must remain distinct from Home recommendations.
- <https://www.youtube.com/feed/history> has its own history controls. Account history is
  not the same as locally opened videos; destructive clear/pause actions must require explicit
  user intent and confirmation if implemented later.
- A signed-out request for <https://www.youtube.com/playlist?list=LL> cannot inspect the user's
  liked playlist. Private liked/Watch Later/account-playlist layouts still need signed-in visual
  verification.

Page-specific work should add Home topic chips, channel navigation, playlist sorting, and
history grouping/search instead of treating every page as the same grid.
