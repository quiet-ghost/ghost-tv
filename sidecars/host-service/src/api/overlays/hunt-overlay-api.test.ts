import { expect, it } from "bun:test";
import { z } from "zod";
import { createLocalLedger } from "../../storage/local-ledger";
import { createHuntOverlayCredentials } from "../../adapters/overlays/hunt-overlay-credentials";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { huntOverlayManagementSchema } from "@ghost-stream/domain/overlays/hunt-overlay-store.ts";
import { huntOverlayStateSchema } from "@ghost-stream/domain/overlays/hunt-overlay.ts";
import { huntOverlayViewSchema } from "@ghost-stream/domain/overlays/hunt-overlay-view.ts";
import { createLedgerApi } from "../ledger-api";
import { createHuntOverlayPublicApi } from "./hunt-overlay-public-api";
import {
  bonusHuntSchema,
  bonusHuntMutationSchema,
  bonusHuntPageSchema,
} from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import type { BonusHuntCommandInput } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import { HuntOverlaySettings } from "@ghost-stream/domain/overlays/hunt-overlay-settings.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";

const linkSchema = z.object({ url: z.url(), management: huntOverlayManagementSchema });

const member = (...grants: ToolGrant[]) =>
  LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(grants));

it("lets the owner and a widgets member customize, rotate and disable the source; others are refused", async () => {
  const database = createLocalLedger(":memory:");
  const credentials = await createHuntOverlayCredentials("a4".repeat(32));
  if (!credentials.ok) throw new Error(credentials.error.message);
  let actor: LedgerActor = LedgerActor.owner;
  const api = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline fixture") },
    now: () => new Date("2026-09-20T12:00:00Z"),
    resolveActor: async () => LedgerResult.ok(actor),
    overlay: { credentials: credentials.value, publicOrigin: "https://overlay.example" },
  });
  const source = createHuntOverlayPublicApi(database.ledger.overlays, credentials.value);
  const send = (path: string, body: string, method = "POST") =>
    api.request(path, { method, headers: { "Content-Type": "application/json" }, body });
  const read = (url: string) =>
    source.request("/state", {
      headers: { Authorization: `Bearer ${new URL(url).hash.slice(1)}` },
    });
  try {
    const link = linkSchema.parse(
      await (
        await send("/api/hunt-overlay/link", JSON.stringify({ expected: { kind: "unconfigured" } }))
      ).json(),
    );
    expect((await database.ledger.overlays.read("owner")).ok).toBe(true);
    actor = member("widgets");
    expect(await (await send("/api/hunt-overlay/link/copy", "{}")).json()).toEqual({
      url: link.url,
    });
    const configuration = link.management.configuration;
    if (configuration.kind !== "configured") throw new Error("Expected source configuration");
    const appearance = { ...configuration.settings, rowCount: 7 };
    const expected = { kind: "configured", revision: configuration.revision };
    const preview = huntOverlayStateSchema.parse(
      await (
        await send("/api/hunt-overlay/preview", JSON.stringify({ settings: appearance }))
      ).json(),
    );
    expect(preview.settings.rowCount).toBe(7);
    expect(
      huntOverlayStateSchema.parse(await (await read(link.url)).json()).settings.rowCount,
    ).toBe(4);
    const saved = await send(
      "/api/hunt-overlay/settings",
      JSON.stringify({ expected, settings: appearance }),
      "PUT",
    );
    expect(saved.status).toBe(200);
    const updated = huntOverlayManagementSchema.parse(await saved.json()).configuration;
    if (updated.kind !== "configured") throw new Error("Expected saved source settings");
    expect(
      huntOverlayStateSchema.parse(await (await read(link.url)).json()).settings.rowCount,
    ).toBe(7);

    actor = member("hunts", "history.read");
    expect((await api.request("/api/hunt-overlay")).status).toBe(403);
    for (const action of ["link", "link/copy", "preview"])
      expect((await send(`/api/hunt-overlay/${action}`, "{}")).status).toBe(403);
    expect(
      (
        await send(
          "/api/hunt-overlay/settings",
          JSON.stringify({ expected, settings: appearance }),
          "PUT",
        )
      ).status,
    ).toBe(403);
    expect(
      (await send("/api/hunt-overlay/link", JSON.stringify({ expected }), "DELETE")).status,
    ).toBe(403);

    actor = LedgerActor.owner;
    const rotated = linkSchema.parse(
      await (
        await send(
          "/api/hunt-overlay/link",
          JSON.stringify({ expected: { kind: "configured", revision: updated.revision } }),
        )
      ).json(),
    );
    expect((await read(link.url)).status).toBe(401);
    expect((await read(rotated.url)).status).toBe(200);
    if (rotated.management.configuration.kind !== "configured")
      throw new Error("Expected rotated configuration");
    expect(
      (
        await send(
          "/api/hunt-overlay/link",
          JSON.stringify({
            expected: { kind: "configured", revision: rotated.management.configuration.revision },
          }),
          "DELETE",
        )
      ).status,
    ).toBe(200);
    expect((await read(rotated.url)).status).toBe(401);
  } finally {
    database.close();
  }
});

