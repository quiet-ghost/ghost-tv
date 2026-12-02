import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { stat } from "node:fs/promises";
import type { Hono } from "hono";
import { executableBuild } from "@ghost-stream/domain/host/service-registration.ts";
import { createHostApi } from "../api/host/host-api";
import { createOwnerAccess } from "./owner-access";
import { removeServiceRegistration, writeServiceRegistration } from "./service-registration";

/** How a service process is reached: today's checkout access, or the standalone owner model. */
export type ServiceMode =
  | { readonly kind: "checkout" }
  | {
      readonly kind: "standalone";
      /** `service.json` in the per-user data directory. */
      readonly registrationFile: string;
      /** Loopback port of the remote listener, the only tunnel target. */
      readonly remotePort: number;
    };

export type StandaloneHost = {
  readonly resolveActor: (request: Request) => Promise<LedgerResult<LedgerActor>>;
  readonly routes: Hono;
  /** Publishes `service.json` once the listener is up and returns a single-use dashboard link. */
  register(): Promise<LedgerResult<string>>;
  unregister(): Promise<void>;
};

/** This executable's build identity; absent when it cannot be read (the client then replaces this service). */
async function runningBuild(): Promise<string | undefined> {
  try {
    const info = await stat(process.execPath);
    return executableBuild(info.size, info.mtimeMs);
  } catch {
    return undefined;
  }
}

/** Owner access and the `service.json` registration for the standalone service. */
export function createStandaloneHost(input: {
  readonly mode: Extract<ServiceMode, { kind: "standalone" }>;
  readonly port: number;
  readonly now: () => Date;
  readonly shutdown: () => void;
  /** The public Twitch client ID owner sign-in uses, or null when it is not configured. */
  readonly twitchClientId: string | null;
}): StandaloneHost {
  const access = createOwnerAccess({ port: input.port, now: input.now });
  const origin = `http://127.0.0.1:${input.port}`;
  return {
    resolveActor: access.resolve,
    routes: createHostApi({ access, shutdown: input.shutdown }),
    async register() {
      const written = await writeServiceRegistration(input.mode.registrationFile, {
        version: 1,
        pid: process.pid,
        origin,
        secret: access.secret,
        build: await runningBuild(),
        twitchClientId: input.twitchClientId,
      });
      return written.ok ? LedgerResult.ok(await access.connectLink()) : written;
    },
    unregister: () => removeServiceRegistration(input.mode.registrationFile, process.pid),
  };
}
