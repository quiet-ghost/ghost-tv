// Captures real service responses as fixtures for the Rust contract test (crates/stream-contract/tests). Run through
// `bun run contract:generate`. Each payload is validated against its Zod schema before it is written.
import { mkdir } from "node:fs/promises";
import { antePriceEvidenceSchema } from "@ghost-stream/domain/ante-prices/ante-prices.ts";
import { antePriceViewSchema } from "@ghost-stream/domain/ante-prices/ante-price-view.ts";
import { createGameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import {
  gamePickerCatalogSchema,
  gamePickerSpinSchema,
} from "@ghost-stream/domain/catalog/game-picker.ts";
import { GameProvider } from "@ghost-stream/domain/catalog/game-provider.ts";
import {
  createHostEvents,
  hostEventSnapshotSchema,
} from "@ghost-stream/domain/host/host-events.ts";
import { createHostRemote, hostRemoteStatusSchema } from "@ghost-stream/domain/host/host-remote.ts";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";
import {
  hostSignInStatusSchema,
  hostSignOutSchema,
} from "@ghost-stream/domain/host/host-sign-in.ts";
import {
  HostPreferences,
  hostPreferencesSchema,
} from "@ghost-stream/domain/host/host-preferences.ts";
import { serviceRegistrationSchema } from "@ghost-stream/domain/host/service-registration.ts";
import {
  BonusHunt,
  bonusHuntMutationSchema,
  bonusHuntPageSchema,
  bonusHuntSchema,
  createBonusHuntSchema,
} from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import type { BonusHuntCommandInput } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import { bonusHuntHistoryViewSchema } from "@ghost-stream/domain/hunts/bonus-hunt-history-view.ts";
import { bonusHuntViewSchema } from "@ghost-stream/domain/hunts/bonus-hunt-view.ts";
import { FxQuote } from "@ghost-stream/domain/fx/fx-report.ts";
import type { Currency } from "@ghost-stream/domain/bet-money.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult, ledgerFailureSchema } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import {
  ledgerCurrencyTotalsViewSchema,
  ledgerGameTimelineViewSchema,
  ledgerHistoryViewSchema,
  ledgerReportViewSchema,
} from "@ghost-stream/domain/ledger/ledger-view.ts";
import { workspaceSchema } from "@ghost-stream/domain/ledger/ledger-store.ts";
import { walletViewSchema } from "@ghost-stream/domain/wallet/wallet-view.ts";
import { createHuntOverlayPreview } from "@ghost-stream/domain/overlays/hunt-overlay-sample.ts";
import { HuntOverlaySettings } from "@ghost-stream/domain/overlays/hunt-overlay-settings.ts";
import {
  HuntOverlayView,
  huntOverlayViewSchema,
} from "@ghost-stream/domain/overlays/hunt-overlay-view.ts";
import { z } from "zod";
import { createLedgerApi } from "@ghost-stream/service/api/ledger-api.ts";
import {
  TwitchStream,
  createOwnerStream,
  twitchStreamSnapshotSchema,
} from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";

