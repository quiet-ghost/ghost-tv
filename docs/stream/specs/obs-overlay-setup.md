# OBS browser-source setup

The browser source runs with the normal application command. The public overlay page/assets and rejection of unauthenticated state reads have been verified through the configured Cloudflare route. An actual OBS session still needs user verification.

## 1. Configure the source listener

Choose the overlay hostname. Using a placeholder such as `overlay.example.com`, run this once from the project directory:

```sh
bun run overlay:setup https://overlay.example.com
```

This creates **`data/hunt-overlay.env`** with mode `0600`. It generates a random 32-byte key, or reuses an already configured `HUNT_OVERLAY_KEY`, and never prints the key. Existing files are preserved: rerunning refuses to overwrite the setup file. The command validates the existing application configuration and the new origin/port before writing, without opening the database or publishing a route.

The generated file contains these settings:

```dotenv
HUNT_OVERLAY_PUBLIC_ORIGIN=https://overlay.example.com
HUNT_OVERLAY_PORT=3001
HUNT_OVERLAY_KEY=<a-persistent-random-64-character-hexadecimal-key>
```

`overlay.example.com` above is a placeholder, not this machine's hostname. Keep the real origin only in ignored environment files. Use an origin without a trailing slash or path. The overlay port must differ from the API port and Vite's 5173. A missing saved file with no overlay environment variables leaves hosting disabled while appearance editing remains available. An existing but invalid/incomplete saved file stops startup with a redacted configuration error.

Keep `data/hunt-overlay.env` with private operational backups; retain the same key across restarts. Links are encrypted so owners and Ghost can copy the same URL later. Public authentication checks stored digests, so a wrong recovery key does not silently replace existing links. If these variables are already managed directly in your private environment, the same settings remain supported.

For local-only verification, use `HUNT_OVERLAY_PUBLIC_ORIGIN=http://127.0.0.1:3001`. HTTP is accepted only for loopback origins. Local links work on the hosting computer; remote OBS needs the HTTPS origin.

Stop an older dev instance once, then use the standard command:

```sh
bun run dev
```

The application automatically reads `data/hunt-overlay.env` alongside Bun's normal environment loading. Only the three overlay keys are accepted from that file; it cannot change dashboard authentication. Explicit environment values take precedence over saved overlay defaults. The existing key/file is read without modification. Manual `--env-file` flags remain supported but are unnecessary.

One dev runner manages Vite on 5173, the API on 3000, the OBS listener on 3001, and the compiled overlay watcher. API/OBS listeners share one Bun process. Ctrl+C stops the whole stack. If a port is occupied, startup stops before rebuilding assets or opening SQLite; stop the original dev run and retry instead of launching a second copy.

For the production server:

```sh
bun run build
bun run start
```

The source listener serves compiled `dist/overlay` assets, even during development. The initial dev build finishes before listeners start. Both listeners share the existing SQLite storage adapter. Migration `0005_ordinary_barracuda` adds profile-scoped source settings/credentials automatically at normal startup.

At this point **Generate link** is enabled in Widgets. A URL can be generated before publishing DNS; remote loading starts working after the next section is complete.

## 2. Publish the approved HTTPS hostname

Use the existing named Cloudflare Tunnel after checking its current configuration:

1. Inspect existing DNS records, published routes, and Access hostname/wildcard coverage for the chosen hostname.
2. Go to **Networking → Tunnels → your existing ledger tunnel → Routes → Add route → Published application**.
3. Set **Subdomain** and **Domain** to the chosen overlay hostname, leave **Path** blank, and set **Service URL** to **`http://127.0.0.1:3001`**. Use your chosen hostname/port if different. Save the route and its DNS entry. Do not record the real hostname in this repo.
4. Allow this dedicated source hostname to load without an interactive Access login. The source's `/state` endpoint enforces its own read-only credential. Keep the dashboard hostname protected by its existing Access application.
5. Check that cache rules honor `Cache-Control: no-store` on `/hunt` and `/state`. Only hashed overlay assets are immutable/cacheable.

The public listener serves `/hunt`, `/state`, and hashed overlay JavaScript/CSS. It does not mount dashboard APIs or a development file server. Do not point this route at the dashboard's 5173/3000 listeners.

The computer, app, and tunnel must stay running while streaming. To withdraw this public surface, remove its published route and disable its listener configuration.

## 3. Add the source in OBS

1. Sign into the dashboard and open **Widgets → Bonus hunt overlay**. Ghost can choose **Widget owner → Member A** (or another profile). Each other user manages their own source. Appearance editing is available with or without a hunt; an empty source uses a clearly labeled sample preview in Widgets.
2. Customize the preview and click **Save appearance**.
3. Click **Generate link**, or **Copy link** if already generated.
4. In OBS, add **Browser Source**, paste the URL, set **Width 1200 / Height 800**, and resize the source on your scene.
5. Keep OBS's normal transparent-background CSS. Additional OBS page permissions are unnecessary.

The source reloads canonical data after a browser refresh or scene reactivation. Keeping **Shutdown source when not visible** off avoids reconnecting during ordinary scene changes; either setting is supported. The dashboard can be closed after saving hunt changes.

The same URL follows new hunts. After the final payout, results scroll and remain visible after **Finish hunt**. Use **Hide widget** in the hunt workspace or history row to make the source transparent; its URL stays valid. **Show widget** can replay any saved hunt without editing/reopening it. Starting a new hunt shows it automatically. Archiving/deleting the selected hunt clears the display. **Regenerate link** replaces the URL; **Disable link** revokes it. These credential actions are separate from hiding the widget.

## Remote hunt management

Member A obtains their personal source URL from Widgets, or Ghost generates/copies it through **Widgets → Widget owner → Member A**. Ghost opens **Bonus hunts** and selects **Member A** in the dashboard's **Active profile** control to create or resume Member A's hunt and manage games, bet sizes, opening order, and payouts. Member A can make the same changes from his own login. Both update Member A's existing OBS source; Ghost's own widget remains separate. Revision conflicts preserve the pending input and require reloading before retrying.

Ghost can manage any profile's hunts, source links, and appearance. Owners retain the same controls. Member B remains limited to managing their own hunts/source and reading other profiles' finished hunt history. Switching widget owner clears the displayed URL and unsaved appearance draft before loading the selected profile's settings.

## 4. Verify the deployed route

- A fresh signed-out browser can load the copied source URL and its assets without dashboard login.
- Saving a payout and appearance change updates a separately open source after its next successful poll.
- Refreshing OBS retains the selected hunt and appearance. Test the actual installed OBS version's transparency and scene changes.
- Missing/replaced/disabled credentials cannot retrieve `/state`; old displayed hunt data clears after an invalid-link response.
- The overlay hostname rejects dashboard/API/database/source-file paths, and the dashboard continues requiring Access login.

The owner configured the Cloudflare route. Read-only checks verified the public shell/assets and a 401 response from `/state` without a source credential. Automated data checks use synthetic in-memory SQLite and ephemeral loopback servers; no personal hunt data is required for those tests.

Sources: [Bun environment files](https://bun.com/docs/runtime/environment-variables), [Cloudflare published application routes](https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/get-started/create-remote-tunnel/#2a-publish-an-application).
