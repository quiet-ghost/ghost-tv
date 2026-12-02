import { sql } from "drizzle-orm";
import {
  check,
  index,
  integer,
  primaryKey,
  sqliteTable,
  text,
  uniqueIndex,
} from "drizzle-orm/sqlite-core";
import { currencySchema, rainbetCurrencyCodes } from "@ghost-stream/domain/bet-money.ts";

/** Customization and monitored channels survive reconnecting the same verified Twitch account. */
export const twitchChatPreferences = sqliteTable("twitch_chat_preferences", {
  actorId: text("actor_id").primaryKey(),
  revision: integer("revision").notNull(),
  payload: text("payload").notNull(),
});
export const twitchChatWatches = sqliteTable(
  "twitch_chat_watches",
  {
    actorId: text("actor_id").notNull(),
    channelId: text("channel_id").notNull(),
    payload: text("payload").notNull(),
    /** Tab order; `rowid` stays the order channels were added in, which the chat reader's budget follows. */
    position: integer("position").notNull().default(0),
  },
  (table) => [primaryKey({ columns: [table.actorId, table.channelId] })],
);
export const twitchChatLogState = sqliteTable("twitch_chat_log_state", {
  actorId: text("actor_id").primaryKey(),
  generation: integer("generation").notNull().default(0),
  messages: integer("messages").notNull().default(0),
  bytes: integer("bytes").notNull().default(0),
  gaps: integer("gaps").notNull().default(0),
  lastGapAt: text("last_gap_at"),
  blocked: integer("blocked").notNull().default(0),
});
export const twitchChatLogs = sqliteTable(
  "twitch_chat_logs",
  {
    id: integer("id").primaryKey({ autoIncrement: true }),
    actorId: text("actor_id").notNull(),
    channelId: text("channel_id").notNull(),
    messageId: text("message_id").notNull(),
    userId: text("user_id").notNull(),
    login: text("login").notNull(),
    receivedAt: text("received_at").notNull(),
    text: text("text").notNull(),
    payload: text("payload").notNull(),
    bytes: integer("bytes").notNull(),
  },
  (table) => [
    uniqueIndex("twitch_chat_logs_message").on(table.actorId, table.channelId, table.messageId),
    index("twitch_chat_logs_channel").on(table.actorId, table.channelId, table.id),
    index("twitch_chat_logs_user").on(table.actorId, table.userId, table.id),
    index("twitch_chat_logs_age").on(table.actorId, table.receivedAt),
  ],
);
export const twitchChatLogDeletions = sqliteTable(
  "twitch_chat_log_deletions",
  {
    channelId: text("channel_id").notNull(),
    messageId: text("message_id").notNull(),
    expiresAt: text("expires_at").notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.channelId, table.messageId] }),
    index("twitch_chat_log_deletions_age").on(table.expiresAt),
  ],
);

/** Giveaway control revisions stay independent of entry traffic; only one keyword pool is active per channel. */
export const giveawayPools = sqliteTable("giveaway_pools", {
  channelId: text("channel_id").primaryKey(),
  revision: integer("revision").notNull(),
  payload: text("payload").notNull(),
});
export const giveawayEntries = sqliteTable(
  "giveaway_entries",
  {
    channelId: text("channel_id").notNull(),
    userId: text("user_id").notNull(),
    name: text("name").notNull(),
    enteredAt: text("entered_at").notNull(),
    latestAt: text("latest_at").notNull(),
    latestId: text("latest_id").notNull(),
  },
  (table) => [primaryKey({ columns: [table.channelId, table.userId] })],
);
export const giveawayModeration = sqliteTable(
  "giveaway_moderation",
  {
    channelId: text("channel_id").notNull(),
    userId: text("user_id").notNull(),
    action: text("action").notNull(),
    at: text("at").notNull(),
    eventId: text("event_id").notNull(),
  },
  (table) => [primaryKey({ columns: [table.channelId, table.userId] })],
);
export const giveawayDraws = sqliteTable(
  "giveaway_draws",
  {
    channelId: text("channel_id").notNull(),
    id: text("id").notNull(),
    poolId: text("pool_id").notNull(),
    winnerId: text("winner_id").notNull(),
    drawnAt: text("drawn_at").notNull(),
    payload: text("payload").notNull(),
    summary: text("summary").notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.channelId, table.id] }),
    index("giveaway_draws_pool_winner").on(table.channelId, table.poolId, table.winnerId),
    index("giveaway_draws_history").on(table.channelId, table.drawnAt),
  ],
);
export const giveawayOperations = sqliteTable(
  "giveaway_operations",
  {
    channelId: text("channel_id").notNull(),
    id: text("id").notNull(),
    actorId: text("actor_id").notNull(),
    at: text("at").notNull(),
    request: text("request").notNull(),
    payload: text("payload").notNull(),
    announcement: text("announcement").notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.channelId, table.id] }),
    index("giveaway_operations_history").on(table.channelId, table.at),
  ],
);

