import { z } from "zod";
import type { TwitchChatMessage } from "./twitch-chat";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import type { TwitchUserId } from "../auth/twitch-identity";
import type { LedgerResult } from "../../ledger-result";

const cdnHosts = new Set([
  "static-cdn.jtvnw.net",
  "cdn.betterttv.net",
  "cdn.frankerfacez.com",
  "cdn.7tv.app",
]);
/** Provider payloads may select only HTTPS images on the explicit emote CDNs, never CSS or executable URLs. */
export const chatEmoteUrlSchema = z.url().refine((value) => {
  const url = new URL(value);
  return (
    url.protocol === "https:" &&
    cdnHosts.has(url.hostname) &&
    !url.username &&
    !url.password &&
    !url.port &&
    !url.hash
  );
});
export const chatEmoteEffectSchema = z.enum([
  "flip-x",
  "flip-y",
  "wide",
  "slide",
  "appear",
  "leave",
  "rotate",
  "rotate-90",
  "grayscale",
  "sepia",
  "rainbow",
  "red",
  "shake",
  "contrast",
  "jam",
  "bounce",
  "no-space",
]);
export type ChatEmoteEffect = z.infer<typeof chatEmoteEffectSchema>;
/** An emote's art at 1× (`url`, animated when the emote is) and 2× (`largeUrl`), each with a still first frame. */
export const chatEmoteImageSchema = z.object({
  url: chatEmoteUrlSchema,
  staticUrl: chatEmoteUrlSchema,
  largeUrl: chatEmoteUrlSchema,
  largeStaticUrl: chatEmoteUrlSchema,
  width: z.number().positive().max(1024),
  height: z.number().positive().max(1024),
});
export type ChatEmoteImage = z.infer<typeof chatEmoteImageSchema>;
export const chatEmoteSchema = z.object({
  provider: z.enum(["twitch", "7tv", "bttv", "ffz"]),
  id: z.string().min(1).max(256),
  code: z.string().min(1).max(128),
  scope: z.enum(["user", "channel", "global"]),
  hidden: z.boolean(),
  animated: z.boolean(),
  /** The Twitch channel a native emote belongs to (Get User Emotes' `owner_id`); null for globals and third-party sets. */
  ownerId: z
    .string()
    .regex(/^[1-9][0-9]*$/)
    .max(32)
    .nullable(),
  render: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("image"), image: chatEmoteImageSchema, overlay: z.boolean() }),
    z.object({ kind: z.literal("effect"), effects: z.array(chatEmoteEffectSchema).min(1).max(17) }),
  ]),
});
export type ChatEmote = z.infer<typeof chatEmoteSchema>;
export const chatEmoteProviderStatusSchema = z.object({
  provider: z.enum(["twitch", "7tv", "bttv", "ffz"]),
  scope: z.enum(["user", "global", "channel"]),
  state: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("ready"), count: z.number().int().nonnegative() }),
    z.object({ kind: z.literal("unavailable"), message: z.string() }),
  ]),
});
export const chatEmoteCatalogueSchema = z.object({
  channelId: z.string(),
  emotes: z.array(chatEmoteSchema).max(17000),
  providers: z.array(chatEmoteProviderStatusSchema).max(7),
});
export type ChatEmoteCatalogue = z.infer<typeof chatEmoteCatalogueSchema>;
export type ChatEmoteSet = {
  readonly emotes: readonly ChatEmote[];
  readonly status: z.infer<typeof chatEmoteProviderStatusSchema>;
};
/** Native picker emotes are actor-specific. Third-party sources use public channel IDs and never receive tokens. */
export type ChatEmoteSource = {
  thirdParty(
    provider: "7tv" | "bttv" | "ffz",
    channel: TwitchUserId | null,
  ): Promise<LedgerResult<readonly ChatEmote[]>>;
  native(
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
  ): Promise<LedgerResult<readonly ChatEmote[]>>;
};
export type ChatEmoteRun =
  | { readonly kind: "text"; readonly text: string }
  | {
      readonly kind: "group";
      readonly code: string;
      readonly image: ChatEmoteImage;
      readonly overlays: readonly ChatEmoteImage[];
      readonly effects: readonly ChatEmoteEffect[];
    };
