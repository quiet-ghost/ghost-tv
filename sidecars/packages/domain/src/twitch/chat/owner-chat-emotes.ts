import { z } from "zod";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import type { TwitchUserId } from "../auth/twitch-identity";
import { chatEmoteProviderStatusSchema, chatEmoteUrlSchema } from "./chat-emotes";
import type { ChatEmote, ChatEmoteCatalogue } from "./chat-emotes";

export const ownerChatEmoteProviderSchema = z.enum(["twitch", "7tv", "bttv", "ffz"]);
export type OwnerChatEmoteProvider = z.infer<typeof ownerChatEmoteProviderSchema>;
export const ownerChatEmoteScopeSchema = z.enum(["user", "channel", "global"]);

/** One emote's art: 1× and 2×, animated when the emote is, and the still first frame of each. */
export const ownerChatEmoteImagesSchema = z.object({
  small: chatEmoteUrlSchema,
  large: chatEmoteUrlSchema,
  still: chatEmoteUrlSchema,
  largeStill: chatEmoteUrlSchema,
});

/**
 * An emote the owner's chat can show or type. `user` emotes are the owner's own Twitch emotes (Get User Emotes, for the
 * picker; chat shows native fragments as Twitch sent them); `channel` and `global` are the channel's and everyone's
 * 7TV, BTTV and FFZ sets, which the client matches against words in messages. `group` names its picker group: the Twitch
 * channel an owned emote belongs to, "Twitch" for Twitch's own, else "Channel" or "Global".
 */
export const ownerChatEmoteSchema = z.object({
  name: z.string().min(1).max(128),
  provider: ownerChatEmoteProviderSchema,
  scope: ownerChatEmoteScopeSchema,
  group: z.string().min(1).max(64),
  images: ownerChatEmoteImagesSchema,
  animated: z.boolean(),
  /** Drawn over the emote before it (7TV zero-width, BTTV and FFZ modifiers). */
  zeroWidth: z.boolean(),
  /** Offered in the picker and completion; FFZ can hide an emote from menus while chat still shows it. */
  listed: z.boolean(),
});
export type OwnerChatEmote = z.infer<typeof ownerChatEmoteSchema>;

/** Three providers' channel and global sets (2,500 each) and 2,000 owned Twitch emotes. */
export const ownerChatEmoteLimit = 17_000;

/** A channel's emotes for the owner (`/api/chat/emotes/:channelId`); a provider that failed is named in `providers`. */
export const ownerChatEmoteSetSchema = z.object({
  channelId: twitchUserIdSchema,
  emotes: z.array(ownerChatEmoteSchema).max(ownerChatEmoteLimit),
  providers: z.array(chatEmoteProviderStatusSchema).max(7),
});
export type OwnerChatEmoteSet = z.infer<typeof ownerChatEmoteSetSchema>;

/** Channels whose names label owned emotes; more are grouped as "Other channels". */
export const ownerChatEmoteOwnerLimit = 60;

function label(emote: ChatEmote, owners: ReadonlyMap<string, string>): string {
  if (emote.provider !== "twitch") return emote.scope === "channel" ? "Channel" : "Global";
  if (emote.ownerId === null) return "Twitch";
  return owners.get(emote.ownerId) ?? "Other channels";
}

export const OwnerChatEmotes = {
  /** The channels owning the owner's Twitch emotes, most emotes first, at most `ownerChatEmoteOwnerLimit`. */
  ownerIds(catalogue: ChatEmoteCatalogue): TwitchUserId[] {
    const counts = new Map<TwitchUserId, number>();
    for (const emote of catalogue.emotes) {
      if (emote.provider !== "twitch") continue;
      const owner = twitchUserIdSchema.safeParse(emote.ownerId);
      if (owner.success) counts.set(owner.data, (counts.get(owner.data) ?? 0) + 1);
    }
    return [...counts]
      .toSorted((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
      .slice(0, ownerChatEmoteOwnerLimit)
      .map(([id]) => id);
  },
  /**
   * The catalogue as the desktop client draws it, with owned emotes labelled by `owners` (display names by Twitch user
   * ID). FFZ effect-only modifiers have no image to draw and are left out.
   */
  from(catalogue: ChatEmoteCatalogue, owners: ReadonlyMap<string, string>): OwnerChatEmoteSet {
    const emotes: OwnerChatEmote[] = [];
    for (const emote of catalogue.emotes) {
      if (emote.render.kind !== "image") continue;
      const { image, overlay } = emote.render;
      emotes.push({
        name: emote.code,
        provider: emote.provider,
        scope: emote.scope,
        group: label(emote, owners),
        images: {
          small: image.url,
          large: image.largeUrl,
          still: image.staticUrl,
          largeStill: image.largeStaticUrl,
        },
        animated: emote.animated,
        zeroWidth: overlay,
        listed: !emote.hidden,
      });
    }
    return ownerChatEmoteSetSchema.parse({
      channelId: catalogue.channelId,
      emotes: emotes.slice(0, ownerChatEmoteLimit),
      providers: catalogue.providers,
    });
  },
} as const;
