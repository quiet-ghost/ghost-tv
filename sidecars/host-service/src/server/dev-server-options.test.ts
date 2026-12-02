import { expect, test } from "bun:test";
import { ledgerDevServerOptions } from "./dev-server-options";

test("local development proxies the API without rewriting Host and keeps Vite's live-update transport", () => {
  const options = ledgerDevServerOptions(3100, { kind: "disabled" }, ":memory:", 5174);
  expect(options.hmr).toBeUndefined();
  expect(options.ws).toBeUndefined();
  expect(options.port).toBe(5174);
  expect(options.host).toBe("127.0.0.1");
  expect(options.proxy).toEqual({
    "/api": { target: "http://127.0.0.1:3100", changeOrigin: false },
  });
});
