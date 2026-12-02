import { z } from "zod";
import { LedgerResult } from "../../ledger-result.ts";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth.ts";
import { twitchUserIdSchema } from "../auth/twitch-identity.ts";
import type { TwitchUserId } from "../auth/twitch-identity.ts";
import { chatChannelLoginSchema } from "../chat/chat-workspace.ts";

/**
 * What the owner's whisper inbox keeps, in memory only: the latest conversations, each with its latest messages, each
 * message clipped. Twitch's own send limits are checked before asking it.
 */
export const twitchWhisperLimits = {
  conversations: 50,
  messages: 100,
  /** Twitch accepts 500 characters to someone who has not whispered the sender before. */
  characters: 500,
  sendsPerSecond: 3,
  sendsPerMinute: 100,
} as const;

export const twitchWhisperUserSchema = z.object({
  userId: twitchUserIdSchema,
  login: chatChannelLoginSchema,
  name: z.string().min(1).max(100),
});
export type TwitchWhisperUser = z.infer<typeof twitchWhisperUserSchema>;

export const twitchWhisperDirectionSchema = z.enum(["received", "sent"]);
export const twitchWhisperMessageSchema = z.object({
  id: z.string().min(1).max(160),
  direction: twitchWhisperDirectionSchema,
  /** At most `characters` code points; a surrogate pair counts once, so the UTF-16 length may be up to twice that. */
  text: z.string().max(twitchWhisperLimits.characters * 2),
  /** Whether the received text was longer and only its start is kept. */
  clipped: z.boolean(),
  at: z.iso.datetime(),
});
export type TwitchWhisperMessage = z.infer<typeof twitchWhisperMessageSchema>;

const count = z.number().int().nonnegative();
export const twitchWhisperSummarySchema = z.object({
  user: twitchWhisperUserSchema,
  last: twitchWhisperMessageSchema,
  /** Received messages since the owner last read or replied. */
  unread: count,
  /** Bumped by every change to this conversation, so a client knows when to read it again. */
  revision: count,
});
export type TwitchWhisperSummary = z.infer<typeof twitchWhisperSummarySchema>;

export const twitchWhisperConversationSchema = z.object({
  user: twitchWhisperUserSchema,
  /** Oldest first. */
  messages: z.array(twitchWhisperMessageSchema).max(twitchWhisperLimits.messages),
  unread: count,
  revision: count,
  /** Whether older messages were dropped to keep the latest `messages`. */
  earlier: z.boolean(),
});
export type TwitchWhisperConversation = z.infer<typeof twitchWhisperConversationSchema>;

/** Whether new whispers are arriving: `interrupted` may have missed some while Twitch reconnected. */
export const twitchWhisperReceivingSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("connecting") }),
  z.object({ kind: z.literal("live") }),
  z.object({ kind: z.literal("interrupted"), message: z.string() }),
  z.object({ kind: z.literal("unavailable"), message: z.string() }),
]);
export type TwitchWhisperReceiving = z.infer<typeof twitchWhisperReceivingSchema>;

export const twitchWhisperInboxSchema = z.object({
  /** Most recent activity first. */
  conversations: z.array(twitchWhisperSummarySchema).max(twitchWhisperLimits.conversations),
  unread: count,
  receiving: twitchWhisperReceivingSchema,
  /** Whether the owner's grant allows sending (`user:manage:whispers`). */
  canSend: z.boolean(),
  missingScopes: z.array(z.string()).max(10),
  /** Bumped by every change to the inbox. */
  revision: count,
});
export type TwitchWhisperInbox = z.infer<typeof twitchWhisperInboxSchema>;

export const twitchWhisperRecipientSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("login"), login: chatChannelLoginSchema }),
  /** Someone already in the inbox. */
  z.object({ kind: z.literal("user"), userId: twitchUserIdSchema }),
]);
export type TwitchWhisperRecipient = z.infer<typeof twitchWhisperRecipientSchema>;

export const twitchWhisperSendSchema = z.object({
  to: twitchWhisperRecipientSchema,
  text: z
    .string()
    .trim()
    .min(1, "Type a message")
    .max(
      twitchWhisperLimits.characters,
      `Whispers are limited to ${twitchWhisperLimits.characters} characters`,
    ),
});
export type TwitchWhisperSend = z.infer<typeof twitchWhisperSendSchema>;

/** A whisper Twitch delivered to `to`, already parsed. */
export type TwitchWhisperReceived = {
  readonly id: string;
  readonly from: TwitchWhisperUser;
  readonly to: TwitchUserId;
  readonly text: string;
  readonly at: string;
};

/** The EventSub consumer's view of its subscription. */
export type TwitchWhisperEventState =
  | { readonly kind: "connecting" }
  | { readonly kind: "live" }
  | { readonly kind: "gap" }
  | { readonly kind: "unavailable" };

