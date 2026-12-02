import { bonusHuntSchema } from "../hunts/bonus-hunt.ts";
import { HuntOverlay } from "./hunt-overlay.ts";
import type { HuntOverlayState } from "./hunt-overlay.ts";
import type { HuntOverlaySettings } from "./hunt-overlay-settings.ts";

const timestamp = "2026-01-01T12:00:00.000Z";
const sample = bonusHuntSchema.parse({
  id: "00000000-0000-4000-8000-000000000000",
  profileId: "owner",
  title: "Bonus hunt preview",
  currency: "USD",
  startTargetUnits: 10_000_000,
  fallbackExpectedX: "100",
  createdAt: timestamp,
  updatedAt: timestamp,
  revision: 0,
  lastResultEntryId: "00000000-0000-4000-8000-000000000001",
  phase: { kind: "opening", currentEntryId: "00000000-0000-4000-8000-000000000002" },
  fx: { asOf: "2026-01-01", quotes: [] },
  entries: ["Gates of Olympus", "Sweet Bonanza", "The Dog House", "Big Bass Bonanza"].map(
    (title, index) => ({
      id: `00000000-0000-4000-8000-${String(index + 1).padStart(12, "0")}`,
      game: {
        key: `preview-${index}`,
        source: "manual",
        title,
        provider: "Sample",
        imageUrl: null,
      },
      currency: "USD",
      stakeUnits: (index + 1) * 5000,
      badge: { kind: "none" },
      note: "",
      collectedAt: timestamp,
      forecast: { kind: "fallback", expectedX: "100" },
      result:
        index === 0
          ? { kind: "opened", payoutUnits: 1_800_000, recordedAt: timestamp }
          : { kind: "unopened" },
    }),
  ),
});

/** A fictional hunt for previews (dashboard and desktop); it never reaches storage or the public source endpoint. */
export function createHuntOverlayPreview(settings: HuntOverlaySettings): HuntOverlayState {
  return HuntOverlay.project({ revision: 0, settings, hunt: sample });
}
