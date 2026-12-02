import { expect, it } from "bun:test";
import { createLocalLedger } from "../../local-ledger";
import {
  chatWorkspaceLimits,
  createTwitchChatAccess,
} from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import { ChatPreferences } from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";

it("separates monitored public channels and synced preferences from private profile/pool authority", () => {
  const db = createLocalLedger(":memory:");
  try {
    const ghost = twitchUserIdSchema.parse("101");
    const membera = twitchUserIdSchema.parse("202");
    const other = twitchUserIdSchema.parse("909");
    const access = createTwitchChatAccess(
      db.chatWorkspace,
      HostRoster.fixed({ userId: membera, login: "membera" }, [
        { userId: ghost, grants: ["calls"] },
      ]),
    );
    const identity = {
      userId: membera,
      actor: LedgerActor.owner,
      login: "membera",
      scopes: ["user:read:chat"],
      expiresInSeconds: 3600,
    };
    expect(access.authorize(identity, other).ok).toBe(false);
    expect(
      db.chatWorkspace.watch(membera, {
        userId: other,
        login: "anotherchannel",
        name: "AnotherChannel",
      }).ok,
    ).toBe(true);
    expect(access.authorize(identity, other).ok).toBe(true);
    const saved = db.chatWorkspace.preferences(membera, 0, {
      ...ChatPreferences.defaults(),
      appearance: { ...ChatPreferences.defaults().appearance, fontSize: 18 },
    });
    expect(saved.ok && saved.value.revision).toBe(1);
    expect(db.chatWorkspace.preferences(membera, 0, ChatPreferences.defaults()).ok).toBe(false);
    expect(db.chatWorkspace.read(ghost)).toEqual({ ok: true, value: null });
    expect(db.chatWorkspace.unwatch(membera, other).ok).toBe(true);
    expect(access.authorize(identity, other).ok).toBe(false);
  } finally {
    db.close();
  }
});

const channel = (id: string) => ({
  userId: twitchUserIdSchema.parse(id),
  login: `c${id}`,
  name: `C${id}`,
});

it("reorders added channels durably and refuses an order that does not match them", () => {
  const db = createLocalLedger(":memory:");
  try {
    const owner = twitchUserIdSchema.parse("101");
    expect(db.chatWorkspace.ensure(owner, []).ok).toBe(true);
    for (const id of ["201", "202", "203"]) db.chatWorkspace.watch(owner, channel(id));
    const order = ["203", "201", "202"].map((id) => twitchUserIdSchema.parse(id));
    expect(db.chatWorkspace.reorder(owner, order).ok).toBe(true);
    const read = db.chatWorkspace.read(owner);
    expect(read.ok && read.value?.channels.map((entry) => entry.userId)).toEqual(order);
    const stale = db.chatWorkspace.reorder(owner, order.slice(0, 2));
    expect(!stale.ok && stale.error.code).toBe("chat_conflict");
    const kept = db.chatWorkspace.read(owner);
    expect(kept.ok && kept.value?.channels.map((entry) => entry.userId)).toEqual(order);
  } finally {
    db.close();
  }
});

it("keeps the order channels were added in apart from their tab order", () => {
  const db = createLocalLedger(":memory:");
  try {
    const owner = twitchUserIdSchema.parse("101");
    expect(db.chatWorkspace.ensure(owner, []).ok).toBe(true);
    for (const id of ["201", "202", "203"]) db.chatWorkspace.watch(owner, channel(id));
    const order = ["203", "201", "202"].map((id) => twitchUserIdSchema.parse(id));
    expect(db.chatWorkspace.reorder(owner, order).ok).toBe(true);
    // A channel added after a reorder goes last in the tabs and last in add order.
    db.chatWorkspace.watch(owner, channel("204"));
    // Saving a known channel again changes neither order.
    db.chatWorkspace.watch(owner, { ...channel("201"), name: "Renamed" });
    const read = db.chatWorkspace.read(owner);
    expect(read.ok && read.value?.channels.map((entry) => entry.userId)).toEqual([
      ...order,
      twitchUserIdSchema.parse("204"),
    ]);
    expect(db.chatWorkspace.added(owner)).toEqual({
      ok: true,
      value: ["201", "202", "203", "204"].map((id) => twitchUserIdSchema.parse(id)),
    });
  } finally {
    db.close();
  }
});

it("adds channels up to the sanity bound, far past the chat socket's EventSub budget", () => {
  const db = createLocalLedger(":memory:");
  try {
    const owner = twitchUserIdSchema.parse("101");
    expect(db.chatWorkspace.ensure(owner, []).ok).toBe(true);
    for (let id = 0; id < chatWorkspaceLimits.channels; id++)
      expect(db.chatWorkspace.watch(owner, channel(String(10_000 + id))).ok).toBe(true);
    const read = db.chatWorkspace.read(owner);
    expect(read.ok && read.value?.channels).toHaveLength(chatWorkspaceLimits.channels);
    const over = db.chatWorkspace.watch(owner, channel("99999"));
    expect(!over.ok && over.error.code).toBe("invalid_input");
  } finally {
    db.close();
  }
});