/** `user.whisper.message` for the owner, with the owner's own token. */
export type TwitchWhisperEventSource = {
  connect(input: {
    readonly userId: TwitchUserId;
    readonly token: (force: boolean) => Promise<LedgerResult<string>>;
    readonly onState: (state: TwitchWhisperEventState) => void;
    readonly onWhisper: (whisper: TwitchWhisperReceived) => void;
  }): { close(): Promise<void> };
};

/** Helix: a user by login, and Send Whisper. A send is never retried; an unconfirmed one says so. */
export type TwitchWhisperSource = {
  user(account: TwitchAuthorizedAccount, login: string): Promise<LedgerResult<TwitchWhisperUser>>;
  send(
    account: TwitchAuthorizedAccount,
    to: TwitchUserId,
    text: string,
  ): Promise<LedgerResult<void>>;
};

const readScopes: readonly string[] = ["user:read:whispers", "user:manage:whispers"];
const sendScope = "user:manage:whispers";
const requestedScopes: readonly string[] = [sendScope];

/** The first `limit` code points of `text`, and whether anything was cut. */
function clip(text: string, limit: number): { readonly text: string; readonly clipped: boolean } {
  const points = Array.from(text);
  return points.length > limit
    ? { text: points.slice(0, limit).join(""), clipped: true }
    : { text, clipped: false };
}

type Conversation = {
  user: TwitchWhisperUser;
  messages: TwitchWhisperMessage[];
  unread: number;
  revision: number;
  earlier: boolean;
};

/** How many conversations, and messages in each, the inbox keeps. */
export type TwitchWhisperLogLimits = { readonly conversations: number; readonly messages: number };

const view = (conversation: Conversation): TwitchWhisperConversation => ({
  user: conversation.user,
  messages: [...conversation.messages],
  unread: conversation.unread,
  revision: conversation.revision,
  earlier: conversation.earlier,
});

/**
 * The bounded in-memory inbox for one owner. Conversations are kept in activity order (a `Map` re-inserted on each
 * message); the least recently active one is dropped past `conversations`.
 */
export function createTwitchWhisperLog(limits: TwitchWhisperLogLimits = twitchWhisperLimits) {
  let owner: TwitchUserId | null = null;
  const conversations = new Map<TwitchUserId, Conversation>();
  let revision = 0;
  return {
    owner: () => owner,
    revision: () => revision,
    /** Bumps the inbox revision for a change outside the conversations (receiving state, grant). */
    touch() {
      revision += 1;
    },
    /** Starts over for `next`: another owner's whispers are never shown. */
    reset(next: TwitchUserId) {
      owner = next;
      conversations.clear();
      revision += 1;
    },
    /** Adds a message; `false` when it is already kept (Twitch delivers an event again after a reconnect). */
    add(user: TwitchWhisperUser, message: TwitchWhisperMessage): boolean {
      const known = conversations.get(user.userId);
      if (known?.messages.some((kept) => kept.id === message.id)) return false;
      const conversation = known ?? {
        user,
        messages: [],
        unread: 0,
        revision: 0,
        earlier: false,
      };
      conversation.user = user;
      conversation.messages.push(message);
      if (conversation.messages.length > limits.messages) {
        conversation.messages.splice(0, conversation.messages.length - limits.messages);
        conversation.earlier = true;
      }
      // Replying is reading.
      conversation.unread = message.direction === "received" ? conversation.unread + 1 : 0;
      conversation.revision += 1;
      conversations.delete(user.userId);
      conversations.set(user.userId, conversation);
      while (conversations.size > limits.conversations) {
        const oldest = conversations.keys().next();
        if (oldest.done) break;
        conversations.delete(oldest.value);
      }
      revision += 1;
      return true;
    },
    read(userId: TwitchUserId): TwitchWhisperConversation | null {
      const conversation = conversations.get(userId);
      if (!conversation) return null;
      if (conversation.unread > 0) {
        conversation.unread = 0;
        conversation.revision += 1;
        revision += 1;
      }
      return view(conversation);
    },
    conversation(userId: TwitchUserId): TwitchWhisperConversation | null {
      const conversation = conversations.get(userId);
      return conversation ? view(conversation) : null;
    },
    byLogin(login: string): TwitchWhisperUser | null {
      for (const conversation of conversations.values())
        if (conversation.user.login === login) return conversation.user;
      return null;
    },
    summaries(): TwitchWhisperSummary[] {
      return [...conversations.values()].toReversed().flatMap((conversation) => {
        const last = conversation.messages.at(-1);
        return last
          ? [
              {
                user: conversation.user,
                last,
                unread: conversation.unread,
                revision: conversation.revision,
              },
            ]
          : [];
      });
    },
  };
}
export type TwitchWhisperLog = ReturnType<typeof createTwitchWhisperLog>;

