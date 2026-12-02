import { expect, it } from "bun:test";
import { z } from "zod";
import { createLocalLedger } from "../../storage/local-ledger";
import { createHuntOverlayCredentials } from "../../adapters/overlays/hunt-overlay-credentials";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { bonusHuntSchema, bonusHuntMutationSchema } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import type { BonusHuntCommandInput } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import { huntOverlayManagementSchema } from "@ghost-stream/domain/overlays/hunt-overlay-store.ts";
import { huntOverlayStateSchema } from "@ghost-stream/domain/overlays/hunt-overlay.ts";
import { createLedgerApi } from "../ledger-api";
import { createHuntOverlayPublicApi } from "./hunt-overlay-public-api";

it("keeps results visible until hidden, restores new hunts, and lets owners replay history without changing its results", async () => {
  const database = createLocalLedger(":memory:");
  const credentials = await createHuntOverlayCredentials("b5".repeat(32));
  if (!credentials.ok) throw new Error(credentials.error.message);
  let actor: LedgerActor = LedgerActor.owner;
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.ok([]) },
    resolveActor: async () => LedgerResult.ok(actor),
    now: () => new Date("2026-09-20T12:00:00Z"),
    overlay: { credentials: credentials.value, publicOrigin: "https://overlay.example" },
  });
  const source = createHuntOverlayPublicApi(database.ledger.overlays, credentials.value);
  const send = (path: string, body: string, method = "POST") =>
    app.request(path, { method, headers: { "Content-Type": "application/json" }, body });
  const status = async () =>
    huntOverlayManagementSchema.parse(await (await app.request("/api/hunt-overlay")).json());
  const target = async (huntId: string | null) => {
    const current = (await status()).configuration;
    const expected =
      current.kind === "configured"
        ? { kind: "configured", revision: current.revision }
        : { kind: "unconfigured" };
    return send("/api/hunt-overlay/target", JSON.stringify({ expected, huntId }), "PUT");
  };
  const create = async (title: string) =>
    bonusHuntSchema.parse(
      await (
        await send(
          "/api/hunts",
          JSON.stringify({
            title,
            currency: "USD",
            startTarget: "100",
            date: "2026-09-20",
            fallbackExpectedX: null,
          }),
        )
      ).json(),
    );
  try {
    const link = z
      .object({ url: z.url() })
      .parse(
        await (
          await send(
            "/api/hunt-overlay/link",
            JSON.stringify({ expected: { kind: "unconfigured" } }),
          )
        ).json(),
      );
    const state = async () =>
      huntOverlayStateSchema.parse(
        await (
          await source.request("/state", {
            headers: { Authorization: `Bearer ${new URL(link.url).hash.slice(1)}` },
          })
        ).json(),
      );
    let hunt = await create("Finished hunt");
    const command = async (input: BonusHuntCommandInput) => {
      const response = await send(
        `/api/hunts/${hunt.id}/commands`,
        JSON.stringify({ revision: hunt.revision, command: input }),
      );
      expect(response.status).toBe(200);
      hunt = bonusHuntMutationSchema.parse(await response.json()).hunt;
    };
    await command({
      kind: "add",
      entry: {
        game: {
          key: "fixture",
          source: "manual",
          title: "Final bonus",
          provider: "Fixture",
          imageUrl: null,
        },
        currency: "USD",
        stake: "1",
        badge: { kind: "super" },
        note: "Private note",
      },
    });
    const bonus = hunt.entries[0];
    if (!bonus) throw new Error("Missing bonus fixture");
    await command({ kind: "start" });
    await command({ kind: "payout", entryId: bonus.id, payout: "2" });
    const paid = await state();
    if (paid.display.kind !== "hunt") throw new Error("Final payout hid the hunt");
    expect(paid.display.sections.find((section) => section.kind === "games")).toMatchObject({
      currentEntryId: null,
      scroll: { kind: "results" },
    });
    await command({ kind: "finish" });
    const finished = hunt;
    expect((await state()).display).toMatchObject({
      kind: "hunt",
      huntId: finished.id,
      phase: "completed",
    });
    expect((await target(null)).status).toBe(200);
    expect((await state()).display).toEqual({ kind: "empty" });
    expect((await status()).configuration).toMatchObject({ targetHuntId: null, link: "active" });
    expect(await (await send("/api/hunt-overlay/link/copy", "{}")).json()).toEqual({
      url: link.url,
    });
    hunt = await create("New hunt restores source");
    expect((await state()).display).toMatchObject({ huntId: hunt.id });
    expect((await target(finished.id)).status).toBe(200);
    await command({
      kind: "settings",
      title: "Edited active hunt",
      startTarget: "150",
      fallbackExpectedX: null,
    });
    expect((await state()).display).toMatchObject({ huntId: finished.id });
    expect(
      bonusHuntSchema.parse(await (await app.request(`/api/hunts/${finished.id}`)).json()),
    ).toEqual(finished);
    expect((await target(null)).status).toBe(200);
    await command({
      kind: "settings",
      title: "Still hidden",
      startTarget: "200",
      fallbackExpectedX: null,
    });
    expect((await state()).display).toEqual({ kind: "empty" });
    await command({ kind: "archive" });
    const archived = hunt;
    expect((await target(archived.id)).status).toBe(200);
    expect((await state()).display).toMatchObject({ huntId: archived.id, phase: "archived" });
    const stale = (await status()).configuration;
    if (stale.kind !== "configured") throw new Error("Missing source configuration");
    hunt = await create("Newest hunt");
    expect((await state()).display).toMatchObject({ huntId: hunt.id });
    expect(
      (
        await send(
          "/api/hunt-overlay/target",
          JSON.stringify({
            expected: { kind: "configured", revision: stale.revision },
            huntId: null,
          }),
          "PUT",
        )
      ).status,
    ).toBe(409);
    expect((await target("00000000-0000-4000-8000-000000000999")).status).toBe(404);
    expect((await state()).display).toMatchObject({ huntId: hunt.id });
    // Choosing what the widget shows needs the widgets grant, even for a member who runs hunts.
    const current = (await status()).configuration;
    if (current.kind !== "configured") throw new Error("Expected a configured source");
    actor = LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(["hunts"]));
    expect(
      (
        await send(
          "/api/hunt-overlay/target",
          JSON.stringify({
            expected: { kind: "configured", revision: current.revision },
            huntId: finished.id,
          }),
          "PUT",
        )
      ).status,
    ).toBe(403);
  } finally {
    database.close();
  }
});
