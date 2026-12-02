# Share the local ledger through Cloudflare Access

Status: **Application integration locally tested; the background tunnel connector is installed and connected. Public login and per-user access still need end-to-end verification.**

Choose a hostname such as **`ledger.example.com`**. Keep the real hostname, Access audience tag, team URL, and invited emails only in the ignored `.env`. The computer keeps running Bun, Vite, and SQLite. Friends use a browser; they do not need a Cloudflare account or Tailscale.

```text
Browser -> Cloudflare Access (email login) -> named Cloudflare Tunnel
        -> http://127.0.0.1:5173 (Vite)
        -> /api proxy -> http://127.0.0.1:3000 (Bun + SQLite)
```

Cloudflare protects the entire hostname, including frontend assets and authenticated app streams. The Bun API independently verifies the signed Access assertion on every API request. It checks RS256, issuer, audience, expiry, application-token type, subject, and email before assigning a role. Plain email headers and requests arriving from localhost never grant admin in Cloudflare mode.

## Identity mapping

Use ordinary email addresses that each person can receive mail at:

| Local configuration | Role                                | Permissions                                                           |
| ------------------- | ----------------------------------- | --------------------------------------------------------------------- |
| `GHOST_EMAIL`       | Administrator                       | Read/manage every profile and comparisons                             |
| `MEMBER_A_EMAIL`    | Member A member                         | Read, export, import, and update Member A only                            |
| `MEMBER_B_EMAIL`    | Administrator with own-only imports | Read/manage all profiles and comparisons; CSV imports only into Member B |

Ghost's email is required to activate sharing. Member A and Member B can be omitted until their emails are available. Emails must be distinct; unknown users are denied even if they pass the Cloudflare policy. Profile ownership keys stay unchanged, including Member A's `local-owner` key.

## 1. Configure Access before publishing the route

In Cloudflare Zero Trust:

1. Under **Integrations → Identity providers**, add **One-time PIN**. It is not automatically enabled for new Zero Trust organizations. This lets approved users log in using a code emailed to their normal address.
2. Create a **self-hosted public application** for the chosen hostname, such as `ledger.example.com`, covering the whole hostname rather than only a path.
3. Add an **Allow** policy including the exact invited email addresses. Start with Ghost alone if friends' emails are not available. Enable One-time PIN as a login method for this application.
4. Copy the application's **Application Audience (AUD) Tag** and the team's URL, such as `https://your-team.cloudflareaccess.com`, into the ignored `.env` only. Do not commit either value. They identify the Access application even though they are not passwords.

Do not add an Everyone/Bypass policy. Access must protect frontend and WebSocket requests as well as `/api`.

## 2. Configure the local app

Add the following to the ignored project `.env`, replacing the example identity and Access identifiers:

```dotenv
ACCESS_MODE=cloudflare
TAILNET_ACCESS=false
CF_PUBLIC_ORIGIN=https://ledger.example.com
CF_ACCESS_ISSUER=https://your-team.cloudflareaccess.com
CF_ACCESS_AUD=your-application-audience-tag
GHOST_EMAIL=your-normal-email@example.com
# Add friends when their emails are known; omit these variables until then.
# MEMBER_A_EMAIL=member-a-email@example.com
# MEMBER_B_EMAIL=member-b-email@example.com
```

`DB_PATH` and `PORT` keep their existing values/defaults. Partial Cloudflare configuration, duplicate identities, or enabling direct tailnet access in Cloudflare mode stops startup rather than falling back to local administrator access.

`CF_ACCESS_ISSUER` also accepts a bare `your-team.cloudflareaccess.com` hostname and normalizes it to HTTPS. Invalid configuration errors name the affected environment field without printing its value.

Restart the existing dev process after changing environment settings:

```sh
bun run dev
```

Both listeners bind to loopback in this mode. Vite permits the configured public hostname, but its HMR and development WebSocket server are disabled for shared Cloudflare mode. This prevents Vite's reconnect handler from refreshing the whole page when returning to a background tab. Refresh manually to load frontend code changes; local-mode development still uses normal HMR. Chat SSE and other live API data are unaffected. The `/api` proxy preserves the Access assertion. Use the public hostname to sign in; direct localhost API calls without that signed assertion return 403.