it("lets a hunts member run the owner's hunt on the source while stale edits conflict and others are refused", async () => {
  const database = createLocalLedger(":memory:");
  const credentials = await createHuntOverlayCredentials("93".repeat(32));
  if (!credentials.ok) throw new Error(credentials.error.message);
  let actor: LedgerActor = LedgerActor.owner;
  const api = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline fixture") },
    now: () => new Date("2026-09-20T12:00:00Z"),
    resolveActor: async () => LedgerResult.ok(actor),
    overlay: { credentials: credentials.value, publicOrigin: "https://overlay.example" },
  });
  const source = createHuntOverlayPublicApi(database.ledger.overlays, credentials.value);
  const send = (path: string, body: string, method = "POST") =>
    api.request(path, { method, headers: { "Content-Type": "application/json" }, body });
  const readSource = async (url: string) =>
    huntOverlayStateSchema.parse(
      await (
        await source.request("/state", {
          headers: { Authorization: `Bearer ${new URL(url).hash.slice(1)}` },
        })
      ).json(),
    );
  try {
    const link = linkSchema.parse(
      await (
        await send("/api/hunt-overlay/link", JSON.stringify({ expected: { kind: "unconfigured" } }))
      ).json(),
    );
    const input = JSON.stringify({
      title: "Remotely managed hunt",
      currency: "USD",
      startTarget: "100",
      date: "2026-09-20",
      fallbackExpectedX: null,
    });
    const created = await send("/api/hunts", input);
    expect(created.status).toBe(201);
    let hunt = bonusHuntSchema.parse(await created.json());
    expect(hunt.profileId).toBe("owner");
    expect((await database.ledger.hunts.read("owner", hunt.id)).ok).toBe(true);
    const command = async (value: BonusHuntCommandInput) => {
      const result = await send(
        `/api/hunts/${hunt.id}/commands`,
        JSON.stringify({ revision: hunt.revision, command: value }),
      );
      expect(result.status).toBe(200);
      hunt = bonusHuntMutationSchema.parse(await result.json()).hunt;
    };
    const entry = {
      game: {
        key: "fixture",
        source: "manual",
        title: "Delegated bonus",
        provider: "Fixture",
        imageUrl: null,
      },
      currency: "USD",
      stake: "1",
      badge: { kind: "none" },
      note: "Private owner note",
    } as const;
    await command({ kind: "add", entry });
    const bonus = hunt.entries[0];
    if (!bonus) throw new Error("The owner did not add the bonus");
    const staleRevision = hunt.revision;

    actor = member("hunts");
    const delegated = bonusHuntPageSchema.parse(await (await api.request("/api/hunts")).json());
    expect(delegated.canEdit).toBe(true);
    expect(delegated.active?.id).toBe(hunt.id);
    await command({ kind: "edit", entryId: bonus.id, entry: { ...entry, stake: "2" } });

    actor = LedgerActor.owner;
    expect(
      (
        await send(
          `/api/hunts/${hunt.id}/commands`,
          JSON.stringify({
            revision: staleRevision,
            command: { kind: "remove", entryId: bonus.id },
          }),
        )
      ).status,
    ).toBe(409);
    await command({ kind: "start" });
    await command({ kind: "payout", entryId: bonus.id, payout: "25" });
    const broadcast = await readSource(link.url);
    if (broadcast.display.kind !== "hunt") throw new Error("The source did not follow the hunt");
    expect(
      broadcast.display.sections.find((section) => section.kind === "previous-result"),
    ).toMatchObject({ entry: { stake: "2.0000", result: { payout: "25.0000" } } });

    actor = member("widgets");
    expect((await api.request(`/api/hunts/${hunt.id}`)).status).toBe(403);
    expect((await api.request("/api/hunts")).status).toBe(403);
    expect((await send("/api/hunts", input)).status).toBe(403);
    expect(
      (
        await send(
          `/api/hunts/${hunt.id}/commands`,
          JSON.stringify({
            revision: hunt.revision,
            command: { kind: "payout", entryId: bonus.id, payout: "999" },
          }),
        )
      ).status,
    ).toBe(403);
    expect(
      (await send(`/api/hunts/${hunt.id}`, JSON.stringify({ revision: hunt.revision }), "DELETE"))
        .status,
    ).toBe(403);

    actor = member("hunts");
    await command({ kind: "payout", entryId: bonus.id, payout: "0" });
    const corrected = await readSource(link.url);
    if (corrected.display.kind !== "hunt") throw new Error("The source lost the corrected hunt");
    expect(
      corrected.display.sections.find((section) => section.kind === "previous-result"),
    ).toMatchObject({ entry: { result: { payout: "0.0000" } } });

    actor = LedgerActor.owner;
    await command({ kind: "finish" });
    expect((await readSource(link.url)).display).toMatchObject({ phase: "completed" });
    expect(
      (await send(`/api/hunts/${hunt.id}`, JSON.stringify({ revision: hunt.revision }), "DELETE"))
        .status,
    ).toBe(200);
    expect((await readSource(link.url)).display).toEqual({ kind: "empty" });
  } finally {
    database.close();
  }
});