import {
  createOwnerRewards,
  twitchRewardsSchema,
} from "@ghost-stream/domain/twitch/stream/twitch-stream-rewards.ts";
import type { TwitchRewardRead } from "@ghost-stream/domain/twitch/stream/twitch-stream-rewards.ts";
import {
  TwitchWhispers,
  createOwnerWhispers,
  twitchWhisperConversationSchema,
  twitchWhisperInboxSchema,
} from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";
import type {
  TwitchWhisperReceived,
  TwitchWhisperUser,
} from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";
import { createTwitchStreamActivityLog } from "@ghost-stream/domain/twitch/stream/twitch-stream-activity.ts";
import { TwitchStreamGoals } from "@ghost-stream/domain/twitch/stream/twitch-stream-goals.ts";
import { createTwitchStreamSessionLog } from "@ghost-stream/domain/twitch/stream/twitch-stream-session.ts";
import type { TwitchStreamActivity } from "@ghost-stream/domain/twitch/stream/twitch-stream-activity.ts";
import { createHostEventSources } from "@ghost-stream/service/server/host-event-sources.ts";
import { createOwnerTwitchRuntime } from "@ghost-stream/service/server/owner-twitch-runtime.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import {
  ChatPreferences,
  chatPreferencesRecordSchema,
} from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import { twitchChatMessageSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import type { TwitchChatMessage } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import {
  TwitchUserCard,
  createTwitchUserCardService,
  twitchUserCardSchema,
} from "@ghost-stream/domain/twitch/chat/twitch-user-card.ts";
import { createLocalLedger } from "@ghost-stream/service/storage/local-ledger.ts";
import type { ChatEmote } from "@ghost-stream/domain/twitch/chat/chat-emotes.ts";
import { ownerChatEmoteSetSchema } from "@ghost-stream/domain/twitch/chat/owner-chat-emotes.ts";

/** A bonus as an `add` command names it. */
type BonusEntryInput = Extract<BonusHuntCommandInput, { kind: "add" }>["entry"];

const directory = new URL("../../../crates/stream-contract/tests/fixtures/", import.meta.url);
const ownerId = twitchUserIdSchema.parse("1001");
const now = () => new Date("2026-11-10T12:00:00.000Z");

/** A JSON POST request. */
const post = (body: string) => ({
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body,
});

/** A manually named bonus; the super badge and the note show in the hunts scene. */
function bonus(
  title: string,
  provider: string,
  currency: Currency,
  stake: string,
): BonusEntryInput {
  return {
    game: {
      key: BonusHunt.gameKey(provider, title),
      source: "manual",
      title,
      provider,
      imageUrl: null,
    },
    currency,
    stake,
    badge: title === "Sweet Bonanza" ? { kind: "super" } : { kind: "none" },
    note: title === "Gates of Olympus" ? "Bought at 100x." : "",
  };
}

/** Writes a payload that already passed its schema; the wire format is its JSON. */
async function write<S extends z.ZodType>(name: string, schema: S, value: z.output<S>) {
  // Serializing the parsed value must still satisfy the schema: that is the wire format the client reads.
  schema.parse(JSON.parse(JSON.stringify(value)));
  await Bun.write(new URL(`${name}.json`, directory), `${JSON.stringify(value, null, 2)}\n`);
}

async function firstEvent(response: Response): Promise<string> {
  const body = response.body?.getReader();
  if (!body) throw new Error("The event stream has no body.");
  let text = "";
  while (!text.includes("\n\n")) {
    const chunk = await body.read();
    if (chunk.done) break;
    text += new TextDecoder().decode(chunk.value);
  }
  await body.cancel();
  const data = text.split("\n").find((line) => line.startsWith("data: "));
  if (!data) throw new Error("The event stream sent no data.");
  return data.slice("data: ".length);
}

await mkdir(directory, { recursive: true });
const database = createLocalLedger(":memory:");
try {
  database.hostOwner.claim({
    userId: ownerId,
    login: "sampleviewer",
    revision: crypto.randomUUID(),
    scopes: [],
    sealed: { nonce: "a".repeat(24), ciphertext: "b".repeat(64) },
  });
  database.giveaways.ensure(ownerId);
  await database.ledger.hunts.create(
    "owner",
    BonusHunt.create(
      createBonusHuntSchema.parse({
        title: "Saturday collection",
        currency: "ARS",
        startTarget: "2000000",
        date: "2026-11-10",
        fallbackExpectedX: "100",
      }),
      "owner",
      crypto.randomUUID(),
      now().toISOString(),
    ),
  );
  const roster = HostRoster.fromStores(database.hostOwner, database.hostMembers);
  const runtime = await createOwnerTwitchRuntime({
    clientId: "fixture-client",
    token: {
      account: async () => LedgerResult.error("access_denied", "Fixtures never call Twitch."),
      ownerId: () => LedgerResult.ok(ownerId),
    },
    roles: { role: async () => LedgerResult.ok("broadcaster") },
    roster,
    hostOwner: database.hostOwner,
    hostMembers: database.hostMembers,
    giveawayStore: database.giveaways,
    callStore: database.calls,
    catalogStore: database.ledger.catalog,
    catalog: createGameCatalogService(database.ledger.catalog, null, now),
    hostWorkspaces: database.hostWorkspaces,
    chatWorkspaceStore: database.chatWorkspace,
    chatLogStore: database.chatLogs,
    now,
  });
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.ok([]) },
    now,
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
    ownerTwitch: runtime,
    events: {
      hub: createHostEvents(),
      sources: createHostEventSources(database.ledger, { runtime, roster }),
    },
  });
  await write(
    "event-snapshot",
    hostEventSnapshotSchema,
    hostEventSnapshotSchema.parse(JSON.parse(await firstEvent(await app.request("/api/events")))),
  );
  await runtime.close();

  // A finished hunt, then an active one part-way through opening, with a bonus in another currency.
  await database.fx.saveQuotes([
    FxQuote.schema.parse({
      provider: "BCRA",
      currency: "ARS",
      date: "2026-11-09",
      usdRate: "1000",
      fetchedAt: now().toISOString(),
    }),
  ]);
  const huntCommand = async (hunt: BonusHunt, command: BonusHuntCommandInput) => {
    const response = await app.request(
      `/api/hunts/${hunt.id}/commands`,
      post(JSON.stringify({ revision: hunt.revision, command })),
    );
    if (!response.ok) throw new Error(`Fixture hunt command failed: ${await response.text()}`);
    return bonusHuntMutationSchema.parse(await response.json()).hunt;
  };
  const first = bonusHuntPageSchema.parse(await (await app.request("/api/hunts")).json()).active;
  if (!first) throw new Error("The fixture hunt is missing.");
  let saturday = await huntCommand(first, { kind: "rates" });
  saturday = await huntCommand(saturday, {
    kind: "add",
    entry: bonus("Wanted Dead or a Wild", "Hacksaw Gaming", "ARS", "2000"),
  });
  saturday = await huntCommand(saturday, { kind: "start" });
  saturday = await huntCommand(saturday, {
    kind: "payout",
    entryId: saturday.entries[0]?.id ?? "",
    payout: "250000",
  });
  await huntCommand(saturday, { kind: "finish" });
  const created = await app.request(
    "/api/hunts",
    post(
      JSON.stringify({
        title: "Sunday hunt",
        currency: "ARS",
        startTarget: "150000",
        date: "2026-11-10",
        fallbackExpectedX: "100",
      }),
    ),
  );
  let sunday = bonusHuntSchema.parse(await created.json());
  for (const entry of [
    bonus("Gates of Olympus", "Pragmatic Play", "ARS", "2000"),
    bonus("Sweet Bonanza", "Pragmatic Play", "ARS", "1000"),
    bonus("Wanted Dead or a Wild", "Hacksaw Gaming", "USD", "2"),
    bonus("Le Bandit", "Hacksaw Gaming", "ARS", "1500"),
  ])
    sunday = await huntCommand(sunday, { kind: "add", entry });
  sunday = await huntCommand(sunday, { kind: "start" });
  for (const payout of ["84000", "0"])
    if (sunday.phase.kind === "opening")
      sunday = await huntCommand(sunday, {
        kind: "payout",
        entryId: sunday.phase.currentEntryId,
        payout,
      });
  await write(
    "hunt-view",
    bonusHuntViewSchema,
    bonusHuntViewSchema.parse(await (await app.request(`/api/hunts/${sunday.id}/view`)).json()),
  );
  await write(
    "hunt-history",
    bonusHuntHistoryViewSchema,
    bonusHuntHistoryViewSchema.parse(await (await app.request("/api/hunts/history")).json()),
  );

  // Reports and history from a real import, through the same routes the client calls.
  const bets = new FormData();
  bets.set("profile", "owner");
  bets.set("kind", "bets");
  bets.set(
    "file",
    new File(
      [
        [
          "ID,Game,Provider,Amount,Multiplier,Payout,Currency,Status,Created At,Updated At",
          "f1,Gates of Olympus,Pragmatic Play,2.00,0,0,USD,complete,2026/11/07 20:00:00,2026/11/07 20:00:00",
          "f2,Gates of Olympus,Pragmatic Play,2.00,12.5,25.00,USD,complete,2026/11/08 20:00:00,2026/11/08 20:00:00",
          "f3,Wanted Dead or a Wild,Hacksaw Gaming,1.00,0,0,USD,complete,2026/11/09 20:00:00,2026/11/09 20:00:00",
          "f4,Wanted Dead or a Wild,Hacksaw Gaming,1.00,0,0,USD,pending,2026/11/10 09:00:00,2026/11/10 09:00:00",
        ].join("\n"),
      ],
      "bets.csv",
    ),
  );
  const imported = await app.request("/api/imports", { method: "POST", body: bets });
  if (!imported.ok) throw new Error(`Fixture import failed: ${await imported.text()}`);
  await write(
    "report-view",
    ledgerReportViewSchema,
    ledgerReportViewSchema.parse(
      await (await app.request("/api/report/view?profile=owner")).json(),
    ),
  );
  await write(
    "history-view",
    ledgerHistoryViewSchema,
    ledgerHistoryViewSchema.parse(
      await (await app.request("/api/history/view?profile=owner")).json(),
    ),
  );
  await write(
    "game-timeline-view",
    ledgerGameTimelineViewSchema,
    ledgerGameTimelineViewSchema.parse(
      await (
        await app.request(
          "/api/game-timeline/view?profile=owner&game=Gates%20of%20Olympus&provider=Pragmatic%20Play",
        )
      ).json(),
    ),
  );
  await write(
    "currency-totals-view",
    ledgerCurrencyTotalsViewSchema,
    ledgerCurrencyTotalsViewSchema.parse(
      await (await app.request("/api/currencies/view?profile=owner")).json(),
    ),
  );
  await write(
    "ledger-workspace",
    workspaceSchema,
    workspaceSchema.parse(await (await app.request("/api/workspace?profile=owner")).json()),
  );

  // A wallet with a deposit, a cash reward, a pending withdrawal and balance checkpoints.
  const wallet = async (kind: string, csv: string) => {
    const body = new FormData();
    body.set("profile", "owner");
    body.set("kind", kind);
    body.set("file", new File([csv], `${kind}.csv`));
    const response = await app.request("/api/wallet/imports", { method: "POST", body });
    if (!response.ok) throw new Error(`Fixture wallet import failed: ${await response.text()}`);
  };
  const transfers =
    "ID,Status,Type,Method,Amount,Currency,External Amount,External Currency,Updated At";
  await wallet(
    "deposit",
    `${transfers}\nd1,complete,deposit,crypto,50,USD,0.0005,BTC,2026/11/06 18:00:00`,
  );
  await wallet(
    "withdrawal",
    `${transfers}\nw1,pending,withdrawal,crypto,20,USD,,,2026/11/09 21:00:00`,
  );
  await wallet(
    "reward",
    "ID,Status,Type,Amount,Currency,Updated At\nr1,complete,rakeback,1.25,USD,2026/11/08 12:00:00",
  );
  const settings = await app.request("/api/wallet/settings?profile=owner", {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      withdrawals: { kind: "imported" },
      rewardsAreCash: true,
      balances: {
        from: "2026-11-06",
        to: "2026-11-10",
        opening: { USD: "0" },
        closing: { USD: "71.25" },
        completeCoverage: true,
      },
    }),
  });
  if (!settings.ok) throw new Error(`Fixture wallet settings failed: ${await settings.text()}`);
  await write(
    "wallet-view",
    walletViewSchema,
    walletViewSchema.parse(await (await app.request("/api/wallet/view?profile=owner")).json()),
  );

  await write(
    "overlay-sample",
    huntOverlayViewSchema,
    HuntOverlayView.build(createHuntOverlayPreview(HuntOverlaySettings.defaults()), true),
  );

  const remote = createHostRemote({
    store: database.hostRemote,
    tunnel: {
      open: async (route) =>
        LedgerResult.ok({ url: `https://${route}.fixture.opentunnel.xyz`, close: async () => {} }),
    },
    now,
    schedule: () => () => undefined,
  });
  const started = await remote.start(true);
  await new Promise((resolve) => setImmediate(resolve));
  if (!started.ok) throw new Error(started.error.message);
  const online = remote.status();
  if (!online.ok) throw new Error(online.error.message);
  await write("remote-status", hostRemoteStatusSchema, online.value);

  // An owner who tracks history but turned off the stream's gambling tools.
  const preferences = database.hostPreferences.write({
    expectedRevision: 0,
    enabledTools: ["reports", "imports", "account"],
    // Two layouts, the second active: chat beside a raids-and-cheers activity feed and service health hidden.
    homeLayouts: {
      active: 1,
      layouts: [
        HostPreferences.defaultHomeLayout,
        {
          name: "Just chatting",
          split: 0.6,
          panels: [
            { id: "now", column: "main", visible: true },
            { id: "workspace", column: "main", visible: true },
            { id: "activity", column: "side", visible: true, filter: { kind: "all" } },
            {
              id: "activity_2",
              column: "side",
              filter: { kind: "only", kinds: ["raid", "cheer"] },
            },
            { id: "chat", column: "side", visible: true },
            { id: "health", column: "side", visible: false },
          ],
        },
      ],
    },
    quickActions: ["poll", "shield", "slow", "clip"],
  });
  if (!preferences.ok) throw new Error(preferences.error.message);
  await write("host-preferences", hostPreferencesSchema, preferences.value);
  // Chat customization as a fresh install reads it: the defaults, including the font name the client validates.
  await write("chat-preferences", chatPreferencesRecordSchema, {
    revision: 0,
    preferences: ChatPreferences.defaults(),
  });
  await remote.close();
} finally {
  database.close();
}