const precedence = { twitch: 4, "7tv": 3, bttv: 2, ffz: 1 } as const;

/** Native fragments remain authoritative; only whitespace-delimited third-party codes are tokenized. */
export const ChatEmotes = {
  key(emote: Pick<ChatEmote, "provider" | "id" | "code">): string {
    return `${emote.provider}:${emote.id}:${emote.code}`;
  },
  dictionary(emotes: readonly ChatEmote[], picker = false): ReadonlyMap<string, ChatEmote> {
    const entries = new Map<string, ChatEmote>();
    const rank = (entry: ChatEmote) =>
      entry.provider === "twitch"
        ? 100
        : (entry.scope === "channel" ? 10 : 0) + precedence[entry.provider];
    for (const entry of emotes) {
      if ((!picker && entry.provider === "twitch") || (picker && entry.hidden)) continue;
      const existing = entries.get(entry.code);
      if (!existing || rank(entry) > rank(existing)) entries.set(entry.code, entry);
    }
    return entries;
  },
  render(
    message: Pick<TwitchChatMessage, "text" | "parts">,
    dictionary: ReadonlyMap<string, ChatEmote>,
  ): readonly ChatEmoteRun[] {
    const runs: ChatEmoteRun[] = [];
    let images = 0;
    const text = (value: string) => {
      const previous = runs.at(-1);
      if (
        previous?.kind === "group" &&
        previous.effects.includes("no-space") &&
        /^\s+$/.test(value)
      )
        return;
      if (previous?.kind === "text")
        runs[runs.length - 1] = { kind: "text", text: previous.text + value };
      else runs.push({ kind: "text", text: value });
    };
    const append = (emote: ChatEmote) => {
      if (emote.render.kind === "image" && !emote.render.overlay) {
        if (images >= 64) {
          text(emote.code);
          return;
        }
        images++;
        runs.push({
          kind: "group",
          code: emote.code,
          image: emote.render.image,
          overlays: [],
          effects: [],
        });
        return;
      }
      const last = runs.at(-1);
      const separator = last?.kind === "text" && /^\s+$/.test(last.text);
      const index = runs.length - (separator ? 2 : 1);
      const base = runs[index];
      if (!base || base.kind !== "group" || base.overlays.length + base.effects.length >= 24) {
        text(emote.code);
        return;
      }
      if (emote.render.kind === "image") {
        if (images >= 64) {
          text(emote.code);
          return;
        }
        images++;
      }
      if (separator) runs.pop();
      runs[index] =
        emote.render.kind === "image"
          ? {
              ...base,
              code: `${base.code} ${emote.code}`,
              overlays: [...base.overlays, emote.render.image],
            }
          : {
              ...base,
              code: `${base.code} ${emote.code}`,
              effects: [...new Set([...base.effects, ...emote.render.effects])],
            };
    };
    const parts = message.parts.length
      ? message.parts
      : [{ kind: "text" as const, text: message.text }];
    for (const part of parts) {
      if (part.kind === "emote") {
        const base = `https://static-cdn.jtvnw.net/emoticons/v2/${part.id}`;
        append({
          provider: "twitch",
          id: part.id,
          code: part.text,
          scope: "user",
          hidden: false,
          animated: part.animated,
          ownerId: null,
          render: {
            kind: "image",
            overlay: false,
            image: {
              url: `${base}/${part.animated ? "animated" : "static"}/dark/1.0`,
              staticUrl: `${base}/static/dark/1.0`,
              largeUrl: `${base}/${part.animated ? "animated" : "static"}/dark/2.0`,
              largeStaticUrl: `${base}/static/dark/2.0`,
              width: 28,
              height: 28,
            },
          },
        });
      } else if (part.kind === "literal" || part.kind === "mention") text(part.text);
      else {
        for (const token of part.text.split(/(\s+)/)) {
          if (!token) continue;
          const emote = dictionary.get(token);
          if (emote) append(emote);
          else text(token);
        }
      }
    }
    return runs;
  },
} as const;