Vite's file-serving denylist also blocks `data/`, private docs, raw CSV exports, secrets, and the configured database/WAL paths. This is essential: authenticated friends must not be able to download the whole database outside the profile-scoped API. Keep personal files out of publicly served asset directories.

## 3. Create a separate named tunnel

`cloudflared` may already be installed. If `~/.cloudflared/config.yml` serves another hostname, preserve that file and its running connector. Do not copy other hostnames or tokens into this repo.

1. In Cloudflare **Networking → Tunnels**, create a remotely managed tunnel named `rainbet-ledger`.
2. Store its connector token locally in a private file (for example `~/.cloudflared/rainbet-ledger.token`, mode `600`). Keep the token out of chat, source control, and command arguments.
3. Create a separate nonsecret `~/.cloudflared/rainbet-ledger.yml` containing `{}` so this process does not inherit the existing stream tunnel's config. Routing is managed in Cloudflare.
4. On this machine, the connector is managed by the user service `~/.config/systemd/user/cloudflared-rainbet-ledger.service`. It is enabled and starts with the user's login session, restarts on failure, and reads the private token file. No terminal needs to stay open for the tunnel:

   ```sh
   systemctl --user status cloudflared-rainbet-ledger.service
   systemctl --user restart cloudflared-rainbet-ledger.service
   ```

5. Once healthy, add a **Published application** route with the chosen hostname, such as `ledger.example.com`, and service **`http://127.0.0.1:5173`**. Retain the public HTTP Host header. Let the dashboard create the DNS route; inspect any existing record before replacing it.
6. Confirm the Access application still covers the hostname and that no cache rule caches authenticated API responses. The API sends `Cache-Control: no-store`.

Use a named tunnel, not an unauthenticated temporary `trycloudflare.com` link. No router port forwarding or D1 migration is needed. The computer, dev server, and connector must stay running; frontend code changes become visible after a manual browser refresh.

User lingering is currently disabled, so the connector follows the user's login-session lifecycle rather than running independently of login. Closing a terminal does not stop it. The application itself still runs with `bun run dev`.

## 4. Verify before inviting friends

- A signed-out browser visiting the public address should get the Access login screen.
- Ghost and Member B should see all profiles and comparisons; Member A should see only Member A. Member B defaults to their own profile and sees other profiles' import histories as read-only.
- Member A's requests for another profile must return 403. Member B can read other profiles and manage account settings, but every cross-profile CSV preview/import (bets, deposits, withdrawals, rewards) must return 403. Only Ghost can import for others.
- A request to `http://127.0.0.1:3000/api/profiles` without an Access assertion must return 403 while Cloudflare mode is active.
- Verify actual CSV upload and live API updates through the public hostname. Returning to a browser tab or navigating away from/back to Chat must not refresh the whole page or recreate the native chat iframe. These end-to-end Cloudflare checks remain pending until Access and the tunnel are configured.

Automated local coverage uses real signed RSA tokens, real SQLite, Hono routes, and Vite's proxy. It checks invalid signatures/algorithms, wrong issuer/audience, expiry, unlisted identities, origin mismatch, missing claims, localhost bypass attempts, and direct file-serving attempts against private database/export fixtures.

To add a friend later, update both the Cloudflare email allowlist and the matching local email variable, then restart the dev process. The app does not create or store user passwords.

## Stop sharing / return to local use

Stop the connector with `systemctl --user disable --now cloudflared-rainbet-ledger.service` or remove its published route first. Then remove the Cloudflare/email variables and set `ACCESS_MODE=local` (or omit it); restart the app. Local mode is explicitly administrator-operated. Do not leave a tunnel pointing at it. Existing records remain in the same SQLite database.

## Sources

- [Cloudflare Tunnel setup](https://developers.cloudflare.com/tunnel/get-started/)
- [Access application types](https://developers.cloudflare.com/cloudflare-one/access-controls/applications/choose-application-type/)
- [One-time PIN login](https://developers.cloudflare.com/cloudflare-one/integrations/identity-providers/one-time-pin/)
- [Application token claims](https://developers.cloudflare.com/cloudflare-one/access-controls/applications/http-apps/authorization-cookie/application-token/)
- [JWT verification](https://developers.cloudflare.com/cloudflare-one/access-controls/applications/http-apps/authorization-cookie/validating-json/)
