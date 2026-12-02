import { z } from "zod";
import { twitchUserIdSchema } from "../auth/twitch-identity";

/** UTC nanosecond timestamps compare lexically without losing Twitch event ordering. */
export const twitchEventTimeSchema = z.iso
  .datetime()
  .refine((value) => /(?:\.\d{1,9})?Z$/.test(value))
  .transform((value) => {
    const dot = value.indexOf(".");
    const seconds = dot < 0 ? value.slice(0, -1) : value.slice(0, dot);
    const fraction = dot < 0 ? "" : value.slice(dot + 1, -1);
    return `${seconds}.${fraction.padEnd(9, "0")}Z`;
  });
export const twitchEventOrderSchema = z.object({
  at: twitchEventTimeSchema,
  id: z.string().min(1).max(128),
});
/** Owner feeds retain original-channel identity and permanent bans; timeouts are not bans. */
export const twitchChannelEventSchema = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("message"),
    channelId: twitchUserIdSchema,
    sourceChannelId: twitchUserIdSchema,
    viewerId: twitchUserIdSchema,
    name: z.string().min(1).max(100),
    order: twitchEventOrderSchema,
    text: z.string().max(4096),
  }),
  z.object({
    kind: z.literal("moderation"),
    channelId: twitchUserIdSchema,
    viewerId: twitchUserIdSchema,
    name: z.string().min(1).max(100),
    order: twitchEventOrderSchema,
    action: z.enum(["ban", "unban"]),
  }),
]);
export type TwitchChannelEvent = z.infer<typeof twitchChannelEventSchema>;
export type TwitchChannelMessage = Extract<TwitchChannelEvent, { kind: "message" }>;
export type TwitchChannelModeration = Extract<TwitchChannelEvent, { kind: "moderation" }>;
