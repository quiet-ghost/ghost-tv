import { LedgerResult } from "../../ledger-result";
import type { TwitchOwnerAccounts } from "../auth/twitch-auth-service";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import { TwitchIdentity, enrolledChannel } from "../auth/twitch-identity";
import type {
  TwitchIdentity as Identity,
  TwitchRoster,
  TwitchUserId,
} from "../auth/twitch-identity";
import type { GiveawayStore } from "./giveaway-store";
import type { GiveawayCollector } from "./giveaway-collector";
import type { GiveawaySource } from "./giveaway-source";
import type {
  GiveawayAnnouncement,
  GiveawayBot,
  GiveawayChannels,
  GiveawayInput,
  GiveawayReceipt,
  GiveawaySnapshot,
} from "./giveaway";

const shuttingDown = () =>
  LedgerResult.error<never>(
    "request_failed",
    "Giveaway actions are shutting down. Retry the same operation after the server restarts; saved results are preserved.",
  );

/**
 * Who acts on a giveaway: a verified identity, and how to read its real Twitch role in a channel. Browser sessions
 * read it with the actor's own token (`actorFor`); the standalone host reads members' roles with the owner's token.
 */
export type GiveawayActor = {
  readonly identity: Pick<Identity, "userId" | "actor">;
  role(channel: TwitchUserId): Promise<LedgerResult<"broadcaster" | "moderator" | "viewer">>;
};

