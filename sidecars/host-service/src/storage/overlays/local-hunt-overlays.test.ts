import { expect, it } from "bun:test";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createLocalLedger } from "../local-ledger";
import { createHuntOverlayCredentials } from "../../adapters/overlays/hunt-overlay-credentials";
import { HuntOverlaySettings } from "@ghost-stream/domain/overlays/hunt-overlay-settings.ts";
import { bonusHuntSchema } from "@ghost-stream/domain/hunts/bonus-hunt.ts";

it("restores links and appearance after restart and observes revocation from another connection", async () => {
  const directory = mkdtempSync(join(tmpdir(), "rainbet-overlay-storage-"));
  const filename = join(directory, "fixture.sqlite");
  const credentials = await createHuntOverlayCredentials("71".repeat(32));
  if (!credentials.ok) throw new Error(credentials.error.message);
  const issued = await credentials.value.issue("owner");
  if (!issued.ok) throw new Error(issued.error.message);
  try {
    const first = createLocalLedger(filename);
    try {
      const saved = await first.ledger.overlays.saveSettings(
        "owner",
        { kind: "unconfigured" },
        { ...HuntOverlaySettings.defaults(), rowCount: 7 },
      );
      if (!saved.ok) throw new Error(saved.error.message);
      const link = await first.ledger.overlays.replaceLink(
        "owner",
        { kind: "configured", revision: saved.value.revision },
        issued.value.credential,
      );
      expect(link.ok).toBe(true);
    } finally {
      first.close();
    }
    const restarted = createLocalLedger(filename);
    const reader = createLocalLedger(filename);
    try {
      const record = await restarted.ledger.overlays.read("owner");
      if (!record.ok || !record.value || record.value.link.kind !== "active")
        throw new Error("Source did not survive restart");
      expect(record.value.settings.rowCount).toBe(7);
      expect(await credentials.value.recover("owner", record.value.link.credential)).toEqual({
        ok: true,
        value: issued.value.secret,
      });
      expect(await restarted.ledger.overlays.read("other-owner")).toEqual({
        ok: true,
        value: null,
      });
      expect(
        (await reader.ledger.overlays.readAuthorizedSnapshot(issued.value.credential.digest)).ok,
      ).toBe(true);
      expect(
        (
          await restarted.ledger.overlays.revokeLink("owner", {
            kind: "configured",
            revision: record.value.revision,
          })
        ).ok,
      ).toBe(true);
      expect(
        await reader.ledger.overlays.readAuthorizedSnapshot(issued.value.credential.digest),
      ).toMatchObject({ ok: false, error: { code: "overlay_link_invalid" } });
    } finally {
      reader.close();
      restarted.close();
    }
  } finally {
    rmSync(directory, { recursive: true });
  }
});

it("initializes from completion chronology rather than creation order and keeps reads side-effect-free", async () => {
  const database = createLocalLedger(":memory:");
  const now = "2026-09-20T12:00:00.000Z";
  try {
    for (const index of [1, 2]) {
      const id = `00000000-0000-4000-8000-${String(index).padStart(12, "0")}`;
      const hunt = bonusHuntSchema.parse({
        id,
        profileId: "owner",
        title: `Completed ${index}`,
        currency: "USD",
        startTargetUnits: 1_000_000,
        fallbackExpectedX: null,
        createdAt: index === 1 ? now : "2026-09-19T12:00:00.000Z",
        updatedAt: now,
        revision: 0,
        phase: { kind: "completed", closedAt: index === 2 ? now : "2026-09-20T11:00:00.000Z" },
        fx: { asOf: "2026-09-19", quotes: [] },
        entries: [
          {
            id,
            game: {
              key: "fixture",
              source: "manual",
              title: "Fixture",
              provider: "Fixture",
              imageUrl: null,
            },
            currency: "USD",
            stakeUnits: 10_000,
            badge: { kind: "none" },
            note: "",
            collectedAt: now,
            forecast: { kind: "unavailable" },
            result: { kind: "opened", payoutUnits: 0, recordedAt: now },
          },
        ],
      });
      const saved = await database.ledger.hunts.create("owner", hunt);
      if (!saved.ok) throw new Error(saved.error.message);
    }
    const preview = await database.ledger.overlays.preview("owner", HuntOverlaySettings.defaults());
    if (!preview.ok) throw new Error(preview.error.message);
    expect(preview.value.hunt?.title).toBe("Completed 2");
    expect(await database.ledger.overlays.read("owner")).toEqual({ ok: true, value: null });
    const configured = await database.ledger.overlays.saveSettings(
      "owner",
      { kind: "unconfigured" },
      HuntOverlaySettings.defaults(),
    );
    if (!configured.ok) throw new Error(configured.error.message);
    expect(configured.value.targetHuntId).toBe("00000000-0000-4000-8000-000000000002");
  } finally {
    database.close();
  }
});
