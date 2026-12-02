import { z } from "zod";
import { bonusHuntViewSchema } from "../hunts/bonus-hunt-view.ts";
import { gameCallSnapshotSchema } from "../twitch/calls/game-call-pool.ts";
import { giveawaySnapshotSchema } from "../twitch/giveaways/giveaway.ts";
import { toolGrantsSchema } from "./tool-grants.ts";
import type { ToolGrant } from "./tool-grants.ts";

/** Domains on the event stream (specs/standalone-host.md, Realtime). */
export const hostEventDomains = ["grants", "hunt", "widget-target", "giveaways", "calls"] as const;
export type HostEventDomain = (typeof hostEventDomains)[number];

/** The grant a session needs to receive a domain; null means every session receives it. */
export const hostEventGrants = {
  grants: null,
  hunt: "hunts",
  "widget-target": "widgets",
  giveaways: "giveaways",
  calls: "calls",
} as const satisfies Record<HostEventDomain, ToolGrant | null>;

/**
 * Twitch tools also depend on the owner's sign-in and, for giveaways, the actor's real moderator role; when either is
 * missing the domain explains why instead of closing the stream.
 */
const twitchTool = <S extends z.ZodType>(snapshot: S) =>
  z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("available"), snapshot }),
    z.object({ kind: z.literal("unavailable"), message: z.string() }),
  ]);

/** Each domain's value: the current state, re-read after every change (not a delta). */
export const hostEventValueSchemas = {
  grants: z.object({ role: z.enum(["owner", "member"]), grants: toolGrantsSchema }),
  /** The active hunt, ready to show (amounts formatted by the service). */
  hunt: z.object({ active: bonusHuntViewSchema.nullable() }),
  "widget-target": z.object({
    configured: z.boolean(),
    targetHuntId: z.uuid().nullable(),
  }),
  /** The first giveaway and history pages; other pages come from `/api/giveaways`. */
  giveaways: twitchTool(giveawaySnapshotSchema),
  /** The first page of each pool list; other pages come from `/api/calls`. */
  calls: twitchTool(gameCallSnapshotSchema),
} as const satisfies Record<HostEventDomain, z.ZodType>;
export type HostEventValue<D extends HostEventDomain> = z.infer<(typeof hostEventValueSchemas)[D]>;

const revisionSchema = z.number().int().nonnegative();
const versioned = <S extends z.ZodType>(value: S) => z.object({ revision: revisionSchema, value });

/** `event: snapshot`, sent on connect and whenever the session's grants change. */
export const hostEventSnapshotSchema = z.object({
  /** Changes on every service start; a new epoch means revisions restarted. */
  epoch: z.uuid(),
  domains: z.object({
    grants: versioned(hostEventValueSchemas.grants),
    hunt: versioned(hostEventValueSchemas.hunt).optional(),
    "widget-target": versioned(hostEventValueSchemas["widget-target"]).optional(),
    giveaways: versioned(hostEventValueSchemas.giveaways).optional(),
    calls: versioned(hostEventValueSchemas.calls).optional(),
  }),
});
export type HostEventSnapshot = z.infer<typeof hostEventSnapshotSchema>;

/** `event: change` for one domain the session may see. */
export const hostEventChangeSchema = z.discriminatedUnion("domain", [
  z.object({
    domain: z.literal("grants"),
    revision: revisionSchema,
    value: hostEventValueSchemas.grants,
  }),
  z.object({
    domain: z.literal("hunt"),
    revision: revisionSchema,
    value: hostEventValueSchemas.hunt,
  }),
  z.object({
    domain: z.literal("widget-target"),
    revision: revisionSchema,
    value: hostEventValueSchemas["widget-target"],
  }),
  z.object({
    domain: z.literal("giveaways"),
    revision: revisionSchema,
    value: hostEventValueSchemas.giveaways,
  }),
  z.object({
    domain: z.literal("calls"),
    revision: revisionSchema,
    value: hostEventValueSchemas.calls,
  }),
]);
export type HostEventChange = z.infer<typeof hostEventChangeSchema>;

/** `event: closed`: the stream ends and should not be reopened with the same session. */
export const hostEventClosedSchema = z.object({
  reason: z.enum(["revoked", "replaced", "shutdown"]),
  message: z.string(),
});

/** Process-local change notifications; writers publish after a successful commit. */
export type HostEvents = {
  readonly epoch: string;
  publish(...domains: readonly HostEventDomain[]): void;
  revision(domain: HostEventDomain): number;
  subscribe(listener: (domain: HostEventDomain) => void): () => void;
  /** Open subscriptions; pollers skip work while nobody listens. */
  subscribers(): number;
};

export function createHostEvents(): HostEvents {
  const revisions = new Map<HostEventDomain, number>(hostEventDomains.map((domain) => [domain, 0]));
  const listeners = new Set<(domain: HostEventDomain) => void>();
  return {
    epoch: crypto.randomUUID(),
    publish(...domains) {
      for (const domain of domains) {
        revisions.set(domain, (revisions.get(domain) ?? 0) + 1);
        for (const listener of listeners) listener(domain);
      }
    },
    revision: (domain) => revisions.get(domain) ?? 0,
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    subscribers: () => listeners.size,
  };
}
