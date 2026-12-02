import { z } from "zod";

/**
 * Per-tool permissions an owner gives a paired member. Twitch moderation is deliberately absent: it always comes
 * from the member's own Twitch role and token.
 */
export const toolGrants = [
  "giveaways",
  "hunts",
  "calls",
  "widgets",
  "history.read",
  "imports",
  "pairings.manage",
] as const;
export const toolGrantSchema = z.enum(toolGrants);
export type ToolGrant = z.infer<typeof toolGrantSchema>;

/** A normalized, duplicate-free grant list in canonical order. */
export type ToolGrants = readonly ToolGrant[];

export const ToolGrants = {
  /** Canonical order, no duplicates; `imports` implies `history.read` (imports preview the owner's history). */
  normalize(grants: Iterable<ToolGrant>): ToolGrants {
    const held = new Set(grants);
    if (held.has("imports")) held.add("history.read");
    return toolGrants.filter((grant) => held.has(grant));
  },
  /** A member holding `pairings.manage` may hand out only grants it holds itself. */
  delegable(granter: ToolGrants, requested: ToolGrants): boolean {
    return requested.every((grant) => granter.includes(grant));
  },
} as const;

/** Storage and API boundary for a member's grant list. */
export const toolGrantsSchema = z
  .array(toolGrantSchema)
  .max(toolGrants.length)
  .transform((grants) => ToolGrants.normalize(grants));