it("issues a copyable source and atomically rotates/revokes its read-only capability", async () => {
  const database = createLocalLedger(":memory:");
  const credentials = await createHuntOverlayCredentials("31".repeat(32));
  if (!credentials.ok) throw new Error(credentials.error.message);
  let actor: LedgerActor = member("widgets");
  const api = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline fixture") },
    now: () => new Date("2026-09-20T12:00:00Z"),
    resolveActor: async () => LedgerResult.ok(actor),
    overlay: { credentials: credentials.value, publicOrigin: "https://overlay.example" },
  });
  const source = createHuntOverlayPublicApi(database.ledger.overlays, credentials.value);
  const post = (path: string, body = "{}") =>
    api.request(path, { method: "POST", headers: { "Content-Type": "application/json" }, body });
  const read = (url: string) =>
    source.request("/state", {
      headers: { Authorization: `Bearer ${new URL(url).hash.slice(1)}` },
    });
  try {
    expect((await source.request("/state")).status).toBe(401);
    const initial = huntOverlayManagementSchema.parse(
      await (await api.request("/api/hunt-overlay")).json(),
    );
    expect(initial.configuration.kind).toBe("unconfigured");
    const issuedResponse = await post(
      "/api/hunt-overlay/link",
      JSON.stringify({ expected: { kind: "unconfigured" } }),
    );
    expect(issuedResponse.status).toBe(200);
    const issued = linkSchema.parse(await issuedResponse.json());
    expect(issued.url).toStartWith("https://overlay.example/hunt#");
    expect(huntOverlayStateSchema.parse(await (await read(issued.url)).json()).display).toEqual({
      kind: "empty",
    });
    expect(await (await post("/api/hunt-overlay/link/copy")).json()).toEqual({ url: issued.url });
    expect(JSON.stringify(await (await api.request("/api/hunt-overlay")).json())).not.toContain(
      new URL(issued.url).hash.slice(1),
    );
    expect((await database.ledger.overlays.read("owner")).ok).toBe(true);
    expect(
      (await post("/api/hunt-overlay/link", JSON.stringify({ expected: { kind: "unconfigured" } })))
        .status,
    ).toBe(409);
    actor = LedgerActor.owner;
    expect(await (await post("/api/hunt-overlay/link/copy")).json()).toEqual({ url: issued.url });
    actor = member("hunts");
    expect((await post("/api/hunt-overlay/link/copy")).status).toBe(403);
    actor = member("widgets");
    const configuration = issued.management.configuration;
    if (configuration.kind !== "configured") throw new Error("Expected configured overlay");
    const rotated = linkSchema.parse(
      await (
        await post(
          "/api/hunt-overlay/link",
          JSON.stringify({ expected: { kind: "configured", revision: configuration.revision } }),
        )
      ).json(),
    );
    expect(rotated.url).not.toBe(issued.url);
    expect((await read(issued.url)).status).toBe(401);
    expect((await read(rotated.url)).status).toBe(200);
    expect(
      (
        await source.request("/state?profile=ghost", {
          headers: { Authorization: `Bearer ${new URL(rotated.url).hash.slice(1)}` },
        })
      ).status,
    ).toBe(400);
    expect((await source.request("/api/hunts")).status).toBe(404);
    expect((await source.request("/state", { method: "POST" })).status).toBe(404);
    if (rotated.management.configuration.kind !== "configured")
      throw new Error("Expected rotated configuration");
    const revoked = await api.request("/api/hunt-overlay/link", {
      method: "DELETE",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        expected: { kind: "configured", revision: rotated.management.configuration.revision },
      }),
    });
    expect(revoked.status).toBe(200);
    expect((await read(rotated.url)).status).toBe(401);
  } finally {
    database.close();
  }
});

