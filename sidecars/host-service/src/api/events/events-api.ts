import { Hono } from "hono";
import { streamSSE } from "hono/streaming";
import { hostEventDomains, hostEventGrants } from "@ghost-stream/domain/host/host-events.ts";
import type {
  HostEventChange,
  HostEventDomain,
  HostEventSnapshot,
  HostEventValue,
  HostEvents,
} from "@ghost-stream/domain/host/host-events.ts";
import { toolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

/** Reads one domain's current value for an actor already allowed to see it. */
export type HostEventSources = {
  readonly [D in Exclude<HostEventDomain, "grants">]: (
    actor: LedgerActor,
  ) => Promise<LedgerResult<HostEventValue<D>>>;
};

export const hostEventLimits = {
  heartbeatMs: 20_000,
  writeDeadlineMs: 10_000,
  /** Streams per actor; opening another closes that actor's oldest. */
  perActor: 8,
  total: 64,
} as const;

const actorKey = (actor: LedgerActor) => (actor.role === "owner" ? "owner" : actor.userId);
const visible = (actor: LedgerActor, domain: HostEventDomain) => {
  const grant = hostEventGrants[domain];
  return grant === null || LedgerActor.can(actor, grant);
};
const grantsValue = (actor: LedgerActor): HostEventValue<"grants"> =>
  actor.role === "owner"
    ? { role: "owner", grants: [...toolGrants] }
    : { role: "member", grants: [...actor.grants] };
const sameGrants = (left: LedgerActor, right: LedgerActor) =>
  JSON.stringify(grantsValue(left)) === JSON.stringify(grantsValue(right));

/** One domain's value, tagged so a change event is built without casts. */
type DomainValue = {
  [D in HostEventDomain]: { readonly domain: D; readonly value: HostEventValue<D> };
}[HostEventDomain];

const tag = <V, T extends DomainValue>(result: LedgerResult<V>, wrap: (value: V) => T) =>
  result.ok ? LedgerResult.ok(wrap(result.value)) : result;

type ActorContext = { Variables: { actor: LedgerActor } };

/**
 * `GET /api/events`: one authenticated stream per open view. A snapshot of every domain the session's grants allow,
 * then a `change` with the re-read value whenever a writer publishes. A grants change re-resolves the session: a
 * revoked session gets `closed`, changed grants get a fresh snapshot. Reconnecting always starts with a snapshot.
 */
export function createEventsApi(dependencies: {
  readonly events: HostEvents;
  readonly sources: HostEventSources;
  readonly resolveActor: (request: Request) => Promise<LedgerResult<LedgerActor>>;
  readonly limits?: Partial<typeof hostEventLimits>;
}) {
  const limits = { ...hostEventLimits, ...dependencies.limits };
  const { events, sources } = dependencies;
  const open = new Map<string, Set<{ readonly replace: () => void }>>();
  let total = 0;
  const app = new Hono<ActorContext>();

  const readers = {
    grants: async (actor: LedgerActor) =>
      LedgerResult.ok({ domain: "grants", value: grantsValue(actor) }),
    hunt: async (actor: LedgerActor) =>
      tag(await sources.hunt(actor), (value) => ({ domain: "hunt", value })),
    "widget-target": async (actor: LedgerActor) =>
      tag(await sources["widget-target"](actor), (value) => ({
        domain: "widget-target",
        value,
      })),
    giveaways: async (actor: LedgerActor) =>
      tag(await sources.giveaways(actor), (value) => ({ domain: "giveaways", value })),
    calls: async (actor: LedgerActor) =>
      tag(await sources.calls(actor), (value) => ({ domain: "calls", value })),
  } satisfies Record<HostEventDomain, (actor: LedgerActor) => Promise<LedgerResult<DomainValue>>>;

  app.get("/", (context) => {
    const initial = context.get("actor");
    if (total >= limits.total)
      return ledgerFailureResponse({
        code: "request_failed",
        message: "Too many live views are open on this host. Close unused windows and retry.",
      });
    const request = context.req.raw;
    return streamSSE(context, async (stream) => {
      let actor = initial;
      let replaced = false;
      const pending = new Set<HostEventDomain>();
      let wake: (() => void) | null = null;
      const nudge = () => {
        wake?.();
        wake = null;
      };
      const entry = {
        replace: () => {
          replaced = true;
          nudge();
        },
      };
      const key = actorKey(actor);
      const peers = open.get(key) ?? new Set();
      open.set(key, peers);
      peers.add(entry);
      total++;
      for (const oldest of peers) {
        if (peers.size <= limits.perActor) break;
        peers.delete(oldest);
        oldest.replace();
      }
      const unsubscribe = events.subscribe((domain) => {
        pending.add(domain);
        nudge();
      });
      stream.onAbort(nudge);

      const send = async (event: string, data: string) => {
        const deadline = Promise.withResolvers<void>();
        const timer = setTimeout(() => {
          stream.abort();
          deadline.reject(new Error("Event stream write deadline exceeded"));
        }, limits.writeDeadlineMs);
        try {
          await Promise.race([stream.writeSSE({ event, data }), deadline.promise]);
        } finally {
          clearTimeout(timer);
        }
      };
      const fail = (message: string) => send("unavailable", JSON.stringify({ message }));

      const snapshot = async (): Promise<boolean> => {
        const domains: HostEventSnapshot["domains"] = {
          grants: { revision: events.revision("grants"), value: grantsValue(actor) },
        };
        for (const domain of hostEventDomains) {
          if (domain === "grants" || !visible(actor, domain)) continue;
          const revision = events.revision(domain);
          const read = await readers[domain](actor);
          if (!read.ok) {
            await fail(read.error.message);
            return false;
          }
          const { value } = read;
          if (value.domain === "hunt") domains.hunt = { revision, value: value.value };
          else if (value.domain === "widget-target")
            domains["widget-target"] = { revision, value: value.value };
          else if (value.domain === "giveaways")
            domains.giveaways = { revision, value: value.value };
          else if (value.domain === "calls") domains.calls = { revision, value: value.value };
        }
        const body: HostEventSnapshot = { epoch: events.epoch, domains };
        await send("snapshot", JSON.stringify(body));
        return true;
      };

      try {
        if (!(await snapshot())) return;
        while (!stream.aborted) {
          if (pending.size === 0 && !replaced) {
            const woke = Promise.withResolvers<"woke" | "heartbeat">();
            wake = () => woke.resolve("woke");
            const timer = setTimeout(() => woke.resolve("heartbeat"), limits.heartbeatMs);
            const reason = await woke.promise;
            clearTimeout(timer);
            if (reason === "heartbeat" && pending.size === 0 && !replaced) {
              await stream.write(": ping\n\n");
              continue;
            }
          }
          if (stream.aborted) return;
          if (replaced) {
            await send(
              "closed",
              JSON.stringify({
                reason: "replaced",
                message: `More than ${limits.perActor} live views are open for this account; this one was closed.`,
              }),
            );
            return;
          }
          const domains = [...pending];
          pending.clear();
          if (domains.includes("grants")) {
            const next = await dependencies.resolveActor(request);
            if (!next.ok) {
              await send(
                "closed",
                JSON.stringify({ reason: "revoked", message: next.error.message }),
              );
              return;
            }
            const changed = !sameGrants(actor, next.value);
            actor = next.value;
            if (changed) {
              if (!(await snapshot())) return;
              continue;
            }
          }
          for (const domain of domains) {
            if (domain === "grants" || !visible(actor, domain)) continue;
            const revision = events.revision(domain);
            const read = await readers[domain](actor);
            if (!read.ok) {
              await fail(read.error.message);
              return;
            }
            const change: HostEventChange = { ...read.value, revision };
            await send("change", JSON.stringify(change));
          }
        }
      } finally {
        unsubscribe();
        peers.delete(entry);
        if (peers.size === 0 && open.get(key) === peers) open.delete(key);
        total--;
      }
    });
  });
  return app;
}
