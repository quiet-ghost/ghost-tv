import { expect, it } from "bun:test";
import type { OpenTunnelClientEvent, OpenTunnelConnectOptions } from "@opentunnel/client";
import { createOpenTunnel } from "./opentunnel";

function fakeClient() {
  const calls: OpenTunnelConnectOptions[] = [];
  let stop: (() => void) | null = null;
  let fail: Error | null = null;
  let closes = 0;
  const client = {
    tunnel: {
      connect: async (options: OpenTunnelConnectOptions) => {
        calls.push(options);
        if (fail) throw fail;
        const closed = new Promise<void>((resolve) => {
          stop = resolve;
        });
        return {
          tunnel: {
            id: "abc",
            hostname: "abc.opentunnel.xyz",
            token: "t",
            privateKey: "k",
            certificate: "c",
            chain: "c",
            certificateExpiry: new Date(0),
          },
          events: (async function* () {})(),
          status: () => ({
            state: "connected" as const,
            hostname: "abc.opentunnel.xyz",
            routes: options.routes,
            connections: 0,
          }),
          urls: Object.fromEntries(
            Object.keys(options.routes).map((route) => [
              route,
              `https://${route}.abc.opentunnel.xyz`,
            ]),
          ),
          setRoutes: async () => undefined,
          closed,
          close: async () => {
            closes++;
            stop?.();
          },
        };
      },
    },
  };
  return {
    client,
    calls,
    emit: (event: OpenTunnelClientEvent) => calls.at(-1)?.onEvent?.(event),
    stopRemotely: () => stop?.(),
    failWith: (error: Error) => {
      fail = error;
    },
    closes: () => closes,
  };
}

const settle = () => new Promise((resolve) => setImmediate(resolve));

it("routes only to the remote listener and reports reconnects and unexpected stops", async () => {
  const fake = fakeClient();
  const states: string[] = [];
  const opened = await createOpenTunnel("127.0.0.1:3091", fake.client).open(
    "0123456789abcdef",
    (state) => states.push(state.kind),
  );
  if (!opened.ok) throw new Error(opened.error.message);
  expect(fake.calls[0]?.routes).toEqual({ "0123456789abcdef": "127.0.0.1:3091" });
  expect(opened.value.url).toBe("https://0123456789abcdef.abc.opentunnel.xyz");
  fake.emit({ type: "reconnecting", attempt: 1, delayMs: 250 });
  fake.emit({ type: "connected", session: "s", routes: ["0123456789abcdef"] });
  fake.stopRemotely();
  await settle();
  expect(states).toEqual(["reconnecting", "online", "stopped"]);
});

it("does not report a stop it caused, and hides SDK error text", async () => {
  const fake = fakeClient();
  const states: string[] = [];
  const tunnel = createOpenTunnel("127.0.0.1:3091", fake.client);
  const opened = await tunnel.open("0123456789abcdef", (state) => states.push(state.kind));
  if (!opened.ok) throw new Error(opened.error.message);
  await opened.value.close();
  await settle();
  expect(states).toEqual([]);
  expect(fake.closes()).toBe(1);

  fake.failWith(new Error("server said private-detail"));
  const failed = await tunnel.open("0123456789abcdef", () => undefined);
  expect(failed.ok).toBe(false);
  expect(JSON.stringify(failed)).not.toContain("private-detail");
});
