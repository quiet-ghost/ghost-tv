import { z } from "zod";
import type { ToolGrant, ToolGrants } from "./host/tool-grants.ts";
import { toolGrants, toolGrantsSchema } from "./host/tool-grants.ts";
import { LedgerResult } from "./ledger-result.ts";
import type { TwitchUserId } from "./twitch/auth/twitch-identity.ts";

/**
 * Each install holds one workspace: its owner's. The single `owner` profile keeps the legacy dashboard's profile-shaped
 * API working until the Rune client replaces it (specs/standalone-host.md).
 */
const profileIds = ["owner"] as const;
export const ledgerProfileIdSchema = z.enum(profileIds);
export type LedgerProfileId = z.infer<typeof ledgerProfileIdSchema>;

/** Storage key for the owner's records in every owner-scoped table. */
const storageOwnerId = "owner";

/** Who is acting: the install's owner, or a paired member limited to explicit tool grants. */
export type LedgerActor =
  | { readonly role: "owner" }
  | {
      readonly role: "member";
      readonly userId: TwitchUserId;
      readonly grants: ToolGrants;
    };

export const LedgerActor = {
  owner: { role: "owner" } as const,
  member(userId: TwitchUserId, grants: ToolGrants): LedgerActor {
    return { role: "member", userId, grants };
  },
  /** The owner holds every grant; a member holds only what was granted. */
  can(actor: LedgerActor, grant: ToolGrant): boolean {
    return actor.role === "owner" || actor.grants.includes(grant);
  },
} as const;

/** What the server-resolved actor may see and do, in the legacy dashboard's profile-shaped form. */
export const profileListSchema = z
  .object({
    role: z.enum(["owner", "member"]),
    signedInProfileId: ledgerProfileIdSchema,
    profileIds: z.array(ledgerProfileIdSchema).max(1),
    importProfileIds: z.array(ledgerProfileIdSchema).max(1),
    widgetProfileIds: z.array(ledgerProfileIdSchema).max(1),
    grants: toolGrantsSchema,
  })
  .refine(
    (access) => access.importProfileIds.every((id) => access.profileIds.includes(id)),
    "Import destinations must be within the visible profiles.",
  );
export type ProfileAccess = z.infer<typeof profileListSchema>;

/** Validates the (single) workspace selection and enforces the grant each operation needs. */
export const LedgerProfile = {
  ids: profileIds,
  name(_id: LedgerProfileId): string {
    return "Owner";
  },
  ownerId(_id: LedgerProfileId): string {
    return storageOwnerId;
  },
  defaultProfile(_actor: LedgerActor): LedgerProfileId {
    return "owner";
  },
  visible(actor: LedgerActor): readonly LedgerProfileId[] {
    return LedgerActor.can(actor, "history.read") ? profileIds : [];
  },
  importable(actor: LedgerActor): readonly LedgerProfileId[] {
    return LedgerActor.can(actor, "imports") ? profileIds : [];
  },
  widgetProfiles(actor: LedgerActor): readonly LedgerProfileId[] {
    return LedgerActor.can(actor, "widgets") ? profileIds : [];
  },
  canManageHunts(actor: LedgerActor, _profileId: LedgerProfileId): boolean {
    return LedgerActor.can(actor, "hunts");
  },
  access(actor: LedgerActor): ProfileAccess {
    return {
      role: actor.role,
      signedInProfileId: "owner",
      profileIds: [...LedgerProfile.visible(actor)],
      importProfileIds: [...LedgerProfile.importable(actor)],
      widgetProfileIds: [...LedgerProfile.widgetProfiles(actor)],
      grants: actor.role === "owner" ? toolGrants : actor.grants,
    };
  },
  /** Parses the requested workspace (default: the owner's) and requires `grant`. */
  select(
    actor: LedgerActor,
    requested: string | undefined,
    grant: ToolGrant,
  ): LedgerResult<LedgerProfileId> {
    const parsed = ledgerProfileIdSchema.safeParse(requested ?? "owner");
    if (!parsed.success)
      return LedgerResult.error("invalid_input", "This install has only the owner's workspace.");
    if (!LedgerActor.can(actor, grant))
      return LedgerResult.error(
        "access_denied",
        `Your pairing does not include "${grant}". Ask the owner to grant it; nothing was changed.`,
      );
    return LedgerResult.ok(parsed.data);
  },
} as const;