// The public slot index behind the game picker and ante prices: reviewed and unreviewed games from a few providers.
const catalogDatabase = createLocalLedger(":memory:");
try {
  const slugs = [
    "hacksaw-le-cowboy",
    "hacksaw-sixsixsix",
    "hacksaw-wanted-dead-or-a-wild",
    "pragmatic-play-hell-butcher",
    "pragmatic-play-gates-of-olympus",
    "pragmatic-play-sweet-bonanza",
    "pragmatic-play-the-dog-house-megaways",
    "nolimit-book-of-shadows",
    "nolimit-mental",
    "bgaming-bonanza-billion",
    "relax-money-train-4",
    "relax-dead-riders-trail",
  ];
  let word = 0;
  const catalogApp = createLedgerApi({
    ledger: catalogDatabase.ledger,
    fx: catalogDatabase.fx,
    fxSource: { load: async () => LedgerResult.ok([]) },
    now,
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
    // A fixed sequence, so the captured spin is the same every run.
    pickerRandom: () => (word += 2_654_435_761) % 4_294_967_296,
    catalogSource: {
      index: async () => LedgerResult.ok(slugs),
      providers: async () =>
        LedgerResult.ok(
          ["Hacksaw", "Pragmatic Play", "Nolimit", "BGaming", "Relax"].map(GameProvider.fromName),
        ),
      game: async () => LedgerResult.error("catalog_unavailable", "Fixtures never resolve games."),
    },
  });
  await write(
    "game-picker-catalog",
    gamePickerCatalogSchema,
    gamePickerCatalogSchema.parse(await (await catalogApp.request("/api/game-picker")).json()),
  );
  const spin = await catalogApp.request(
    "/api/game-picker/spin",
    post(JSON.stringify({ selection: { kind: "all" }, wheelSize: 24 })),
  );
  if (!spin.ok) throw new Error(`Fixture spin failed: ${await spin.text()}`);
  await write(
    "game-picker-spin",
    gamePickerSpinSchema,
    gamePickerSpinSchema.parse({
      ...gamePickerSpinSchema.parse(await spin.json()),
      id: "00000000-0000-4000-8000-0000000000aa",
    }),
  );
} finally {
  catalogDatabase.close();
}

