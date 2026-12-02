import { z } from "zod";

const statusSchema = z.object({
  BackendState: z.string(),
  Self: z.object({ TailscaleIPs: z.array(z.string()), DNSName: z.string().default("") }).nullish(),
});
const hostnameSchema = z
  .string()
  .max(253)
  .regex(/^[a-z0-9-]+(?:\.[a-z0-9-]+)*$/);

/** Tailnet availability is explicit; an unavailable interface never becomes a wildcard listener. */
export type TailnetNetwork =
  | { readonly kind: "disabled" }
  | { readonly kind: "unavailable"; readonly reason: string }
  | { readonly kind: "connected"; readonly ipv4: string; readonly hostnames: readonly string[] };

function isTailnetIpv4(address: string): boolean {
  const octets = address.split(".");
  const second = Number(octets[1]);
  return (
    z.ipv4().safeParse(address).success && octets[0] === "100" && second >= 64 && second <= 127
  );
}

/** Only this node's validated address and MagicDNS aliases enter the host allowlist. */
export const TailnetNetwork = {
  parse(text: string): TailnetNetwork {
    try {
      const payload: unknown = JSON.parse(text);
      const status = statusSchema.safeParse(payload);
      if (!status.success || status.data.BackendState !== "Running" || !status.data.Self) {
        return {
          kind: "unavailable",
          reason:
            "Tailscale is not connected. Connect it and restart the app to enable phone access.",
        };
      }
      const ipv4 = status.data.Self.TailscaleIPs.find(isTailnetIpv4);
      if (!ipv4)
        return {
          kind: "unavailable",
          reason:
            "Tailscale has no usable IPv4 address. Check tailscale status and restart the app.",
        };
      const hostnames = [ipv4];
      const dns = status.data.Self.DNSName.replace(/\.$/, "").toLowerCase();
      if (dns) {
        if (!hostnameSchema.safeParse(dns).success)
          return {
            kind: "unavailable",
            reason:
              "Tailscale returned an invalid DNS name. Check tailscale status before enabling remote access.",
          };
        hostnames.push(dns);
        const shortName = dns.split(".")[0];
        if (shortName) hostnames.push(shortName);
      }
      return { kind: "connected", ipv4, hostnames: [...new Set(hostnames)] };
    } catch {
      return {
        kind: "unavailable",
        reason: "Could not read Tailscale status. Check tailscale status and restart the app.",
      };
    }
  },
} as const;

/** Read-only discovery uses Bun; starting the app never changes Tailscale Serve or ACLs. */
export async function discoverTailnetNetwork(enabled: boolean): Promise<TailnetNetwork> {
  if (!enabled) return { kind: "disabled" };
  const executable = Bun.which("tailscale");
  if (!executable)
    return {
      kind: "unavailable",
      reason: "The tailscale command is not installed. Local access remains available.",
    };
  try {
    const child = Bun.spawn([executable, "status", "--json"], {
      stdout: "pipe",
      stderr: "pipe",
      timeout: 3000,
      maxBuffer: 2 * 1024 * 1024,
    });
    const [text, code] = await Promise.all([
      new Response(child.stdout).text(),
      child.exited,
      new Response(child.stderr).text(),
    ]);
    if (code !== 0)
      return {
        kind: "unavailable",
        reason: "Tailscale status failed. Check tailscale status; local access remains available.",
      };
    return TailnetNetwork.parse(text);
  } catch {
    return {
      kind: "unavailable",
      reason:
        "Tailscale discovery failed. Check the local Tailscale service; local access remains available.",
    };
  }
}
