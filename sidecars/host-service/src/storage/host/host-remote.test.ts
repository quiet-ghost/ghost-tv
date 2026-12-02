import { expect, it } from "bun:test";
import { createHostRemote, hostRemoteRetryMs } from "@ghost-stream/domain/host/host-remote.ts";
import type { HostTunnel } from "@ghost-stream/domain/host/host-remote.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createLocalLedger } from "../local-ledger";

type StateListener = (state: { readonly kind: "online" | "reconnecting" | "stopped" }) => void;

function fixture() {
  const database = createLocalLedger(":memory:");
  const opened: { route: string; listener: StateListener; closed: boolean }[] = [];
  let failNext = 0;
  let release: (() => void) | null = null;
  const tunnel: HostTunnel = {
    async open(route, listener) {
      if (release === null && failNext === -1)
        await new Promise<void>((resolve) => {
          release = resolve;
        });
      if (failNext > 0) {
        failNext--;
        return LedgerResult.error("request_failed", "Could not reach the tunnel service.");
      }
      const entry = { route, listener, closed: false };
      opened.push(entry);
      return LedgerResult.ok({
        url: `https://${route}.fixture.opentunnel.xyz`,
        close: async () => {
          entry.closed = true;
        },
      });
    },
  };
  const scheduled: { run: () => void; ms: number; cancelled: boolean }[] = [];
  const make = () =>
    createHostRemote({
      store: database.hostRemote,
      tunnel,
      now: () => new Date("2026-11-10T12:00:00Z"),
      schedule: (run, ms) => {
        const entry = { run, ms, cancelled: false };
        scheduled.push(entry);
        return () => {
          entry.cancelled = true;
        };
      },
    });
  return {
    database,
    make,
    opened,
    scheduled,
    failTimes: (count: number) => {
      failNext = count;
    },
    holdOpen: () => {
      failNext = -1;
    },
    releaseOpen: () => {
      failNext = 0;
      release?.();
    },
  };
}

const settle = () => new Promise((resolve) => setImmediate(resolve));

it("requires consent once, keeps the route across stop/start, and builds invite links while online", async () => {
  const f = fixture();
  try {
    const remote = f.make();
    expect(remote.status()).toMatchObject({
      ok: true,
      value: { consented: false, enabled: false, route: null, state: { kind: "off" } },
    });
    expect(await remote.start(false)).toMatchObject({
      ok: false,
      error: { code: "invalid_input" },
    });
    expect(f.opened).toHaveLength(0);

    const started = await remote.start(true);
    if (!started.ok) throw new Error(started.error.message);
    const route = started.value.route ?? "";
    expect(route).toMatch(/^[a-f0-9]{16}$/);
    await settle();
    expect(remote.status()).toMatchObject({
      ok: true,
      value: { state: { kind: "online", url: `https://${route}.fixture.opentunnel.xyz` } },
    });
    expect(remote.inviteUrl("abc")).toBe(`https://${route}.fixture.opentunnel.xyz/invite/abc`);

    await remote.stop();
    expect(f.opened[0]?.closed).toBe(true);
    expect(remote.inviteUrl("abc")).toBeNull();
    // Consent is remembered and the route stays stable for paired members.
    const again = await remote.start(false);
    expect(again).toMatchObject({ ok: true, value: { route, enabled: true } });
    await settle();
    expect(f.opened.map((entry) => entry.route)).toEqual([route, route]);
  } finally {
    f.database.close();
  }
});

it("resumes enabled hosting on the next start and leaves settings unchanged on shutdown", async () => {
  const f = fixture();
  try {
    const first = f.make();
    await first.start(true);
    await settle();
    await first.close();
    expect(f.opened[0]?.closed).toBe(true);
    expect(f.database.hostRemote.read()).toMatchObject({ ok: true, value: { enabled: true } });

    const restarted = f.make();
    expect((await restarted.resume()).ok).toBe(true);
    await settle();
    expect(f.opened).toHaveLength(2);
    await restarted.stop();
    const stopped = f.make();
    await stopped.resume();
    await settle();
    expect(f.opened).toHaveLength(2);
  } finally {
    f.database.close();
  }
});

it("retries failed connects and unexpected stops with backoff, and stop cancels the retry", async () => {
  const f = fixture();
  try {
    const remote = f.make();
    f.failTimes(2);
    await remote.start(true);
    await settle();
    expect(remote.status()).toMatchObject({ ok: true, value: { state: { kind: "failed" } } });
    expect(f.scheduled.map((entry) => entry.ms)).toEqual([hostRemoteRetryMs[0]]);
    f.scheduled[0]?.run();
    await settle();
    expect(f.scheduled.map((entry) => entry.ms)).toEqual([
      hostRemoteRetryMs[0],
      hostRemoteRetryMs[1],
    ]);
    f.scheduled[1]?.run();
    await settle();
    expect(remote.status()).toMatchObject({ ok: true, value: { state: { kind: "online" } } });

    f.opened[0]?.listener({ kind: "reconnecting" });
    expect(remote.status()).toMatchObject({ ok: true, value: { state: { kind: "reconnecting" } } });
    f.opened[0]?.listener({ kind: "stopped" });
    expect(remote.status()).toMatchObject({ ok: true, value: { state: { kind: "failed" } } });
    // A successful attach reset the backoff.
    expect(f.scheduled.at(-1)?.ms).toBe(hostRemoteRetryMs[0]);
    await remote.stop();
    expect(f.scheduled.at(-1)?.cancelled).toBe(true);
    expect(remote.status()).toMatchObject({ ok: true, value: { state: { kind: "off" } } });
  } finally {
    f.database.close();
  }
});

it("closes a tunnel that finishes opening after hosting was stopped", async () => {
  const f = fixture();
  try {
    const remote = f.make();
    f.holdOpen();
    await remote.start(true);
    await remote.stop();
    f.releaseOpen();
    await settle();
    expect(f.opened[0]?.closed).toBe(true);
    expect(remote.status()).toMatchObject({ ok: true, value: { state: { kind: "off" } } });
    expect(remote.inviteUrl("abc")).toBeNull();
  } finally {
    f.database.close();
  }
});

it("never starts hosting by itself: a first launch stays off, and a stop is kept", async () => {
  const f = fixture();
  try {
    const first = f.make();
    expect((await first.resume()).ok).toBe(true);
    await settle();
    expect(f.opened).toHaveLength(0);
    expect(f.database.hostRemote.read()).toMatchObject({
      ok: true,
      value: { consented: false, enabled: false },
    });
    expect((await first.start(true)).ok).toBe(true);
    await settle();
    expect(f.opened).toHaveLength(1);
    await first.stop();
    const restarted = f.make();
    expect((await restarted.resume()).ok).toBe(true);
    await settle();
    expect(f.opened).toHaveLength(1);
  } finally {
    f.database.close();
  }
});
