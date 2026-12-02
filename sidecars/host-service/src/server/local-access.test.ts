import { expect, it } from "bun:test";
import { LocalAccess } from "./local-access";
import { TailnetNetwork } from "./tailnet-network";

it("allows the discovered Tailscale address and MagicDNS names without allowing unrelated hosts or origins", () => {
  const network = TailnetNetwork.parse(
    JSON.stringify({
      BackendState: "Running",
      Self: { DNSName: "dev.example.ts.net.", TailscaleIPs: ["100.64.0.10", "fd7a:115c:a1e0::1"] },
    }),
  );
  expect(network.kind).toBe("connected");
  const policy = LocalAccess.policy([3000, 5173], network);
  for (const host of ["127.0.0.1", "localhost", "100.64.0.10", "dev.example.ts.net", "dev"]) {
    const result = LocalAccess.resolve(
      new Request(`http://${host}:3000/api/workspace`, {
        headers: { Origin: `http://${host}:5173` },
      }),
      policy,
    );
    expect(result.ok).toBe(true);
  }
  expect(
    LocalAccess.resolve(new Request("http://untrusted.example:3000/api/workspace"), policy).ok,
  ).toBe(false);
  expect(
    LocalAccess.resolve(
      new Request("http://100.64.0.10:3000/api/workspace", {
        headers: { Origin: "https://untrusted.example" },
      }),
      policy,
    ).ok,
  ).toBe(false);
});

it("keeps loopback-only access when Tailscale is disabled or has no valid tailnet IPv4 address", () => {
  const network = TailnetNetwork.parse(
    JSON.stringify({
      BackendState: "Running",
      Self: { DNSName: "dev.example.ts.net.", TailscaleIPs: ["192.168.1.10"] },
    }),
  );
  expect(network.kind).toBe("unavailable");
  const policy = LocalAccess.policy([3000, 5173], network);
  expect(LocalAccess.resolve(new Request("http://127.0.0.1:3000/api/workspace"), policy).ok).toBe(
    true,
  );
  expect(LocalAccess.resolve(new Request("http://100.64.0.10:3000/api/workspace"), policy).ok).toBe(
    false,
  );
});
