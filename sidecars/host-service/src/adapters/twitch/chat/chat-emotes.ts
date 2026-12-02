import { z } from "zod";
import { chatEmoteSchema } from "@ghost-stream/domain/twitch/chat/chat-emotes.ts";
import type {
  ChatEmote,
  ChatEmoteEffect,
  ChatEmoteSource,
} from "@ghost-stream/domain/twitch/chat/chat-emotes.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const idSchema = z
  .string()
  .regex(/^[a-zA-Z0-9_-]+$/)
  .max(128);
const bttvEmote = z.object({
  id: idSchema,
  code: z.string().min(1).max(128),
  animated: z.boolean(),
  modifier: z.boolean().default(false),
});
const bttvChannel = z.object({
  channelEmotes: z.array(bttvEmote).max(2500),
  sharedEmotes: z.array(bttvEmote).max(2500),
});
const ffzEmote = z.object({
  id: z.number().int().positive(),
  name: z.string().min(1).max(128),
  width: z.number().positive().max(1024),
  height: z.number().positive().max(1024),
  urls: z.record(z.string(), z.string()),
  animated: z.record(z.string(), z.string()).optional(),
  hidden: z.boolean().default(false),
  modifier: z.boolean().default(false),
  modifier_flags: z.number().int().nonnegative().max(262143).default(0),
});
const ffzResponse = z.object({
  default_sets: z.array(z.number()).optional(),
  room: z.object({ set: z.number() }).optional(),
  sets: z.record(z.string(), z.object({ emoticons: z.array(ffzEmote).max(2500) })),
});
const sevenEmote = z.object({
  id: idSchema,
  name: z.string().min(1).max(128),
  /** The set's own flags for this emote; bit 0 makes it zero-width there (7TV `ActiveEmoteFlag.ZeroWidth`). */
  flags: z.number().int().nonnegative().default(0),
  data: z.object({
    flags: z.number().int().nonnegative(),
    animated: z.boolean(),
    host: z.object({
      url: z.string(),
      files: z
        .array(
          z.object({
            name: z.string().regex(/^[a-zA-Z0-9_.-]+$/),
            static_name: z.string().regex(/^[a-zA-Z0-9_.-]+$/),
            width: z.number().positive().max(8192),
            height: z.number().positive().max(8192),
            format: z.string(),
          }),
        )
        .max(30),
    }),
  }),
});
const sevenSet = z.object({ emotes: z.array(sevenEmote).max(2500) });
const sevenUser = z.object({
  id: idSchema,
  platform: z.literal("TWITCH"),
  emote_set: sevenSet.nullable(),
});
const nativePage = z.object({
  data: z
    .array(
      z.object({
        id: idSchema,
        name: z.string().min(1).max(128),
        format: z.array(z.string()),
        /** Empty for emotes without an owner; "0" for Twitch's globals. */
        owner_id: z.string().max(32).default(""),
      }),
    )
    .max(1000),
  pagination: z.object({ cursor: z.string().max(2048).optional() }),
});
const ffzEffects: readonly ChatEmoteEffect[] = [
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
];
const https = (url: string) => (url.startsWith("//") ? `https:${url}` : url);
const failed = () =>
  LedgerResult.error<never>(
    "request_failed",
    "Emote metadata could not be loaded or validated. Chat stays readable; retry the provider refresh later.",
  );

async function emoteResponseText(response: Response): Promise<LedgerResult<string>> {
  const reader = response.body?.getReader();
  if (!reader) return failed();
  const decoder = new TextDecoder("utf-8", { fatal: true });
  const chunks: string[] = [];
  let bytes = 0;
  try {
    for (;;) {
      const chunk = await reader.read();
      if (chunk.done) break;
      bytes += chunk.value.byteLength;
      if (bytes > 8 * 1024 * 1024) {
        await reader.cancel();
        return failed();
      }
      chunks.push(decoder.decode(chunk.value, { stream: true }));
    }
    chunks.push(decoder.decode());
    return LedgerResult.ok(chunks.join(""));
  } catch {
    return failed();
  } finally {
    reader.releaseLock();
  }
}

