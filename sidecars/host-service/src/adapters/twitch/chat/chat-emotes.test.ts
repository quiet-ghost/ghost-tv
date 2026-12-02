import { expect, it } from "bun:test";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createChatEmoteSource } from "./chat-emotes";
import { ChatEmotes } from "@ghost-stream/domain/twitch/chat/chat-emotes.ts";
import type { ChatEmote } from "@ghost-stream/domain/twitch/chat/chat-emotes.ts";
import { createChatEmoteService } from "@ghost-stream/domain/twitch/chat/chat-emote-service.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { z } from "zod";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";

const providerResponseSchema = z.json();

const channel = twitchUserIdSchema.parse("202");
const actor = twitchUserIdSchema.parse("101");
const image = {
  url: "https://cdn.7tv.app/emote/base/1x.webp",
  staticUrl: "https://cdn.7tv.app/emote/base/1x_static.webp",
  largeUrl: "https://cdn.7tv.app/emote/base/2x.webp",
  largeStaticUrl: "https://cdn.7tv.app/emote/base/2x_static.webp",
  width: 32,
  height: 32,
};
const base: ChatEmote = {
  provider: "7tv",
  scope: "global",
  id: "base",
  code: "Base",
  hidden: false,
  animated: true,
  ownerId: null,
  render: { kind: "image", image, overlay: false },
};
const account: TwitchAuthorizedAccount = {
  identity: {
    userId: actor,
    actor: LedgerActor.owner,
    login: "ghost",
    scopes: ["user:read:emotes"],
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "ghost-token", refreshToken: "ghost-refresh" },
  account: {
    userId: actor,
    login: "ghost",
    scopes: ["user:read:emotes"],
    expiresAt: 1000,
    validatedAt: 0,
    revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  },
};

it("keeps native fragments authoritative, composes overlays/effects, and preserves unrecognized text", () => {
  const dictionary = ChatEmotes.dictionary([
    base,
    {
      ...base,
      provider: "bttv",
      scope: "channel",
      id: "channel",
      render: {
        kind: "image",
        image: { ...image, url: "https://cdn.betterttv.net/emote/channel/1x.png" },
        overlay: false,
      },
    },
    { ...base, code: "Overlay", id: "overlay", render: { kind: "image", image, overlay: true } },
    {
      ...base,
      provider: "ffz",
      code: "Flip",
      id: "flip",
      render: { kind: "effect", effects: ["flip-x"] },
    },
    { ...base, provider: "twitch", code: "NativeOnly", id: "25" },
  ]);
  expect(dictionary.get("Base")?.id).toBe("channel");
  const runs = ChatEmotes.render({ text: "Base Overlay Flip NativeOnly", parts: [] }, dictionary);
  expect(runs[0]).toMatchObject({ kind: "group", effects: ["flip-x"], overlays: [image] });
  expect(runs[1]).toEqual({ kind: "text", text: " NativeOnly" });
  expect(ChatEmotes.render({ text: "Overlay", parts: [] }, dictionary)).toEqual([
    { kind: "text", text: "Overlay" },
  ]);
  expect(
    ChatEmotes.render({ text: "Base", parts: [{ kind: "literal", text: "Base" }] }, dictionary),
  ).toEqual([{ kind: "text", text: "Base" }]);
  expect(
    ChatEmotes.render(
      { text: "Base", parts: [{ kind: "emote", id: "25", text: "Base", animated: true }] },
      dictionary,
    )[0],
  ).toMatchObject({
    kind: "group",
    image: { url: "https://static-cdn.jtvnw.net/emoticons/v2/25/animated/dark/1.0" },
  });
  const bounded = ChatEmotes.render(
    { text: Array(100).fill("Base").join(" "), parts: [] },
    dictionary,
  );
  expect(bounded.filter((run) => run.kind === "group")).toHaveLength(64);
  expect(bounded.at(-1)?.kind).toBe("text");
});

