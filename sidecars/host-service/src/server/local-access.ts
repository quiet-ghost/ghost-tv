import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { TailnetNetwork } from "./tailnet-network";

type LocalAccessPolicy = {
  readonly hosts: ReadonlySet<string>;
  readonly origins: ReadonlySet<string>;
};

/** Single-user local/tailnet access relies on interface binding and the owner's tailnet policy. */
export const LocalAccess = {
  policy(
    ports: readonly number[],
    network: TailnetNetwork,
    trustedOrigin: string | null = null,
  ): LocalAccessPolicy {
    const hosts = new Set(["127.0.0.1", "localhost"]);
    if (network.kind === "connected") for (const host of network.hostnames) hosts.add(host);
    const origins = new Set(
      [...hosts].flatMap((host) => ports.map((port) => `http://${host}:${port}`)),
    );
    if (trustedOrigin !== null) origins.add(trustedOrigin);
    return { hosts, origins };
  },
  resolve(request: Request, policy: LocalAccessPolicy): LedgerResult<LedgerActor> {
    const hostname = new URL(request.url).hostname;
    const origin = request.headers.get("Origin");
    if (!policy.hosts.has(hostname) || (origin !== null && !policy.origins.has(origin))) {
      return LedgerResult.error(
        "access_denied",
        "Use one of the ledger's advertised local or Tailscale URLs. This hostname or origin is not allowed.",
      );
    }
    return LedgerResult.ok(LedgerActor.owner);
  },
} as const;
