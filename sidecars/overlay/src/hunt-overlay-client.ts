import { huntOverlayStateSchema } from "@ghost-stream/domain/overlays/hunt-overlay.ts";
import type { HuntOverlayState } from "@ghost-stream/domain/overlays/hunt-overlay.ts";

/** Only a definitive capability failure clears the last successfully displayed hunt. */
export type HuntOverlayRead =
  | { readonly kind: "ready"; readonly state: HuntOverlayState }
  | { readonly kind: "invalid" }
  | { readonly kind: "failed" };
type ReceivedOverlay = { readonly state: HuntOverlayState; readonly receivedAt: number };
/** Source connectivity is distinct from an authorized, deliberately empty source. */
export type HuntOverlayConnection =
  | { readonly kind: "loading" }
  | { readonly kind: "live"; readonly last: ReceivedOverlay }
  | { readonly kind: "stale"; readonly last: ReceivedOverlay | null }
  | { readonly kind: "invalid" };
/** Timers and transport are injected so cancellation and retries can be checked without wall-clock sleeps. */
export type HuntOverlayPolling = {
  readonly read: (secret: string, signal: AbortSignal) => Promise<HuntOverlayRead>;
  readonly schedule: (callback: () => void, delay: number) => () => void;
  readonly now: () => number;
};

/** Every response is parsed; redirects, cookies, and browser caches are unnecessary for this capability. */
export async function readHuntOverlayState(
  secret: string,
  signal: AbortSignal,
): Promise<HuntOverlayRead> {
  try {
    const response = await fetch("/state", {
      headers: { Authorization: `Bearer ${secret}` },
      signal,
      cache: "no-store",
      credentials: "omit",
      redirect: "error",
    });
    if (response.status === 401) return { kind: "invalid" };
    if (!response.ok) return { kind: "failed" };
    const parsed = huntOverlayStateSchema.safeParse(await response.json());
    return parsed.success ? { kind: "ready", state: parsed.data } : { kind: "failed" };
  } catch {
    return { kind: "failed" };
  }
}

/** Owns one request and one retry timer; stop aborts work and prevents late completions from publishing. */
export function createHuntOverlayPoller(
  secret: string,
  dependencies: HuntOverlayPolling,
  publish: (connection: HuntOverlayConnection) => void,
) {
  let stopped = false;
  let invalid = false;
  let pendingRefresh = false;
  let request: AbortController | null = null;
  let cancelTimer: (() => void) | null = null;
  let cancelDeadline: (() => void) | null = null;
  let last: ReceivedOverlay | null = null;
  let failures = 0;
  const poll = async () => {
    if (stopped || invalid || request) return;
    cancelTimer?.();
    cancelTimer = null;
    const controller = new AbortController();
    request = controller;
    const cancelTimeout = dependencies.schedule(() => controller.abort(), 5000);
    cancelDeadline = cancelTimeout;
    let result: HuntOverlayRead;
    try {
      result = await dependencies.read(secret, controller.signal);
    } catch {
      result = { kind: "failed" };
    } finally {
      cancelTimeout();
      cancelDeadline = null;
    }
    request = null;
    if (stopped) return;
    if (result.kind === "invalid") {
      invalid = true;
      last = null;
      publish({ kind: "invalid" });
      return;
    }
    if (result.kind === "ready") {
      failures = 0;
      last = { state: result.state, receivedAt: dependencies.now() };
      publish({ kind: "live", last });
    } else {
      failures += 1;
      publish({ kind: "stale", last });
    }
    const delay = pendingRefresh
      ? 0
      : failures
        ? Math.min(15_000, 2000 * 2 ** Math.min(failures - 1, 3))
        : 2000;
    pendingRefresh = false;
    cancelTimer = dependencies.schedule(() => {
      void poll();
    }, delay);
  };
  publish({ kind: "loading" });
  void poll();
  return {
    refresh() {
      if (request) pendingRefresh = true;
      else void poll();
    },
    stop() {
      stopped = true;
      cancelTimer?.();
      cancelDeadline?.();
      request?.abort();
    },
  };
}