// The ante table over invented games and synthetic evidence (the app ships none until the data pack).
const anteDatabase = createLocalLedger(":memory:");
try {
  const source = {
    label: "Synthetic game rules",
    kind: "provider",
    url: "https://example.com/rules",
    checkedOn: "2026-09-21",
    quote: "Synthetic cost fixture.",
  } as const;
  const anteEvidence = [
    {
      slug: "studio-one-golden-reels",
      title: "Golden Reels",
      provider: "Studio One",
      pricing: {
        kind: "documented",
        coverage: "complete",
        options: [
          { label: "Boost", multiplier: "1.5" },
          { label: "Super boost", multiplier: "2" },
        ],
        source,
        note: "Synthetic.",
      },
    },
    {
      slug: "studio-one-night-train",
      title: "Night Train",
      provider: "Studio One",
      pricing: {
        kind: "documented",
        coverage: "partial",
        options: [
          { label: "Ante", multiplier: "1.25" },
          { label: "Super Spin 1", multiplier: "20" },
          { label: "Super Spin 2", multiplier: "100" },
        ],
        source,
        note: "Synthetic.",
      },
    },
    {
      slug: "studio-two-lucky-sevens",
      title: "Lucky Sevens",
      provider: "Studio Two",
      pricing: {
        kind: "documented",
        coverage: "complete",
        options: [],
        unpricedModes: [
          { label: "Chance ×2", reason: "The rules name the mode but omit its cost." },
        ],
        source,
        note: "Synthetic.",
      },
    },
    {
      slug: "studio-two-plain-fruit",
      title: "Plain Fruit",
      provider: "Studio Two",
      pricing: { kind: "none", source, note: "Synthetic." },
    },
  ].map((record) => antePriceEvidenceSchema.parse(record));
  const slugs = [
    ...anteEvidence.map((record) => record.slug),
    "studio-one-unreviewed-gems",
    "studio-two-unreviewed-coins",
  ];
  const anteApp = createLedgerApi({
    ledger: anteDatabase.ledger,
    fx: anteDatabase.fx,
    fxSource: { load: async () => LedgerResult.ok([]) },
    now,
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
    anteEvidence,
    catalogSource: {
      index: async () => LedgerResult.ok(slugs),
      providers: async () =>
        LedgerResult.ok(["Studio One", "Studio Two"].map(GameProvider.fromName)),
      game: async () => LedgerResult.error("catalog_unavailable", "Fixtures never resolve games."),
    },
  });
  await write(
    "ante-price-view",
    antePriceViewSchema,
    antePriceViewSchema.parse(
      await (await anteApp.request("/api/ante-prices/view?stake=0.5&currency=USD")).json(),
    ),
  );
} finally {
  anteDatabase.close();
}

await write(
  "sign-in-waiting",
  hostSignInStatusSchema,
  hostSignInStatusSchema.parse({
    kind: "waiting",
    userCode: "ABCDEFGH",
    verificationUri: "https://www.twitch.tv/activate?public=true&device-code=ABCDEFGH",
    expiresAt: "2026-11-10T12:30:00.000Z",
  }),
);
await write(
  "sign-in-signed-in",
  hostSignInStatusSchema,
  hostSignInStatusSchema.parse({
    kind: "signed-in",
    owner: { userId: ownerId, login: "sampleviewer" },
  }),
);
await write(
  "sign-out",
  hostSignOutSchema,
  hostSignOutSchema.parse({
    status: { kind: "signed-out", owner: { userId: ownerId, login: "sampleviewer" } },
    twitch: {
      kind: "failed",
      message:
        "Twitch did not confirm revoking the token. It expires on its own within hours; remove the app in Twitch Settings → Connections to end it sooner.",
    },
  }),
);
await write(
  "service-registration",
  serviceRegistrationSchema,
  serviceRegistrationSchema.parse({
    version: 1,
    pid: 4242,
    origin: "http://127.0.0.1:3090",
    secret: "ab".repeat(32),
  }),
);
/** What each sample activity item brought: its gift subs, bits or raiders. */
const amount = (kind: TwitchStreamActivity["kind"]) =>
  kind === "gift" ? 5 : kind === "cheer" ? 500 : kind === "raid" ? 34 : 1;