export const TwitchWhispers = {
  /** Requested with the owner's other tools: managing whispers covers receiving and sending them. */
  requestedScopes,
  /** The owner-facing name of what `scope` unlocks, or `null` for a scope outside whispers. */
  feature: (scope: string): string | null => (readScopes.includes(scope) ? "whispers" : null),
  canRead: (scopes: readonly string[]) => readScopes.some((scope) => scopes.includes(scope)),
  canSend: (scopes: readonly string[]) => scopes.includes(sendScope),
  clip,
} as const;

const notKept =
  "That conversation is no longer kept (only the latest 50 are). Start a new whisper by login; nothing was sent.";
const missingRead =
  "Your Twitch sign-in does not allow reading whispers. Sign in again (Settings → Twitch account) to grant whispers.";
const missingSend =
  "Your Twitch sign-in does not allow sending whispers. Sign in again (Settings → Twitch account) to grant whispers; nothing was sent.";

/** How often the receiver re-checks the owner's grant when it is not live (a new sign-in may have granted it). */
export const twitchWhisperRecheckMs = 30_000;

/**
 * The owner's whispers: received over the owner's shared EventSub session (`user.whisper.message`), sent with Helix,
 * kept in memory only (a restart starts empty). Sends go one at a time within Twitch's rate limits and are never
 * retried: a send Twitch did not confirm is reported, not recorded and not resent.
 */
