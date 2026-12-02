import { z } from "zod";
import { huntOverlayKeySchema } from "@ghost-stream/domain/overlays/hunt-overlay-credentials.ts";

const originSchema = z.url().refine((value) => {
  if (!URL.canParse(value)) return false;
  const url = new URL(value);
  return (
    value === url.origin &&
    (url.protocol === "https:" ||
      (url.protocol === "http:" && ["127.0.0.1", "localhost", "[::1]"].includes(url.hostname)))
  );
}, "Use an HTTPS origin without a path, query, credentials, or trailing slash; HTTP is allowed only for loopback testing.");
const enabledSchema = z.object({
  publicOrigin: originSchema,
  port: z.coerce.number().int().min(1024).max(65535).default(3001),
  key: huntOverlayKeySchema,
});

/** Overlay hosting is explicitly disabled or fully configured; partial credentials never enable a listener. */
export const huntOverlayHostingSchema = z
  .object({
    HUNT_OVERLAY_PUBLIC_ORIGIN: z.string().optional(),
    HUNT_OVERLAY_PORT: z.string().optional(),
    HUNT_OVERLAY_KEY: z.string().optional(),
  })
  .transform((input, context) => {
    if (
      input.HUNT_OVERLAY_PUBLIC_ORIGIN === undefined &&
      input.HUNT_OVERLAY_PORT === undefined &&
      input.HUNT_OVERLAY_KEY === undefined
    )
      return { kind: "disabled" as const };
    const parsed = enabledSchema.safeParse({
      publicOrigin: input.HUNT_OVERLAY_PUBLIC_ORIGIN,
      port: input.HUNT_OVERLAY_PORT,
      key: input.HUNT_OVERLAY_KEY,
    });
    if (!parsed.success) {
      const fields = new Map([
        ["publicOrigin", "HUNT_OVERLAY_PUBLIC_ORIGIN"],
        ["port", "HUNT_OVERLAY_PORT"],
        ["key", "HUNT_OVERLAY_KEY"],
      ]);
      for (const issue of parsed.error.issues) {
        const field = fields.get(String(issue.path[0])) ?? "HUNT_OVERLAY_PUBLIC_ORIGIN";
        context.addIssue({
          code: "custom",
          path: [field],
          message: `${field}: ${field === "HUNT_OVERLAY_KEY" ? "Set a persistent 32-byte key encoded as 64 hexadecimal characters." : issue.message}`,
        });
      }
      return z.NEVER;
    }
    return { kind: "enabled" as const, ...parsed.data };
  });