it("keeps one source coherent through payouts, private previews, finish, replacement, archive and deletion", async () => {
  const database = createLocalLedger(":memory:");
  const credentials = await createHuntOverlayCredentials("42".repeat(32));
  if (!credentials.ok) throw new Error(credentials.error.message);
  const api = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline fixture") },
    now: () => new Date("2026-09-20T12:00:00Z"),
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
    overlay: { credentials: credentials.value, publicOrigin: "https://overlay.example" },
  });
  const source = createHuntOverlayPublicApi(database.ledger.overlays, credentials.value);
  const send = (path: string, body: string, method = "POST") =>
    api.request(path, { method, headers: { "Content-Type": "application/json" }, body });
  const create = async (title: string) =>
    bonusHuntSchema.parse(
      await (
        await send(
          "/api/hunts",
          JSON.stringify({
            title,
            currency: "USD",
            startTarget: "1000",
            date: "2026-09-20",
            fallbackExpectedX: null,
          }),
        )
      ).json(),
    );
  try {
    const issued = linkSchema.parse(
      await (
        await send("/api/hunt-overlay/link", JSON.stringify({ expected: { kind: "unconfigured" } }))
      ).json(),
    );
    const state = async () =>
      huntOverlayStateSchema.parse(
        await (
          await source.request("/state", {
            headers: { Authorization: `Bearer ${new URL(issued.url).hash.slice(1)}` },
          })
        ).json(),
      );
    let hunt = await create("On stream");
    const command = async (input: BonusHuntCommandInput) => {
      const response = await send(
        `/api/hunts/${hunt.id}/commands`,
        JSON.stringify({ revision: hunt.revision, command: input }),
      );
      expect(response.status).toBe(200);
      hunt = bonusHuntMutationSchema.parse(await response.json()).hunt;
    };
    for (const [title, stake] of [
      ["A", "1"],
      ["B", "2"],
      ["C", "2"],
    ]) {
      if (!title || !stake) throw new Error("Missing fixture values");
      await command({
        kind: "add",
        entry: {
          game: { key: title, source: "manual", title, provider: "Fixture", imageUrl: null },
          currency: "USD",
          stake,
          badge: { kind: "none" },
          note: "PRIVATE NOTE",
        },
      });
    }
    const [a, b, c] = hunt.entries;
    if (!a || !b || !c) throw new Error("Missing collected bonuses");
    await command({ kind: "start" });
    await command({ kind: "payout", entryId: a.id, payout: "100" });
    await command({ kind: "payout", entryId: b.id, payout: "400" });
    await command({ kind: "payout", entryId: a.id, payout: "0" });
    await command({ kind: "order", entryIds: [c.id, b.id, a.id] });
    const opening = await state();
    if (opening.display.kind !== "hunt") throw new Error("Expected opening source");
    expect(opening.display.metrics).toContainEqual({
      key: "winnings",
      value: { kind: "money", value: "400.0000", currency: "USD" },
    });
    expect(opening.display.metrics).toContainEqual({
      key: "required-x",
      value: { kind: "multiplier", value: "300.0000" },
    });
    expect(
      opening.display.sections.find((section) => section.kind === "previous-result"),
    ).toMatchObject({ entry: { id: a.id, result: { payout: "0.0000" } } });
    expect(JSON.stringify(opening)).not.toContain("PRIVATE NOTE");
    const appearance = { ...HuntOverlaySettings.defaults(), sections: [], metrics: [] };
    const preview = huntOverlayStateSchema.parse(
      await (
        await send("/api/hunt-overlay/preview", JSON.stringify({ settings: appearance }))
      ).json(),
    );
    expect(preview.settings.sections).toEqual([]);
    const drawn = huntOverlayViewSchema.parse(
      await (
        await send("/api/hunt-overlay/preview/view", JSON.stringify({ settings: appearance }))
      ).json(),
    );
    expect(drawn.sample).toBe(false);
    expect(JSON.stringify(drawn)).not.toContain("PRIVATE NOTE");
    expect((await state()).settings.sections).toHaveLength(4);
    const status = huntOverlayManagementSchema.parse(
      await (await api.request("/api/hunt-overlay")).json(),
    );
    if (status.configuration.kind !== "configured")
      throw new Error("Expected source configuration");
    const expected = { kind: "configured", revision: status.configuration.revision };
    expect(
      (
        await send(
          "/api/hunt-overlay/settings",
          JSON.stringify({ expected, settings: appearance }),
          "PUT",
        )
      ).status,
    ).toBe(200);
    expect((await state()).settings.sections).toEqual([]);
    expect(
      (
        await send(
          "/api/hunt-overlay/settings",
          JSON.stringify({ expected, settings: HuntOverlaySettings.defaults() }),
          "PUT",
        )
      ).status,
    ).toBe(409);
    await command({ kind: "payout", entryId: c.id, payout: "600" });
    await command({ kind: "finish" });
    expect((await state()).display).toMatchObject({
      kind: "hunt",
      huntId: hunt.id,
      phase: "completed",
    });
    const completed = hunt;
    hunt = await create("Next hunt");
    expect((await state()).display).toMatchObject({ huntId: hunt.id, title: "Next hunt" });
    expect(
      (await send(`/api/hunts/${hunt.id}`, JSON.stringify({ revision: 999 }), "DELETE")).status,
    ).toBe(409);
    expect((await state()).display).toMatchObject({ huntId: hunt.id });
    await command({ kind: "archive" });
    expect((await state()).display).toEqual({ kind: "empty" });
    hunt = completed;
    await command({ kind: "reopen" });
    expect((await state()).display).toMatchObject({ huntId: completed.id, phase: "collecting" });
    expect(
      (await send(`/api/hunts/${hunt.id}`, JSON.stringify({ revision: hunt.revision }), "DELETE"))
        .status,
    ).toBe(200);
    expect((await state()).display).toEqual({ kind: "empty" });
    expect(await (await send("/api/hunt-overlay/link/copy", "{}")).json()).toEqual({
      url: issued.url,
    });
  } finally {
    database.close();
  }
});
