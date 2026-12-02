import { z } from "zod";

/** How a desktop client finds and authenticates to the running service (`service.json` in the data folder). */
export const serviceRegistrationSchema = z.object({
  version: z.literal(1),
  pid: z.number().int().positive(),
  origin: z.url({ protocol: /^http$/, hostname: /^127\.0\.0\.1$/ }),
  secret: z.string().regex(/^[a-f0-9]{64}$/),
  /**
   * The running executable as `<bytes>:<modified ms>`. A client whose service program differs (a newer build or an
   * update) stops this service and starts its own, instead of talking to an older API. Absent before 2026-11-10.
   */
  build: z
    .string()
    .regex(/^\d+:\d+$/)
    .optional(),
  /**
   * The public Twitch client ID the service signs in with, or null when sign-in is not configured. A client set up
   * with a different one replaces this service, so a service started without it cannot strand the app. Absent before
   * 2026-11-11.
   */
  twitchClientId: z.string().min(1).max(64).nullable().optional(),
});

/** `<bytes>:<modified ms>` of an executable, as the service and the desktop client both compute it. */
export function executableBuild(size: number, modifiedMs: number): string {
  return `${size}:${Math.floor(modifiedMs)}`;
}
export type ServiceRegistration = z.infer<typeof serviceRegistrationSchema>;
