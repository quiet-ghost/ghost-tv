import { z } from "zod";
import { HuntOverlaySettings } from "./hunt-overlay-settings";
import { huntOverlayCredentialSchema } from "./hunt-overlay-credentials";
import type { HuntOverlayCredential } from "./hunt-overlay-credentials";
import type { HuntOverlaySnapshot } from "./hunt-overlay";
import type { LedgerResult } from "../ledger-result";

/** Unconfigured means an absent row, never an unconditional overwrite. */
export const huntOverlayExpectedSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("unconfigured") }),
  z.strictObject({ kind: z.literal("configured"), revision: z.number().int().nonnegative() }),
]);
/** Persistent source state includes private credentials and must not be serialized to clients. */
export const huntOverlayRecordSchema = z.object({
  ownerId: z.string().min(1),
  revision: z.number().int().nonnegative(),
  targetHuntId: z.uuid().nullable(),
  settings: HuntOverlaySettings.schema,
  link: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("disabled") }),
    z.object({ kind: z.literal("active"), credential: huntOverlayCredentialSchema }),
  ]),
});
/** Management status intentionally omits owner identifiers, digests, and encrypted secrets. */
export const huntOverlayManagementSchema = z.object({
  runtime: z.enum(["ready", "setup-required"]),
  configuration: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("unconfigured"), settings: HuntOverlaySettings.schema }),
    z.object({
      kind: z.literal("configured"),
      revision: z.number().int().nonnegative(),
      settings: HuntOverlaySettings.schema,
      link: z.enum(["active", "disabled"]),
      targetHuntId: z.uuid().nullable(),
    }),
  ]),
});
/** A revision guard travels with every owner mutation. */
export type HuntOverlayExpected = z.infer<typeof huntOverlayExpectedSchema>;
/** Internal persisted source state, parsed by storage. */
export type HuntOverlayRecord = z.infer<typeof huntOverlayRecordSchema>;
/** Authenticated source-management response, safe for the owner UI. */
export type HuntOverlayManagement = z.infer<typeof huntOverlayManagementSchema>;
/** Owner-scoped storage atomically resolves credentials, settings, and the sticky hunt target. */
export interface HuntOverlayStore {
  read(ownerId: string): Promise<LedgerResult<HuntOverlayRecord | null>>;
  saveSettings(
    ownerId: string,
    expected: HuntOverlayExpected,
    settings: HuntOverlaySettings,
  ): Promise<LedgerResult<HuntOverlayRecord>>;
  replaceLink(
    ownerId: string,
    expected: HuntOverlayExpected,
    credential: HuntOverlayCredential,
  ): Promise<LedgerResult<HuntOverlayRecord>>;
  revokeLink(
    ownerId: string,
    expected: HuntOverlayExpected,
  ): Promise<LedgerResult<HuntOverlayRecord>>;
  selectHunt(
    ownerId: string,
    expected: HuntOverlayExpected,
    huntId: string | null,
  ): Promise<LedgerResult<HuntOverlayRecord>>;
  readAuthorizedSnapshot(digest: string): Promise<LedgerResult<HuntOverlaySnapshot>>;
  preview(
    ownerId: string,
    settings: HuntOverlaySettings,
  ): Promise<LedgerResult<HuntOverlaySnapshot>>;
}
