import type { SecretBox } from "@ghost-stream/domain/host/host-workspaces.ts";
import type { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { ObsConnectionStore } from "@ghost-stream/domain/obs/obs-connection.ts";
import { createObsMonitor } from "@ghost-stream/domain/obs/obs-monitor.ts";
import type { ObsMonitor } from "@ghost-stream/domain/obs/obs-monitor.ts";
import { createSecretBox } from "../adapters/host/secret-box";
import { bunObsSocket, createObsWebSocketConnector } from "../adapters/obs/obs-websocket";
import { createOsKeychain, loadOrCreateTokenKey } from "../adapters/secrets/os-keychain";
import type { OsKeychain } from "../adapters/secrets/os-keychain";
import { keychainService } from "./owner-sign-in";

const schedule = (run: () => void, ms: number) => {
  const timer = setTimeout(run, ms);
  return () => clearTimeout(timer);
};

/**
 * The keyring-key secret box, unlocked on first use: an OBS without a password never touches the keyring. A failed
 * unlock is retried on the next use.
 */
export function lazySecretBox(keychain: OsKeychain): SecretBox {
  let loading: Promise<LedgerResult<SecretBox>> | null = null;
  const load = async () => {
    loading ??= loadOrCreateTokenKey(keychain).then((key) =>
      key.ok ? createSecretBox(key.value) : key,
    );
    const box = await loading;
    if (!box.ok) loading = null;
    return box;
  };
  return {
    async seal(context, text) {
      const box = await load();
      return box.ok ? box.value.seal(context, text) : box;
    },
    async open(context, sealed) {
      const box = await load();
      return box.ok ? box.value.open(context, sealed) : box;
    },
  };
}

/** This device's OBS monitor; call `start()` once the listeners are up. */
export function createObsRuntime(
  store: ObsConnectionStore,
  keychain: OsKeychain = createOsKeychain(keychainService),
): ObsMonitor {
  return createObsMonitor({
    store,
    box: lazySecretBox(keychain),
    connector: createObsWebSocketConnector({ socket: bunObsSocket, schedule }),
    now: () => performance.timeOrigin + performance.now(),
    schedule,
  });
}