/** Channel rounds retain ordering fences, aliases, collection state, and accepted/pending calls. */
export const gameCallPools = sqliteTable(
  "game_call_pools",
  {
    channelId: text("channel_id").primaryKey(),
    revision: integer("revision").notNull(),
    payload: text("payload").notNull(),
  },
  (table) => [check("game_call_pools_revision", sql`${table.revision} >= 0`)],
);

/** Draw receipts survive Clear and are idempotent within a broadcaster's namespace. */
export const gameCallDraws = sqliteTable(
  "game_call_draws",
  {
    channelId: text("channel_id").notNull(),
    operationId: text("operation_id").notNull(),
    drawnAt: text("drawn_at").notNull(),
    payload: text("payload").notNull(),
    summaryPayload: text("summary_payload").notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.channelId, table.operationId] }),
    index("game_call_draws_channel_date").on(table.channelId, table.drawnAt),
  ],
);

/** Twitch grants are encrypted before insertion; revisions guard refresh/revocation races. */
export const twitchAccounts = sqliteTable("twitch_accounts", {
  userId: text("user_id").primaryKey(),
  revision: text("revision").notNull(),
  payload: text("payload").notNull(),
});

/** At most one owner per install (`slot` is always 1); tokens are sealed before insertion and revisions guard refresh races. */
export const hostOwner = sqliteTable(
  "host_owner",
  {
    slot: integer("slot").primaryKey(),
    userId: text("user_id").notNull().unique(),
    revision: text("revision").notNull(),
    payload: text("payload").notNull(),
  },
  (table) => [check("host_owner_single", sql`${table.slot} = 1`)],
);

/** Paired members of this install; grant changes and revocation are conditional on `revision`. */
export const hostMembers = sqliteTable(
  "host_members",
  {
    userId: text("user_id").primaryKey(),
    revision: integer("revision").notNull(),
    payload: text("payload").notNull(),
  },
  (table) => [check("host_members_revision", sql`${table.revision} >= 0`)],
);

/** Other installs this device joined as a member; the session secret is sealed in the payload. */
export const hostWorkspaces = sqliteTable("host_workspaces", {
  id: text("id").primaryKey(),
  /** One workspace per host origin: joining it again replaces the old session. */
  origin: text("origin").notNull().unique(),
  payload: text("payload").notNull(),
});

/** Hosting consent, enablement and the stable tunnel route (one row). */
export const hostRemote = sqliteTable("host_remote", {
  slot: integer("slot").primaryKey(),
  payload: text("payload").notNull(),
});

/** The owner's install preferences (one row); absent means never saved. Changes are conditional on `revision`. */
export const hostPreferences = sqliteTable(
  "host_preferences",
  {
    slot: integer("slot").primaryKey(),
    revision: integer("revision").notNull(),
    payload: text("payload").notNull(),
  },
  (table) => [check("host_preferences_revision", sql`${table.revision} > 0`)],
);

/** The OBS WebSocket connection (one row); the password is sealed under the device keyring key. */
export const obsConnection = sqliteTable("obs_connection", {
  slot: integer("slot").primaryKey(),
  payload: text("payload").notNull(),
});

/** Pending single-use invites; only the code's SHA-256 digest is stored. */
export const hostInvites = sqliteTable(
  "host_invites",
  {
    id: text("id").primaryKey(),
    codeDigest: text("code_digest").notNull().unique(),
    expiresAt: integer("expires_at").notNull(),
    payload: text("payload").notNull(),
  },
  (table) => [index("host_invites_expiry").on(table.expiresAt)],
);

/** Member sessions on the remote listener; revoking the member deletes them in the same statement. */
export const hostSessions = sqliteTable(
  "host_sessions",
  {
    digest: text("digest").primaryKey(),
    userId: text("user_id")
      .notNull()
      .references(() => hostMembers.userId, { onDelete: "cascade" }),
    createdAt: integer("created_at").notNull(),
    lastSeenAt: integer("last_seen_at").notNull(),
  },
  (table) => [index("host_sessions_user").on(table.userId)],
);

/** Browser cookies remain opaque; only SHA-256 digests are persisted and revocation cascades. */
export const twitchSessions = sqliteTable(
  "twitch_sessions",
  {
    digest: text("digest").primaryKey(),
    userId: text("user_id")
      .notNull()
      .references(() => twitchAccounts.userId, { onDelete: "cascade" }),
    expiresAt: integer("expires_at").notNull(),
  },
  (table) => [index("twitch_sessions_user").on(table.userId)],
);

/** One recoverable, revocable browser source per owner; hunt selection changes atomically with hunts. */
export const huntOverlays = sqliteTable(
  "hunt_overlays",
  {
    ownerId: text("owner_id").primaryKey(),
    revision: integer("revision").notNull(),
    targetHuntId: text("target_hunt_id"),
    settingsPayload: text("settings_payload").notNull(),
    tokenDigest: text("token_digest").unique(),
    credentialPayload: text("credential_payload"),
  },
  (table) => [
    check("hunt_overlays_revision", sql`${table.revision} >= 0`),
    check(
      "hunt_overlays_credential",
      sql`(${table.tokenDigest} IS NULL) = (${table.credentialPayload} IS NULL)`,
    ),
  ],
);