// The owner's stream manager, through its real route and domain; Twitch's side is a fixed sample.
{
  const scopes = [...TwitchStream.requestedScopes];
  const activity = createTwitchStreamActivityLog();
  const texts: readonly Omit<TwitchStreamActivity, "id" | "at">[] = [
    { kind: "follow", actor: "SlotFan", detail: "Followed", message: null },
    { kind: "subscribe", actor: "BonusBuyer", detail: "Tier 1", message: null },
    { kind: "gift", actor: null, detail: "5 gift subs · Tier 1", message: null },
    {
      kind: "resubscribe",
      actor: "WildCollector",
      detail: "12 months · Tier 2",
      message: "A whole year of hunts!",
    },
    { kind: "cheer", actor: "MaxWinMia", detail: "500 bits", message: "Cheer500 for the 1000x" },
    { kind: "raid", actor: "FriendlyStreamer", detail: "34 viewers", message: null },
    {
      kind: "redemption",
      actor: "SlotFan",
      detail: "Pick the next slot",
      message: "Wanted Dead or a Wild",
    },
    { kind: "hype_train", actor: null, detail: "Level 1 · 137 / 500", message: null },
  ];
  const items = texts.map((item, index): TwitchStreamActivity => ({
    ...item,
    id: `0b8f6a2c-5d1e-4c3f-9a7b-${String(index).padStart(12, "0")}`,
    at: new Date(Date.parse("2026-11-10T11:50:00.000Z") + index * 60_000).toISOString(),
  }));
  for (const item of items) activity.add(ownerId, item);
  // Ninety minutes of a broadcast the service followed from its start: viewer reads every 30 seconds, the activity
  // above counted in it, and a chat sample.
  const session = createTwitchStreamSessionLog();
  const liveAt = Date.parse("2026-11-10T10:30:00Z");
  session.online(ownerId, liveAt);
  for (let read = 0; read < 180; read++) {
    const wave = Math.round(90 + read * 0.25 + 14 * Math.sin(read / 9) + (read % 7) * 1.5);
    session.broadcast(
      ownerId,
      { kind: "live", viewers: read === 179 ? 128 : wave, startedAt: "2026-11-10T10:30:00Z" },
      liveAt + read * 30_000,
    );
  }
  for (const item of items) session.activity(ownerId, item.kind, amount(item.kind));
  for (let message = 0; message < 240; message++)
    session.chat(ownerId, `chatter-${message % 37}`, liveAt + 85 * 60_000 + message * 1250);
  const ownerAccount = async () =>
    LedgerResult.ok({
      identity: {
        userId: ownerId,
        actor: LedgerActor.owner,
        login: "sampleviewer",
        scopes,
        expiresInSeconds: 3600,
      },
      tokens: { accessToken: "fixture", refreshToken: "fixture" },
      account: {
        userId: ownerId,
        login: "sampleviewer",
        scopes,
        expiresAt: now().getTime() + 3_600_000,
        validatedAt: now().getTime(),
        revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
        tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
      },
    });
  const sampleReward = {
    prompt: "",
    backgroundColor: "#9147FF",
    enabled: true,
    paused: false,
    inStock: true,
    userInputRequired: false,
    maxPerStream: null,
    maxPerUserPerStream: null,
    globalCooldownSeconds: null,
    skipQueue: false,
  } as const;
  const sampleRewards: readonly TwitchRewardRead[] = [
    {
      ...sampleReward,
      id: "6f1d0c52-0001-4d1a-9b7e-000000000001",
      title: "Pick the next slot",
      prompt: "Name a slot from tonight's hunt",
      cost: 5000,
      userInputRequired: true,
      maxPerUserPerStream: 1,
    },
    {
      ...sampleReward,
      id: "6f1d0c52-0001-4d1a-9b7e-000000000002",
      title: "Hydrate",
      cost: 500,
      backgroundColor: "#31748F",
      globalCooldownSeconds: 300,
    },
    {
      ...sampleReward,
      id: "6f1d0c52-0001-4d1a-9b7e-000000000003",
      title: "Song request",
      cost: 2500,
      paused: true,
      backgroundColor: "#C4A7E7",
      userInputRequired: true,
    },
  ];
  const outsideReward: TwitchRewardRead = {
    ...sampleReward,
    id: "6f1d0c52-0001-4d1a-9b7e-000000000009",
    title: "Highlight my message",
    cost: 100,
    backgroundColor: "#EBBCBA",
    userInputRequired: true,
  };
  const viewers = ["SlotFan", "BonusBuyer", "MaxWinMia", "WildCollector"];
  const inputs = ["Wanted Dead or a Wild", null, "Sweet Bonanza 1000 please", null];
  const sampleQueue = viewers.map((viewer, index) => {
    const reward = sampleRewards[index % 2 === 0 ? 0 : 1] ?? outsideReward;
    return {
      id: `9d3e7b10-0002-4c2f-8a61-00000000000${index + 1}`,
      rewardId: reward.id,
      rewardTitle: reward.title,
      rewardCost: reward.cost,
      userLogin: viewer.toLowerCase(),
      userName: viewer,
      input: inputs[index] ?? null,
      redeemedAt: new Date(Date.parse("2026-11-10T11:52:00.000Z") + index * 120_000).toISOString(),
    };
  });
  const rewards = createOwnerRewards({
    account: ownerAccount,
    source: {
      rewards: async (_account, manageableOnly) =>
        LedgerResult.ok(manageableOnly ? [...sampleRewards] : [outsideReward, ...sampleRewards]),
      redemptions: async (_account, rewardId) =>
        LedgerResult.ok({
          redemptions: sampleQueue.filter((item) => item.rewardId === rewardId),
          cursor: null,
        }),
      create: async () => LedgerResult.error("request_failed", "Not in the fixture."),
      update: async () => LedgerResult.error("request_failed", "Not in the fixture."),
      remove: async () => LedgerResult.error("request_failed", "Not in the fixture."),
      resolve: async () => LedgerResult.error("request_failed", "Not in the fixture."),
    },
  });
  await rewards.resync();
  const stream = createOwnerStream({
    activity,
    session,
    rewards,
    source: {
      channel: async () =>
        LedgerResult.ok({
          login: "sampleviewer",
          name: "SampleViewer",
          info: {
            title: "Saturday bonus hunt",
            category: { id: "498566", name: "Slots" },
            tags: ["English", "Slots", "BonusHunt"],
            language: "en",
            labels: ["Gambling"],
            brandedContent: false,
          },
          offlineImageUrl:
            "https://static-cdn.jtvnw.net/jtv_user_pictures/sampleviewer-channel_offline_image-1920x1080.png",
        }),
      live: async () =>
        LedgerResult.ok({
          kind: "live",
          viewers: 128,
          startedAt: "2026-11-10T10:30:00Z",
          thumbnailUrl:
            "https://static-cdn.jtvnw.net/previews-ttv/live_user_sampleviewer-320x180.jpg",
          previewUrl:
            "https://static-cdn.jtvnw.net/previews-ttv/live_user_sampleviewer-640x360.jpg",
        }),
      followers: async () => LedgerResult.ok(5120),
      subscribers: async () => LedgerResult.ok({ total: 42, points: 51 }),
      poll: async () =>
        LedgerResult.ok({
          id: "poll-1",
          title: "Which slot next?",
          status: "ACTIVE",
          choices: [
            { id: "a", title: "Gates of Olympus", votes: 34 },
            { id: "b", title: "Sweet Bonanza", votes: 21 },
            { id: "c", title: "Wanted Dead or a Wild", votes: 9 },
          ],
          durationSeconds: 120,
          startedAt: "2026-11-10T11:59:00.000Z",
          endedAt: null,
        }),
      prediction: async () =>
        LedgerResult.ok({
          id: "prediction-1",
          title: "Does the hunt profit?",
          status: "LOCKED",
          winningOutcomeId: null,
          outcomes: [
            { id: "yes", title: "Profit", color: "BLUE", users: 18, points: 42_500 },
            { id: "no", title: "Loss", color: "PINK", users: 27, points: 61_200 },
          ],
          windowSeconds: 300,
          createdAt: "2026-11-10T11:40:00.000Z",
          lockedAt: "2026-11-10T11:45:00.000Z",
          endedAt: null,
        }),
      ads: async () =>
        LedgerResult.ok({
          nextAdAt: "2026-11-10T12:14:00.000Z",
          lastAdAt: "2026-11-10T11:44:00.000Z",
          durationSeconds: 90,
          prerollFreeSeconds: 1260,
          snoozeCount: 2,
          snoozeRefreshAt: "2026-11-10T12:44:00.000Z",
        }),
      goals: async () =>
        LedgerResult.ok(
          TwitchStreamGoals.ordered([
            TwitchStreamGoals.from({
              id: "goal-followers",
              type: "follower",
              description: "Road to 6k",
              current: 5120,
              target: 6000,
              startedAt: "2026-11-01T18:00:00Z",
            }),
            TwitchStreamGoals.from({
              id: "goal-subs",
              type: "subscription_count",
              description: "",
              current: 42,
              target: 50,
              startedAt: "2026-11-05T18:00:00Z",
            }),
          ]),
        ),
      categories: async () => LedgerResult.ok([]),
      act: async () => LedgerResult.ok({ message: "Done.", url: null }),
    },
    account: ownerAccount,
    now: () => now().getTime(),
  });
  const streamDatabase = createLocalLedger(":memory:");
  try {
    const streamApp = createLedgerApi({
      ledger: streamDatabase.ledger,
      fx: streamDatabase.fx,
      fxSource: { load: async () => LedgerResult.ok([]) },
      now,
      resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
      stream,
    });
    await write(
      "stream-snapshot",
      twitchStreamSnapshotSchema,
      twitchStreamSnapshotSchema.parse(await (await streamApp.request("/api/stream")).json()),
    );
    await write(
      "stream-rewards",
      twitchRewardsSchema,
      twitchRewardsSchema.parse(await (await streamApp.request("/api/stream/rewards")).json()),
    );
  } finally {
    streamDatabase.close();
  }
}
/** A whisper sender in the fixture. */
const whisperUser = (userId: string, login: string, name: string): TwitchWhisperUser => ({
  userId: twitchUserIdSchema.parse(userId),
  login,
  name,
});
// The owner's whispers, through the real routes and inbox; Twitch's side is a fixed sample.
{
  const scopes = [...TwitchWhispers.requestedScopes];
  const deliver: ((whisper: TwitchWhisperReceived) => void)[] = [];
  let clock = Date.parse("2026-11-10T11:52:00.000Z");
  let ids = 0;
  const whispers = createOwnerWhispers({
    account: async () =>
      LedgerResult.ok({
        identity: {
          userId: ownerId,
          actor: LedgerActor.owner,
          login: "sampleviewer",
          scopes,
          expiresInSeconds: 3600,
        },
        tokens: { accessToken: "fixture", refreshToken: "fixture" },
        account: {
          userId: ownerId,
          login: "sampleviewer",
          scopes,
          expiresAt: now().getTime() + 3_600_000,
          validatedAt: now().getTime(),
          revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
          tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
        },
      }),
    events: {
      connect(input) {
        deliver.push(input.onWhisper);
        input.onState({ kind: "live" });
        return { close: async () => undefined };
      },
    },
    source: {
      user: async () =>
        LedgerResult.ok({
          userId: twitchUserIdSchema.parse("2002"),
          login: "slotfan",
          name: "SlotFan",
        }),
      send: async () => LedgerResult.ok(undefined),
    },
    now: () => clock,
    id: () => `0b8f6a2c-5d1e-4c3f-9a7b-${String(++ids).padStart(12, "0")}`,
  });
  const whisperDatabase = createLocalLedger(":memory:");
  try {
    const app = createLedgerApi({
      ledger: whisperDatabase.ledger,
      fx: whisperDatabase.fx,
      fxSource: { load: async () => LedgerResult.ok([]) },
      now,
      resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
      whispers,
    });
    await app.request("/api/whispers");
    const receive = (id: string, from: TwitchWhisperUser, text: string) => {
      for (const onWhisper of deliver)
        onWhisper({ id, from, to: ownerId, text, at: new Date(clock).toISOString() });
      clock += 60_000;
    };
    const fan = whisperUser("2002", "slotfan", "SlotFan");
    receive(
      "w-1",
      whisperUser("2003", "bonusbuyer", "BonusBuyer"),
      "Can you open Sweet Bonanza next?",
    );
    receive("w-2", fan, "Hey! Loved the last hunt");
    await app.request(
      "/api/whispers",
      post(JSON.stringify({ to: { kind: "user", userId: "2002" }, text: "Thank you! Back at 8." })),
    );
    clock += 60_000;
    receive("w-3", fan, "Will you do a 1000x challenge?");
    receive("w-4", whisperUser("2004", "maxwinmia", "MaxWinMia"), "gg on that max win");
    await write(
      "whisper-inbox",
      twitchWhisperInboxSchema,
      twitchWhisperInboxSchema.parse(await (await app.request("/api/whispers")).json()),
    );
    await write(
      "whisper-conversation",
      twitchWhisperConversationSchema,
      twitchWhisperConversationSchema.parse(await (await app.request("/api/whispers/2002")).json()),
    );
  } finally {
    whisperDatabase.close();
  }
}
{
  // User cards from the card service: a VIP subscriber and a moderator in the owner's channel, and a viewer in a
  // channel the owner does not moderate.
  const scopes = [...TwitchUserCard.requestedScopes];
  const owner: TwitchAuthorizedAccount = {
    identity: {
      userId: ownerId,
      actor: LedgerActor.owner,
      login: "sampleviewer",
      scopes,
      expiresInSeconds: 3600,
    },
    tokens: { accessToken: "fixture", refreshToken: "fixture" },
    account: {
      userId: ownerId,
      login: "sampleviewer",
      scopes,
      expiresAt: now().getTime() + 3_600_000,
      validatedAt: now().getTime(),
      revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
      tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
    },
  };
  const moderatorId = twitchUserIdSchema.parse("5005");
  const viewerId = twitchUserIdSchema.parse("3003");
  const elsewhere = twitchUserIdSchema.parse("4004");
  const cards = createTwitchUserCardService({
    source: {
      async profile(_, userId) {
        const [login, displayName, createdAt] =
          userId === moderatorId
            ? ["crewmod", "CrewMod", "2017-06-21T18:30:00Z"]
            : ["viewer", "Viewer", "2020-03-03T10:00:00Z"];
        return LedgerResult.ok({
          login,
          displayName,
          profileImageUrl: `https://static-cdn.jtvnw.net/jtv_user_pictures/${login}-profile_image-300x300.png`,
          createdAt,
          broadcasterType: userId === moderatorId ? "affiliate" : "none",
        });
      },
      follow: async (_, __, userId) =>
        LedgerResult.ok({
          kind: "following",
          since: userId === moderatorId ? "2019-01-12T20:00:00Z" : "2024-03-03T19:12:00Z",
        }),
      subscription: async (_, userId) =>
        LedgerResult.ok(
          userId === moderatorId
            ? {
                tier: "tier_1",
                gifter: {
                  kind: "user",
                  userId: twitchUserIdSchema.parse("6006"),
                  login: "slotfan",
                  name: "SlotFan",
                },
              }
            : { tier: "tier_1", gifter: null },
        ),
      moderator: async (_, userId) => LedgerResult.ok(userId === moderatorId),
      vip: async (_, userId) => LedgerResult.ok(userId === viewerId),
      ban: async (_, userId) =>
        LedgerResult.ok(
          userId === viewerId
            ? {
                kind: "timed_out",
                since: "2026-11-10T11:58:00Z",
                until: "2026-11-10T12:08:00Z",
                reason: "Caps spam",
                moderator: "CrewMod",
              }
            : { kind: "none" },
        ),
    },
    role: async (_, channel) => LedgerResult.ok(channel === ownerId ? "broadcaster" : "viewer"),
    now: () => now().getTime(),
  });
  const said = (channelId: string, userId: string, badges: TwitchChatMessage["badges"]) =>
    twitchChatMessageSchema.parse({
      id: `card-${channelId}-${userId}`,
      channelId,
      userId,
      name: "Viewer",
      login: "viewer",
      text: "gl on the hunt",
      color: "#ff7f50",
      badges,
      parts: [{ kind: "text", text: "gl on the hunt" }],
      reply: null,
      source: null,
      receivedAt: now().toISOString(),
    });
  await write(
    "user-card",
    twitchUserCardSchema,
    await cards.card(
      owner,
      ownerId,
      viewerId,
      said(ownerId, viewerId, [
        { setId: "vip", version: "1" },
        { setId: "subscriber", version: "12", months: 14 },
      ]),
      true,
    ),
  );
  await write(
    "user-card-mod",
    twitchUserCardSchema,
    await cards.card(
      owner,
      ownerId,
      moderatorId,
      said(ownerId, moderatorId, [
        { setId: "moderator", version: "1" },
        { setId: "subscriber", version: "3", months: 3 },
      ]),
      true,
    ),
  );
  await write(
    "user-card-viewer",
    twitchUserCardSchema,
    await cards.card(
      owner,
      elsewhere,
      viewerId,
      said(elsewhere, viewerId, [{ setId: "subscriber", version: "2024", months: 26 }]),
      true,
    ),
  );
}
/** A provider's image emote in the emote fixture; ids and art paths are samples. */
function sampleEmote(
  provider: ChatEmote["provider"],
  scope: ChatEmote["scope"],
  code: string,
  extra: {
    readonly overlay?: boolean;
    readonly animated?: boolean;
    readonly ownerId?: string;
  } = {},
): ChatEmote {
  const id = code.toLowerCase();
  const art = {
    twitch: (scale: string, motion: string) =>
      `https://static-cdn.jtvnw.net/emoticons/v2/${id}/${motion}/dark/${scale === "1" ? "1.0" : "2.0"}`,
    "7tv": (scale: string, motion: string) =>
      `https://cdn.7tv.app/emote/${id}/${scale}x${motion === "static" ? "_static" : ""}.webp`,
    bttv: (scale: string, motion: string) =>
      `https://cdn.betterttv.net/emote/${id}/${scale}x.${motion === "static" ? "png" : "webp"}`,
    ffz: (scale: string, motion: string) =>
      `https://cdn.frankerfacez.com/emote/${id}${motion === "static" ? "" : "/animated"}/${scale}`,
  }[provider];
  const motion = extra.animated ? "animated" : "static";
  return {
    provider,
    scope,
    id,
    code,
    hidden: false,
    animated: extra.animated ?? false,
    ownerId: extra.ownerId ?? null,
    render: {
      kind: "image",
      overlay: extra.overlay ?? false,
      image: {
        url: art("1", motion),
        staticUrl: art("1", "static"),
        largeUrl: art("2", motion),
        largeStaticUrl: art("2", "static"),
        width: 28,
        height: 28,
      },
    },
  };
}
// A channel's emotes through the real route and catalogue: the providers' answers are samples, BTTV's channel set fails.
{
  const emoteDatabase = createLocalLedger(":memory:");
  try {
    emoteDatabase.hostOwner.claim({
      userId: ownerId,
      login: "sampleviewer",
      revision: crypto.randomUUID(),
      scopes: ["user:read:emotes"],
      sealed: { nonce: "a".repeat(24), ciphertext: "b".repeat(64) },
    });
    const scopes = ["user:read:emotes"];
    const runtime = await createOwnerTwitchRuntime({
      clientId: "fixture-client",
      token: {
        account: async () =>
          LedgerResult.ok({
            identity: {
              userId: ownerId,
              actor: LedgerActor.owner,
              login: "sampleviewer",
              scopes,
              expiresInSeconds: 3600,
            },
            tokens: { accessToken: "fixture", refreshToken: "fixture" },
            account: {
              userId: ownerId,
              login: "sampleviewer",
              scopes,
              expiresAt: now().getTime() + 3_600_000,
              validatedAt: now().getTime(),
              revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
              tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
            },
          }),
        ownerId: () => LedgerResult.ok(ownerId),
      },
      roles: { role: async () => LedgerResult.ok("broadcaster") },
      roster: HostRoster.fromStores(emoteDatabase.hostOwner, emoteDatabase.hostMembers),
      hostOwner: emoteDatabase.hostOwner,
      hostMembers: emoteDatabase.hostMembers,
      giveawayStore: emoteDatabase.giveaways,
      callStore: emoteDatabase.calls,
      catalogStore: emoteDatabase.ledger.catalog,
      catalog: createGameCatalogService(emoteDatabase.ledger.catalog, null, now),
      hostWorkspaces: emoteDatabase.hostWorkspaces,
      chatWorkspaceStore: emoteDatabase.chatWorkspace,
      chatLogStore: emoteDatabase.chatLogs,
      now,
      chatSource: {
        connect: () => ({ update: () => undefined, close: () => undefined }),
      },
      channelSource: {
        resolve: async (_account, query) =>
          LedgerResult.ok(
            query.kind === "ids" && query.values.includes(twitchUserIdSchema.parse("4004"))
              ? [{ userId: twitchUserIdSchema.parse("4004"), login: "membera", name: "MemberA" }]
              : [],
          ),
      },
      emoteSource: {
        thirdParty: async (provider, channel) => {
          if (provider === "bttv" && channel !== null)
            return LedgerResult.error(
              "request_failed",
              "Emote metadata could not be loaded or validated. Chat stays readable; retry the provider refresh later.",
            );
          const sets = {
            "7tv": channel
              ? [
                  sampleEmote("7tv", "channel", "catJAM", { animated: true }),
                  sampleEmote("7tv", "channel", "RainTime", { overlay: true }),
                ]
              : [sampleEmote("7tv", "global", "EZ")],
            bttv: [sampleEmote("bttv", "global", "monkaS")],
            ffz: channel ? [sampleEmote("ffz", "channel", "LULW")] : [],
          };
          return LedgerResult.ok(sets[provider]);
        },
        native: async () =>
          LedgerResult.ok([
            sampleEmote("twitch", "user", "Kappa"),
            sampleEmote("twitch", "user", "memberaHype", { ownerId: "4004", animated: true }),
          ]),
      },
    });
    const app = createLedgerApi({
      ledger: emoteDatabase.ledger,
      fx: emoteDatabase.fx,
      fxSource: { load: async () => LedgerResult.ok([]) },
      now,
      resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
      ownerTwitch: runtime,
    });
    await write(
      "emote-set",
      ownerChatEmoteSetSchema,
      ownerChatEmoteSetSchema.parse(
        await (await app.request(`/api/chat/emotes/${ownerId}`)).json(),
      ),
    );
    await runtime.close();
  } finally {
    emoteDatabase.close();
  }
}
const failureBody = z.object({ error: ledgerFailureSchema });
await write(
  "failure",
  failureBody,
  failureBody.parse({
    error: { code: "access_denied", message: "Only the install's owner can sign the owner in." },
  }),
);
console.log("Wrote crates/stream-contract/tests/fixtures/");
