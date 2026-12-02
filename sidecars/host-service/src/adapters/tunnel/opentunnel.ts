import { create } from "@opentunnel/client";
import type { OpenTunnelClientEvent, OpenTunnelPromiseClient } from "@opentunnel/client";
import type { HostTunnel } from "@ghost-stream/domain/host/host-remote.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const unreachable = () =>
  LedgerResult.error<never>(
    "request_failed",
    "Could not open the tunnel (opentunnel.xyz, or OPENTUNNEL_API when set). Check the internet connection; hosting retries automatically and this device's data is unchanged.",
  );

/**
 * OpenTunnel route to the remote listener, as OpenCode's remote tunnel does: the device's default tunnel profile
 * (stored by the SDK under XDG data), one route per install. The SDK reconnects on its own after the first attach.
 */
export function createOpenTunnel(
  target: string,
  client: { readonly tunnel: Pick<OpenTunnelPromiseClient["tunnel"], "connect"> } = create(),
): HostTunnel {
  return {
    async open(route, onState) {
      let attached = false;
      const onEvent = (event: OpenTunnelClientEvent) => {
        if (!attached) return;
        if (event.type === "connected") onState({ kind: "online" });
        else if (event.type === "reconnecting" || event.type === "disconnected")
          onState({ kind: "reconnecting" });
      };
      try {
        const connection = await client.tunnel.connect({ routes: { [route]: target }, onEvent });
        const url = connection.urls[route];
        if (!url) {
          await connection.close();
          return unreachable();
        }
        attached = true;
        let closing = false;
        void connection.closed
          .catch(() => undefined)
          .then(() => {
            if (!closing) onState({ kind: "stopped" });
          });
        return LedgerResult.ok({
          url,
          async close() {
            closing = true;
            await connection.close().catch(() => undefined);
          },
        });
      } catch (error) {
        // SDK errors can include server text; only the name is logged.
        console.error("opentunnel_connect_failed", {
          cause: error instanceof Error ? error.name : "unknown",
        });
        return unreachable();
      }
    },
  };
}