export function createOwnerWhispers(dependencies: {
  readonly account: (force: boolean) => Promise<LedgerResult<TwitchAuthorizedAccount>>;
  readonly events: TwitchWhisperEventSource;
  readonly source: TwitchWhisperSource;
  readonly now: () => number;
  readonly id: () => string;
  readonly log?: TwitchWhisperLog;
}) {
  const { account, events, source, now, id } = dependencies;
  const log = dependencies.log ?? createTwitchWhisperLog();
  let receiving: TwitchWhisperReceiving = {
    kind: "unavailable",
    message: "Sign in with Twitch to receive whispers.",
  };
  let scopes: readonly string[] = [];
  let connection: {
    readonly owner: TwitchUserId;
    readonly generation: number;
    readonly handle: { close(): Promise<void> };
  } | null = null;
  let generation = 0;
  let sending = false;
  let attempts: number[] = [];
  let closed = false;

  const setReceiving = (next: TwitchWhisperReceiving) => {
    if (JSON.stringify(next) === JSON.stringify(receiving)) return;
    receiving = next;
    log.touch();
  };
  const disconnect = () => {
    const current = connection;
    connection = null;
    generation += 1;
    return current ? current.handle.close() : Promise.resolve();
  };

  /** The owner's account, with the receiver attached for exactly that owner while their grant allows it. */
  async function ensure(): Promise<LedgerResult<TwitchAuthorizedAccount>> {
    const authorized = await account(false);
    if (closed) return LedgerResult.error("storage_unavailable", "The service is stopping.");
    if (!authorized.ok) {
      // A running receiver refreshes its own token; a failed read here (Twitch briefly unreachable) leaves it be.
      if (!connection) setReceiving({ kind: "unavailable", message: authorized.error.message });
      return authorized;
    }
    const owner = authorized.value.identity.userId;
    const granted = authorized.value.account.scopes;
    if (granted.join(" ") !== scopes.join(" ")) {
      scopes = granted;
      log.touch();
    }
    if (log.owner() !== owner) {
      void disconnect();
      log.reset(owner);
    }
    if (!TwitchWhispers.canRead(granted)) {
      void disconnect();
      setReceiving({ kind: "unavailable", message: missingRead });
      return authorized;
    }
    if (connection?.owner === owner) return authorized;
    void disconnect();
    const current = generation;
    setReceiving({ kind: "connecting" });
    const handle = events.connect({
      userId: owner,
      async token(force) {
        const refreshed = await account(force);
        return refreshed.ok ? LedgerResult.ok(refreshed.value.tokens.accessToken) : refreshed;
      },
      onState(state) {
        if (current !== generation) return;
        setReceiving(
          state.kind === "gap"
            ? {
                kind: "interrupted",
                message:
                  "Twitch's connection dropped; whispers sent meanwhile may be missing. Reconnecting…",
              }
            : state.kind === "unavailable"
              ? {
                  kind: "unavailable",
                  message:
                    "Twitch would not deliver whispers to ghost-stream. Sign in again (Settings → Twitch account); retrying.",
                }
              : state,
        );
      },
      onWhisper(whisper) {
        if (current !== generation || whisper.to !== owner || whisper.from.userId === owner) return;
        const kept = clip(whisper.text, twitchWhisperLimits.characters);
        log.add(whisper.from, {
          id: whisper.id,
          direction: "received",
          text: kept.text,
          clipped: kept.clipped,
          at: whisper.at,
        });
      },
    });
    connection = { owner, generation: current, handle };
    return authorized;
  }

  const missingScopes = () =>
    TwitchWhispers.requestedScopes.filter((scope) => !scopes.includes(scope));

  async function conversation(
    userId: TwitchUserId,
  ): Promise<LedgerResult<TwitchWhisperConversation>> {
    const authorized = await ensure();
    if (!authorized.ok) return authorized;
    const found = log.conversation(userId);
    return found ? LedgerResult.ok(found) : LedgerResult.error("not_found", notKept);
  }

  /** Who `to` names: someone in the inbox, or a Twitch user found by login. */
  async function recipient(
    authorized: TwitchAuthorizedAccount,
    to: TwitchWhisperRecipient,
  ): Promise<LedgerResult<TwitchWhisperUser>> {
    if (to.kind === "user") {
      const known = log.conversation(to.userId);
      return known ? LedgerResult.ok(known.user) : LedgerResult.error("not_found", notKept);
    }
    const known = log.byLogin(to.login);
    return known ? LedgerResult.ok(known) : source.user(authorized, to.login);
  }

  /** Twitch's limits (3 a second, 100 a minute), counted over every request sent, confirmed or not. */
  function limited(at: number): boolean {
    attempts = attempts.filter((sent) => sent > at - 60_000);
    const lastSecond = attempts.filter((sent) => sent > at - 1000).length;
    return (
      lastSecond >= twitchWhisperLimits.sendsPerSecond ||
      attempts.length >= twitchWhisperLimits.sendsPerMinute
    );
  }

  return {
    /** The inbox, attaching the receiver first when it is not running for this owner. */
    async inbox(): Promise<LedgerResult<TwitchWhisperInbox>> {
      const authorized = await ensure();
      if (!authorized.ok) return authorized;
      const conversations = log.summaries();
      return LedgerResult.ok({
        conversations,
        unread: conversations.reduce((total, entry) => total + entry.unread, 0),
        receiving,
        canSend: TwitchWhispers.canSend(scopes),
        missingScopes: missingScopes(),
        revision: log.revision(),
      });
    },
    conversation,
    /** Marks a conversation read. */
    async read(userId: TwitchUserId): Promise<LedgerResult<TwitchWhisperConversation>> {
      const authorized = await ensure();
      if (!authorized.ok) return authorized;
      const found = log.read(userId);
      return found ? LedgerResult.ok(found) : LedgerResult.error("not_found", notKept);
    },
    async send(input: TwitchWhisperSend): Promise<LedgerResult<TwitchWhisperConversation>> {
      if (sending)
        return LedgerResult.error(
          "invalid_input",
          "Another whisper is still waiting for Twitch. Wait for it to finish; this one was not sent.",
        );
      sending = true;
      try {
        const authorized = await ensure();
        if (!authorized.ok) return authorized;
        if (!TwitchWhispers.canSend(authorized.value.account.scopes))
          return LedgerResult.error("access_denied", missingSend);
        const to = await recipient(authorized.value, input.to);
        if (!to.ok) return to;
        if (to.value.userId === authorized.value.identity.userId)
          return LedgerResult.error(
            "invalid_input",
            "You cannot whisper yourself. Choose someone else; nothing was sent.",
          );
        const at = now();
        if (limited(at))
          return LedgerResult.error(
            "twitch_rate_limited",
            "Twitch allows 3 whispers a second and 100 a minute. Wait a moment; this one was not sent.",
          );
        attempts.push(at);
        const sent = await source.send(authorized.value, to.value.userId, input.text);
        if (!sent.ok) return sent;
        log.add(to.value, {
          id: `sent:${id()}`,
          direction: "sent",
          text: input.text,
          clipped: false,
          at: new Date(now()).toISOString(),
        });
        const shown = log.conversation(to.value.userId);
        return shown ? LedgerResult.ok(shown) : LedgerResult.error("not_found", notKept);
      } finally {
        sending = false;
      }
    },
    /** The inbox revision, for live streams deciding whether to send it again. */
    revision: () => log.revision(),
    /** Attaches the receiver when the owner is signed in with a grant that allows it; otherwise waits for a recheck. */
    async start(): Promise<void> {
      await ensure();
    },
    /** The owner signed out: the receiver stops until `start` after the next sign-in; kept whispers stay. */
    async signedOut(): Promise<void> {
      await disconnect();
      setReceiving({ kind: "unavailable", message: "Sign in with Twitch to receive whispers." });
    },
    async close(): Promise<void> {
      closed = true;
      await disconnect();
    },
  };
}
export type OwnerWhispers = ReturnType<typeof createOwnerWhispers>;