/** Public emote metadata is normalized independently; CDN URLs and effect flags are validated, never executed. */
export function createChatEmoteSource(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
): ChatEmoteSource {
  return {
    async thirdParty(provider, channel) {
      const scope = channel === null ? "global" : "channel";
      const url =
        provider === "bttv"
          ? `https://api.betterttv.net/3/cached/${channel === null ? "emotes/global" : `users/twitch/${channel}`}`
          : provider === "ffz"
            ? `https://api.frankerfacez.com/v1/${channel === null ? "set/global" : `room/id/${channel}`}`
            : `https://7tv.io/v3/${channel === null ? "emote-sets/global" : `users/twitch/${channel}`}`;
      try {
        const response = await fetcher(
          new Request(url, { redirect: "error", signal: AbortSignal.timeout(8000) }),
        );
        if (response.status === 404 && channel !== null) return LedgerResult.ok([]);
        if (!response.ok) return failed();
        const text = await emoteResponseText(response);
        if (!text.ok) return text;
        const body: unknown = JSON.parse(text.value);
        const emotes: ChatEmote[] = [];
        if (provider === "bttv") {
          const data =
            channel === null
              ? z.array(bttvEmote).max(2500).parse(body)
              : (() => {
                  const page = bttvChannel.parse(body);
                  return [...page.channelEmotes, ...page.sharedEmotes];
                })();
          for (const emote of data)
            emotes.push(
              chatEmoteSchema.parse({
                provider,
                scope,
                id: emote.id,
                code: emote.code,
                hidden: false,
                animated: emote.animated,
                ownerId: null,
                render: {
                  kind: "image",
                  overlay: emote.modifier,
                  image: {
                    url: `https://cdn.betterttv.net/emote/${emote.id}/1x.${emote.animated ? "webp" : "png"}`,
                    staticUrl: `https://cdn.betterttv.net/emote/${emote.id}/1x.png`,
                    largeUrl: `https://cdn.betterttv.net/emote/${emote.id}/2x.${emote.animated ? "webp" : "png"}`,
                    largeStaticUrl: `https://cdn.betterttv.net/emote/${emote.id}/2x.png`,
                    width: 28,
                    height: 28,
                  },
                },
              }),
            );
        } else if (provider === "ffz") {
          const data = ffzResponse.parse(body);
          const sets =
            channel === null ? data.default_sets : data.room ? [data.room.set] : undefined;
          if (!sets) return failed();
          for (const id of sets) {
            const set = data.sets[String(id)];
            if (!set) return failed();
            for (const emote of set.emoticons) {
              const staticUrl = emote.urls["1"];
              if (!staticUrl) return failed();
              // Small emotes have no 2× art; the 1× image stands in.
              const largeStaticUrl = emote.urls["2"] ?? staticUrl;
              const effects = ffzEffects.filter(
                (_effect, index) => (emote.modifier_flags & (2 ** (index + 1))) !== 0,
              );
              emotes.push(
                chatEmoteSchema.parse({
                  provider,
                  scope,
                  id: String(emote.id),
                  code: emote.name,
                  hidden: emote.hidden,
                  animated: emote.animated !== undefined,
                  ownerId: null,
                  render:
                    emote.modifier && effects.length
                      ? { kind: "effect", effects }
                      : {
                          kind: "image",
                          overlay: emote.modifier,
                          image: {
                            url: https(emote.animated?.["1"] ?? staticUrl),
                            staticUrl: https(staticUrl),
                            largeUrl: https(
                              emote.animated?.["2"] ?? emote.animated?.["1"] ?? largeStaticUrl,
                            ),
                            largeStaticUrl: https(largeStaticUrl),
                            width: emote.width,
                            height: emote.height,
                          },
                        },
                }),
              );
            }
          }
        } else {
          const user = channel === null ? null : sevenUser.parse(body);
          if (user && user.id !== channel) return failed();
          const data = channel === null ? sevenSet.parse(body) : user?.emote_set;
          for (const emote of data?.emotes ?? []) {
            const file = emote.data.host.files.find((entry) => entry.name === "1x.webp");
            if (!file) return failed();
            const large = emote.data.host.files.find((entry) => entry.name === "2x.webp") ?? file;
            emotes.push(
              chatEmoteSchema.parse({
                provider,
                scope,
                id: emote.id,
                code: emote.name,
                hidden: false,
                animated: emote.data.animated,
                ownerId: null,
                render: {
                  kind: "image",
                  // Zero-width is the set's choice (as Chatterino reads it), not the emote's recommendation.
                  overlay: (emote.flags & 1) !== 0,
                  image: {
                    url: `${https(emote.data.host.url)}/${file.name}`,
                    staticUrl: `${https(emote.data.host.url)}/${file.static_name}`,
                    largeUrl: `${https(emote.data.host.url)}/${large.name}`,
                    largeStaticUrl: `${https(emote.data.host.url)}/${large.static_name}`,
                    width: file.width,
                    height: file.height,
                  },
                },
              }),
            );
          }
        }
        return emotes.length <= 2500 ? LedgerResult.ok(emotes) : failed();
      } catch {
        return failed();
      }
    },
    async native(account, channel) {
      if (!account.identity.scopes.includes("user:read:emotes"))
        return LedgerResult.error(
          "access_denied",
          "Reconnect Twitch with user:read:emotes to populate your personal emote picker.",
        );
      const emotes: ChatEmote[] = [];
      const cursors = new Set<string>();
      let after: string | null = null;
      const deadline = AbortSignal.timeout(20_000);
      try {
        for (let page = 0; page < 20; page++) {
          const url = new URL("https://api.twitch.tv/helix/chat/emotes/user");
          url.search = new URLSearchParams({
            user_id: account.identity.userId,
            broadcaster_id: channel,
          }).toString();
          if (after) url.searchParams.set("after", after);
          const response = await fetcher(
            new Request(url, {
              headers: {
                Authorization: `Bearer ${account.tokens.accessToken}`,
                "Client-Id": clientId,
              },
              redirect: "error",
              signal: AbortSignal.any([deadline, AbortSignal.timeout(8000)]),
            }),
          );
          if (!response.ok) return failed();
          const text = await emoteResponseText(response);
          if (!text.ok) return text;
          const parsed = nativePage.parse(JSON.parse(text.value));
          for (const emote of parsed.data) {
            const base = `https://static-cdn.jtvnw.net/emoticons/v2/${emote.id}`;
            const motion = emote.format.includes("animated") ? "animated" : "static";
            emotes.push(
              chatEmoteSchema.parse({
                provider: "twitch",
                scope: "user",
                id: emote.id,
                code: emote.name,
                hidden: false,
                animated: motion === "animated",
                ownerId: /^[1-9][0-9]*$/.test(emote.owner_id) ? emote.owner_id : null,
                render: {
                  kind: "image",
                  overlay: false,
                  image: {
                    url: `${base}/${motion}/dark/1.0`,
                    staticUrl: `${base}/static/dark/1.0`,
                    largeUrl: `${base}/${motion}/dark/2.0`,
                    largeStaticUrl: `${base}/static/dark/2.0`,
                    width: 28,
                    height: 28,
                  },
                },
              }),
            );
          }
          if (emotes.length > 2000)
            return LedgerResult.error(
              "request_failed",
              "Your native emote inventory exceeds the 2,000-item picker limit. Native chat fragments still render normally.",
            );
          after = parsed.pagination.cursor ?? null;
          if (!after) return LedgerResult.ok(emotes);
          if (cursors.has(after)) return failed();
          cursors.add(after);
        }
        return failed();
      } catch {
        return failed();
      }
    },
  };
}
