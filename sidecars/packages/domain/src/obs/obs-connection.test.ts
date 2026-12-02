import { expect, it } from "bun:test";
import { obsAddress, parseObsHost } from "./obs-connection.ts";

it("accepts this computer and local-network hosts", () => {
  for (const host of [
    "127.0.0.1",
    "localhost",
    "192.168.1.20",
    "10.0.0.5",
    "172.20.1.1",
    "100.101.102.103",
    "Stream-PC.local",
    "streampc",
    "obs.home.arpa",
    "[::1]",
    "fd12:3456::1",
  ])
    expect(parseObsHost(host).ok).toBe(true);
  expect(parseObsHost(" Stream-PC.local ")).toEqual({ ok: true, value: "stream-pc.local" });
});

it("rejects public internet hosts and malformed input", () => {
  for (const host of ["8.8.8.8", "obs.example.com", "256.1.1.1", "2001:db8::1", "ws://x", "a b"])
    expect(parseObsHost(host)).toMatchObject({ ok: false, error: { code: "invalid_input" } });
});

it("brackets IPv6 in addresses", () => {
  expect(obsAddress("127.0.0.1", 4455)).toBe("127.0.0.1:4455");
  expect(obsAddress("::1", 4455)).toBe("[::1]:4455");
});
