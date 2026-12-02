import type { HostEvents } from "@ghost-stream/domain/host/host-events.ts";
import type { HostMemberStore } from "@ghost-stream/domain/host/host-members.ts";
import type { BonusHuntStore } from "@ghost-stream/domain/hunts/bonus-hunt-store.ts";
import { BonusHuntView } from "@ghost-stream/domain/hunts/bonus-hunt-view.ts";
import { LedgerProfile } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { HuntOverlayStore } from "@ghost-stream/domain/overlays/hunt-overlay-store.ts";
import type { HostEventSources } from "../api/events/events-api";
import type { TwitchRoster } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { streamRoleFreshnessMs } from "./owner-twitch-runtime";
import type { OwnerTwitchRuntime } from "./owner-twitch-runtime";

const ownerId = LedgerProfile.ownerId("owner");

/** Publishes only after a successful write, so a stream never re-reads a rolled-back change. */
function after<T>(result: LedgerResult<T>, publish: () => void): LedgerResult<T> {
  if (result.ok) publish();
  return result;
}

/**
 * Store decorators that publish event-stream changes for every writer (API routes and hunt commands alike). Hunt
 * writes can move the widget target in the same transaction, so they publish both domains.
 */
export const PublishingStores = {
  hunts(store: BonusHuntStore, events: HostEvents): BonusHuntStore {
    const changed = () => events.publish("hunt", "widget-target");
    return {
      ...store,
      create: async (owner, hunt) => after(await store.create(owner, hunt), changed),
      save: async (owner, expected, next) =>
        after(await store.save(owner, expected, next), changed),
      remove: async (owner, id, expected) =>
        after(await store.remove(owner, id, expected), changed),
    };
  },
  overlays(store: HuntOverlayStore, events: HostEvents): HuntOverlayStore {
    return {
      ...store,
      selectHunt: async (owner, expected, huntId) =>
        after(await store.selectHunt(owner, expected, huntId), () =>
          events.publish("widget-target"),
        ),
    };
  },
  members(store: HostMemberStore, events: HostEvents): HostMemberStore {
    const changed = () => events.publish("grants");
    return {
      ...store,
      add: (member) => after(store.add(member), changed),
      updateGrants: (userId, expected, grants) =>
        after(store.updateGrants(userId, expected, grants), changed),
      revoke: (userId, expected) => after(store.revoke(userId, expected), changed),
    };
  },
} as const;

const unavailable = (message: string) => LedgerResult.ok({ kind: "unavailable" as const, message });
const noTwitch =
  "Giveaways and calls need the standalone ghost-stream service with Twitch sign-in configured (GHOST_STREAM_TWITCH_CLIENT_ID).";
const noOwner = "The owner has not signed in with Twitch on this install yet.";

/** Current values for the event stream, read from the owner's workspace. */
export function createHostEventSources(
  stores: { readonly hunts: BonusHuntStore; readonly overlays: HuntOverlayStore },
  twitch: { readonly runtime: OwnerTwitchRuntime | null; readonly roster: TwitchRoster },
): HostEventSources {
  const channel = () => {
    const channels = twitch.roster.channels();
    return channels.ok ? (channels.value[0] ?? null) : null;
  };
  return {
    async giveaways(actor) {
      const { runtime } = twitch;
      if (!runtime) return unavailable(noTwitch);
      const owner = channel();
      if (!owner) return unavailable(noOwner);
      const giveawayActor = runtime.giveawayActor(actor, streamRoleFreshnessMs);
      if (!giveawayActor.ok) return unavailable(giveawayActor.error.message);
      const snapshot = await runtime.giveaways.snapshot(giveawayActor.value, owner.userId, 1, 1);
      return snapshot.ok
        ? LedgerResult.ok({ kind: "available" as const, snapshot: snapshot.value })
        : unavailable(snapshot.error.message);
    },
    async calls(actor) {
      const { runtime } = twitch;
      if (!runtime) return unavailable(noTwitch);
      const owner = channel();
      if (!owner) return unavailable(noOwner);
      const identity = runtime.identity(actor);
      if (!identity.ok) return unavailable(identity.error.message);
      const snapshot = await runtime.calls.snapshot(identity.value, owner.userId, 1, 1, 1);
      return snapshot.ok
        ? LedgerResult.ok({ kind: "available" as const, snapshot: snapshot.value })
        : unavailable(snapshot.error.message);
    },
    async hunt() {
      const page = await stores.hunts.list(ownerId, 1, false);
      if (!page.ok) return page;
      return LedgerResult.ok({
        active: page.value.active ? BonusHuntView.build(page.value.active) : null,
      });
    },
    async "widget-target"() {
      const record = await stores.overlays.read(ownerId);
      if (!record.ok) return record;
      return LedgerResult.ok(
        record.value
          ? { configured: true, targetHuntId: record.value.targetHuntId }
          : { configured: false, targetHuntId: null },
      );
    },
  };
}