/** Giveaways require the `giveaways` grant (members) and a fresh, real channel role on Twitch. */
export function createGiveawayService({
  store,
  collector,
  auth,
  source,
  roster,
  now,
  id,
  random,
}: {
  readonly store: GiveawayStore;
  readonly collector: GiveawayCollector;
  readonly auth: TwitchOwnerAccounts;
  readonly source: GiveawaySource;
  readonly roster: TwitchRoster;
  readonly now: () => string;
  readonly id: () => string;
  readonly random: () => number;
}) {
  const busy = new Set<TwitchUserId>();
  const actions = new Set<Promise<void>>();
  let closed = false;
  let closing: Promise<void> | null = null;
  const authorize = async (actor: GiveawayActor, channel: TwitchUserId) => {
    if (closed) return shuttingDown();
    if (!enrolledChannel(roster, channel))
      return LedgerResult.error<never>("access_denied", "Choose a configured giveaway channel.");
    if (!TwitchIdentity.can(actor.identity, channel, "giveaways"))
      return LedgerResult.error<never>(
        "access_denied",
        "Your pairing does not include giveaways. Ask the owner to grant it; nothing was changed.",
      );
    const role = await actor.role(channel);
    if (closed) return shuttingDown();
    if (!role.ok) return role;
    return role.value === "viewer"
      ? LedgerResult.error<never>(
          "access_denied",
          "Only this channel's owner or verified Twitch moderators can manage its giveaways. A giveaways grant alone does not make you a moderator.",
        )
      : LedgerResult.ok(role.value);
  };
  const announce = async (
    channel: TwitchUserId,
    operationId: string,
  ): Promise<LedgerResult<void>> => {
    const message = store.claimAnnouncement(channel, operationId);
    if (!message.ok || message.value === null)
      return message.ok ? LedgerResult.ok(undefined) : message;
    let status: GiveawayAnnouncement;
    try {
      const owner = await auth.account(channel, false);
      if (
        !owner.ok ||
        owner.value.identity.userId !== channel ||
        !owner.value.identity.scopes.includes("user:write:chat")
      )
        status = {
          kind: "failed",
          message:
            "The operation was saved, but the owner's chat-write grant is unavailable. Reconnect the owner and announce the result manually.",
        };
      else {
        const result = await source.announce(owner.value, channel, message.value);
        status = result.ok
          ? result.value.kind === "sent"
            ? { kind: "sent", messageId: result.value.messageId }
            : {
                kind: "failed",
                message: `Twitch did not send the announcement: ${result.value.message}`,
              }
          : {
              kind: result.error.code === "request_failed" ? "unknown" : "failed",
              message: result.error.message,
            };
      }
    } catch {
      status = {
        kind: "unknown",
        message:
          "Announcement delivery could not be confirmed. The operation is saved; check chat before announcing manually.",
      };
    }
    return store.finishAnnouncement(channel, operationId, status);
  };
  return {
    collector,
    /** A browser-session actor whose role is read with its own token. */
    actorFor(account: TwitchAuthorizedAccount): GiveawayActor {
      return { identity: account.identity, role: (channel) => source.role(account, channel) };
    },
    async channels(actor: GiveawayActor): Promise<LedgerResult<GiveawayChannels>> {
      const enrolled = roster.channels();
      if (!enrolled.ok) return enrolled;
      const channels = await Promise.all(
        enrolled.value.map(async (owner): Promise<GiveawayChannels["channels"][number]> => {
          const allowed = await authorize(actor, owner.userId);
          return {
            channelId: owner.userId,
            login: owner.login,
            access: allowed.ok
              ? { kind: "allowed", role: allowed.value }
              : { kind: "unavailable", message: allowed.error.message },
          };
        }),
      );
      return LedgerResult.ok({ channels });
    },
    async snapshot(
      actor: GiveawayActor,
      channel: TwitchUserId,
      page = 1,
      historyPage = 1,
    ): Promise<LedgerResult<GiveawaySnapshot>> {
      const allowed = await authorize(actor, channel);
      if (!allowed.ok) return allowed;
      if (closed) return shuttingDown();
      const initialized = store.ensure(channel);
      if (!initialized.ok) return initialized;
      const data = store.snapshot(channel, page, historyPage);
      if (!data.ok) return data;
      let status = collector.status(channel);
      if (data.value.pool.collection.kind === "active" && status.kind === "idle")
        status = {
          kind: "unavailable",
          message:
            "The keyword is saved, but collection is not connected. Reconnect the channel owner, then resume collection.",
        };
      return LedgerResult.ok({ ...data.value, collector: status, observedAt: now() });
    },
    async act(
      actor: GiveawayActor,
      channel: TwitchUserId,
      input: GiveawayInput,
    ): Promise<LedgerResult<GiveawayReceipt>> {
      if (closed) return shuttingDown();
      const completion = Promise.withResolvers<void>();
      actions.add(completion.promise);
      try {
        const allowed = await authorize(actor, channel);
        if (!allowed.ok) return allowed;
        if (closed) return shuttingDown();
        const previous = store.operation(channel, actor.identity.userId, input);
        if (!previous.ok) return previous;
        if (previous.value) return LedgerResult.ok(previous.value);
        if (busy.has(channel))
          return LedgerResult.error(
            "giveaway_conflict",
            "Another giveaway action is still finishing. Refresh before trying again.",
          );
        busy.add(channel);
        try {
          let bots: readonly GiveawayBot[] = [];
          if (input.command.kind !== "reset") {
            const owner = await auth.account(channel, false);
            if (
              !owner.ok ||
              owner.value.identity.userId !== channel ||
              !["user:read:chat", "user:write:chat", "channel:moderate"].every((scope) =>
                owner.value.identity.scopes.includes(scope),
              )
            )
              return LedgerResult.error(
                "access_denied",
                "Connect the channel owner's Twitch account with chat read/write permissions before starting or drawing giveaways.",
              );
            if (input.command.kind === "start") {
              // Any user token can resolve logins; the owner's is the one every mode has.
              const resolved = await source.bots(owner.value, input.command.botLogins);
              if (!resolved.ok) return resolved;
              bots = resolved.value;
            }
            const ready = await collector.ready(channel);
            if (!ready.ok) return ready;
          }
          await collector.flush(channel);
          // Role lookup may have preceded a network connection or bot lookup; verify again immediately before the write.
          const currentRole = await authorize(actor, channel);
          if (!currentRole.ok) return currentRole;
          if (closed) return shuttingDown();
          if (input.command.kind !== "reset" && collector.status(channel).kind !== "live")
            return LedgerResult.error(
              "request_failed",
              "Twitch collection changed while this action was being prepared. Wait for the owner connection to recover and retry the same operation; no new action was saved.",
            );
          const saved = store.apply(
            channel,
            actor.identity.userId,
            input,
            now(),
            id(),
            bots,
            random,
          );
          if (!saved.ok) return saved;
          const delivery = await announce(channel, input.operationId);
          if (!delivery.ok) return delivery;
          const receipt = store.operation(channel, actor.identity.userId, input);
          return receipt.ok && receipt.value
            ? LedgerResult.ok(receipt.value)
            : receipt.ok
              ? LedgerResult.error(
                  "storage_unavailable",
                  "The giveaway action was saved but its receipt could not be read. Retry the same operation.",
                )
              : receipt;
        } finally {
          busy.delete(channel);
          await collector.releaseIfStopped(channel);
        }
      } finally {
        actions.delete(completion.promise);
        completion.resolve();
      }
    },
    close() {
      if (closing) return closing;
      closed = true;
      closing = Promise.all(actions).then(() => undefined);
      return closing;
    },
  };
}
export type GiveawayService = ReturnType<typeof createGiveawayService>;