it("normalizes provider metadata and refuses untrusted image hosts or CSS", async () => {
  const responses = new Map<string, z.infer<typeof providerResponseSchema>>([
    ["api.betterttv.net", [{ id: "abc", code: "Overlay", animated: true, modifier: true }]],
    [
      "api.frankerfacez.com",
      {
        default_sets: [1],
        sets: {
          "1": {
            emoticons: [
              {
                id: 1,
                name: "Flip",
                width: 32,
                height: 32,
                urls: { "1": "//cdn.frankerfacez.com/emote/1/1" },
                modifier: true,
                modifier_flags: 3,
                css: "url(https://attacker.example)",
              },
            ],
          },
        },
      },
    ],
    [
      "7tv.io",
      {
        emotes: [
          {
            id: "ULID123",
            name: "PET",
            flags: 1,
            data: {
              flags: 0,
              animated: true,
              host: {
                url: "//cdn.7tv.app/emote/ULID123",
                files: [
                  {
                    name: "1x.webp",
                    static_name: "1x_static.webp",
                    width: 32,
                    height: 32,
                    format: "WEBP",
                  },
                  {
                    name: "2x.webp",
                    static_name: "2x_static.webp",
                    width: 64,
                    height: 64,
                    format: "WEBP",
                  },
                ],
              },
            },
          },
          {
            id: "ULID124",
            name: "Recommended",
            data: {
              // Recommended as zero-width, but this set did not make it one.
              flags: 256,
              animated: false,
              host: {
                url: "//cdn.7tv.app/emote/ULID124",
                files: [
                  {
                    name: "1x.webp",
                    static_name: "1x_static.webp",
                    width: 32,
                    height: 32,
                    format: "WEBP",
                  },
                ],
              },
            },
          },
        ],
      },
    ],
  ]);
  const source = createChatEmoteSource(
    async (request) => Response.json(responses.get(new URL(request.url).hostname)),
    "app",
  );
  const bttv = await source.thirdParty("bttv", null);
  expect(bttv).toMatchObject({
    ok: true,
    value: [
      {
        render: {
          kind: "image",
          overlay: true,
          image: {
            staticUrl: "https://cdn.betterttv.net/emote/abc/1x.png",
            largeUrl: "https://cdn.betterttv.net/emote/abc/2x.webp",
            largeStaticUrl: "https://cdn.betterttv.net/emote/abc/2x.png",
          },
        },
        animated: true,
      },
    ],
  });
  expect(await source.thirdParty("ffz", null)).toMatchObject({
    ok: true,
    value: [{ render: { kind: "effect", effects: ["flip-x"] } }],
  });
  expect(await source.thirdParty("7tv", null)).toMatchObject({
    ok: true,
    value: [
      {
        animated: true,
        render: {
          kind: "image",
          overlay: true,
          image: {
            largeUrl: "https://cdn.7tv.app/emote/ULID123/2x.webp",
            largeStaticUrl: "https://cdn.7tv.app/emote/ULID123/2x_static.webp",
          },
        },
      },
      // Without 2× art the 1× image stands in.
      {
        animated: false,
        render: {
          kind: "image",
          overlay: false,
          image: { largeUrl: "https://cdn.7tv.app/emote/ULID124/1x.webp" },
        },
      },
    ],
  });
  responses.set("7tv.io", {
    emotes: [
      {
        id: "bad",
        name: "bad",
        data: {
          flags: 0,
          animated: false,
          host: {
            url: "https://attacker.example",
            files: [
              {
                name: "1x.webp",
                static_name: "1x_static.webp",
                width: 32,
                height: 32,
                format: "WEBP",
              },
            ],
          },
        },
      },
    ],
  });
  expect((await source.thirdParty("7tv", null)).ok).toBe(false);
  responses.set("7tv.io", {});
  expect((await source.thirdParty("7tv", channel)).ok).toBe(false);
});

it("fetches native emotes as the acting user and isolates provider failures behind bounded shared caches", async () => {
  const requests: Request[] = [];
  const source = createChatEmoteSource(async (request) => {
    requests.push(request);
    if (new URL(request.url).hostname === "api.twitch.tv")
      return Response.json({
        data: [
          { id: "25", name: "Kappa", format: ["static"], owner_id: "0" },
          { id: "300", name: "memberaHype", format: ["static", "animated"], owner_id: "4004" },
        ],
        pagination: {},
      });
    return new Response(null, { status: 503 });
  }, "app");
  const service = createChatEmoteService(
    source,
    { authorize: () => LedgerResult.ok(undefined) },
    () => 1000,
  );
  const result = await service.catalogue(account, channel);
  if (!result.ok) throw new Error(result.error.message);
  expect(
    result.value.providers.filter((provider) => provider.state.kind === "unavailable"),
  ).toHaveLength(6);
  expect(result.value.emotes[0]?.code).toBe("Kappa");
  // Globals have no owner; a channel's emote names it, and animated art is used where there is some.
  expect(result.value.emotes.slice(0, 2)).toMatchObject([
    { ownerId: null, animated: false },
    {
      ownerId: "4004",
      animated: true,
      render: {
        image: {
          largeUrl: "https://static-cdn.jtvnw.net/emoticons/v2/300/animated/dark/2.0",
          largeStaticUrl: "https://static-cdn.jtvnw.net/emoticons/v2/300/static/dark/2.0",
        },
      },
    },
  ]);
  const native = requests.find((request) => new URL(request.url).hostname === "api.twitch.tv");
  expect(native?.headers.get("Authorization")).toBe("Bearer ghost-token");
  expect(native && new URL(native.url).searchParams.get("user_id")).toBe(actor);
  await service.catalogue(account, channel);
  expect(requests).toHaveLength(7);
});

it("cancels oversized provider metadata before parsing it", async () => {
  let cancelled = false;
  const source = createChatEmoteSource(
    async () =>
      new Response(
        new ReadableStream<Uint8Array>({
          start(controller) {
            controller.enqueue(new Uint8Array(8 * 1024 * 1024 + 1));
          },
          cancel() {
            cancelled = true;
          },
        }),
      ),
    "app",
  );
  expect((await source.thirdParty("7tv", null)).ok).toBe(false);
  expect(cancelled).toBe(true);
});