/** Public slot inventory contains no account data or imported bet records. */
export const huntGameCatalog = sqliteTable("hunt_game_catalog", {
  slug: text("slug").primaryKey(),
  gamePayload: text("game_payload"),
  listed: integer("listed").notNull(),
  seenAt: text("seen_at").notNull(),
});

/** Owner-scoped bonus hunt snapshots are independent from imported gaming records. */
export const bonusHunts = sqliteTable(
  "bonus_hunts",
  {
    ownerId: text("owner_id").notNull(),
    id: text("id").notNull(),
    status: text("status").notNull(),
    createdAt: text("created_at").notNull(),
    revision: integer("revision").notNull(),
    payload: text("payload").notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.ownerId, table.id] }),
    index("bonus_hunts_owner_date").on(table.ownerId, table.createdAt),
    check(
      "bonus_hunts_status",
      sql`${table.status} in ('collecting','opening','completed','archived')`,
    ),
    check("bonus_hunts_revision", sql`${table.revision} >= 0`),
  ],
);

/** Wallet payloads preserve validated decimal text; IDs share an owner-scoped namespace. */
export const walletTransactions = sqliteTable(
  "wallet_transactions",
  {
    ownerId: text("owner_id").notNull(),
    id: text("id").notNull(),
    payload: text("payload").notNull(),
  },
  (table) => [primaryKey({ columns: [table.ownerId, table.id] })],
);
export const walletSettings = sqliteTable("wallet_settings", {
  ownerId: text("owner_id").primaryKey(),
  payload: text("payload").notNull(),
});
export const walletImports = sqliteTable(
  "wallet_imports",
  {
    ownerId: text("owner_id").notNull(),
    hash: text("hash").notNull(),
    kind: text("kind").notNull(),
    filename: text("filename").notNull(),
    importedAt: text("imported_at").notNull(),
    payload: text("payload").notNull(),
  },
  (table) => [primaryKey({ columns: [table.ownerId, table.hash, table.kind] })],
);
export const walletRevisions = sqliteTable("wallet_revisions", {
  ownerId: text("owner_id").notNull(),
  id: text("id").notNull(),
  importedAt: text("imported_at").notNull(),
  payload: text("payload").notNull(),
});

/** SQLite/D1-compatible schema; money uses checked integer units, never SQL REAL. */
export const ledgerBets = sqliteTable(
  "bets",
  {
    ownerId: text("owner_id").notNull(),
    id: text("id").notNull(),
    game: text("game").notNull(),
    provider: text("provider").notNull(),
    amountUnits: integer("amount_units").notNull(),
    payoutUnits: integer("payout_units").notNull(),
    multiplier: text("multiplier").notNull(),
    currency: text("currency", { enum: rainbetCurrencyCodes }).notNull(),
    status: text("status", { enum: ["complete", "pending", "rollback"] }).notNull(),
    createdAt: text("created_at").notNull(),
    updatedAt: text("updated_at").notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.ownerId, table.id] }),
    index("bets_owner_currency_date").on(table.ownerId, table.currency, table.createdAt),
    index("bets_owner_game_date").on(table.ownerId, table.provider, table.game, table.createdAt),
    index("bets_owner_date").on(table.ownerId, table.createdAt),
    check(
      "bets_positive_stake",
      sql`${table.amountUnits} > 0 and ${table.amountUnits} <= 9007199254740991`,
    ),
    check(
      "bets_nonnegative_payout",
      sql`${table.payoutUnits} >= 0 and ${table.payoutUnits} <= 9007199254740991`,
    ),
    check("bets_known_status", sql`${table.status} in ('complete', 'pending', 'rollback')`),
    check(
      "bets_known_currency",
      sql`${table.currency} in (${sql.raw(currencySchema.options.map((currency) => `'${currency}'`).join(", "))})`,
    ),
  ],
);

/** Audit metadata stays small enough for D1 rows; raw uploads are not embedded here. */
export const ledgerImports = sqliteTable(
  "imports",
  {
    ownerId: text("owner_id").notNull(),
    hash: text("hash").notNull(),
    filename: text("filename").notNull(),
    importedAt: text("imported_at").notNull(),
    summaryJson: text("summary_json").notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.ownerId, table.hash] }),
    index("imports_owner_date").on(table.ownerId, table.importedAt),
  ],
);

/** Public reference quotes are cached separately from private account data. */
export const ledgerFxQuotes = sqliteTable(
  "fx_quotes",
  {
    provider: text("provider").notNull(),
    date: text("date").notNull(),
    currency: text("currency").notNull(),
    usdRate: text("usd_rate").notNull(),
    fetchedAt: text("fetched_at").notNull(),
  },
  (table) => [primaryKey({ columns: [table.provider, table.date, table.currency] })],
);
