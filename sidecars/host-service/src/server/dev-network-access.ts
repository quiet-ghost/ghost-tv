import type { Socket } from "node:net";
import type { Plugin } from "vite";
import type { TailnetNetwork } from "./tailnet-network.ts";

/** Allows both dev URLs while rejecting other destination addresses before HTTP or HMR handling. */
export function createDevNetworkAccess(network: TailnetNetwork): Plugin {
  const addresses = new Set(["127.0.0.1", "::1"]);
  if (network.kind === "connected") addresses.add(network.ipv4);
  return {
    name: "ledger-dev-network-access",
    apply: "serve",
    configureServer(vite) {
      const server = vite.httpServer;
      if (!server) throw new Error("Ledger dev network access requires a standalone Vite server.");
      const checkConnection = (socket: Socket): void => {
        const address = socket.localAddress?.replace(/^::ffff:/, "");
        if (!address || !addresses.has(address)) socket.destroy();
      };
      server.prependListener("connection", checkConnection);
      server.once("close", () => server.removeListener("connection", checkConnection));
    },
  };
}
