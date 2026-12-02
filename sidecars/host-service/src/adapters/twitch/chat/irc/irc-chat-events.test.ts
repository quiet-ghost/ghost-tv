import { describe, expect, it } from "bun:test";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchChatEvent } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import { ircChatEvents, ircMessageParts } from "./irc-chat-events";
import type { IrcChatContext } from "./irc-chat-events";
import { IrcMessage } from "./irc-message";

const user = (value: string) => twitchUserIdSchema.parse(value);
const channel = user("12345678");
const context: IrcChatContext = {
  userOf: (login) => (login === "sampleviewer" ? twitchUserIdSchema.parse("1001") : undefined),
  channelName: (id) => (id === "4004" ? "membera" : undefined),
};

function read(line: string): readonly TwitchChatEvent[] {
  const message = IrcMessage.parse(line);
  if (!message) throw new Error("not an IRC line");
  const result = ircChatEvents(message, channel, context);
  if (result.kind !== "events") throw new Error(`expected events, got ${result.kind}`);
  return result.events;
}
function only(line: string) {
  const [event] = read(line);
  if (event?.kind !== "message") throw new Error("expected one message");
  return event.message;
}

describe("IrcMessage.parse", () => {
  it("reads tags, prefix, command and trailing parameter, unescaping tag values", () => {
    const message = IrcMessage.parse(
      String.raw`@display-name=Ronni;system-msg=a\sb\:c\\d\ne\r;empty=;bare :ronni!ronni@ronni.tmi.twitch.tv PRIVMSG #dallas :Kappa :) hi`,
    );
    expect(message?.command).toBe("PRIVMSG");
    expect(message?.source).toBe("ronni");
    expect(message?.params).toEqual(["#dallas", "Kappa :) hi"]);
    expect(message?.tags.get("system-msg")).toBe("a b;c\\d\ne\r");
    expect(message?.tags.get("empty")).toBe("");
    expect(message?.tags.get("bare")).toBe("");
  });

  it("reads server lines without tags and splits frames into lines", () => {
    expect(IrcMessage.parse("PING :tmi.twitch.tv")).toEqual({
      tags: new Map(),
      source: null,
      command: "PING",
      params: ["tmi.twitch.tv"],
    });
    expect(IrcMessage.parse(":tmi.twitch.tv 001 justinfan1 :Welcome, GLHF!")?.params).toEqual([
      "justinfan1",
      "Welcome, GLHF!",
    ]);
    expect(IrcMessage.lines(":a 001 x :y\r\nPING :tmi.twitch.tv\r\n")).toHaveLength(2);
    expect(IrcMessage.parse("")).toBeNull();
    expect(IrcMessage.parse("@only-tags")).toBeNull();
  });
});

describe("PRIVMSG", () => {
  it("maps Twitch's documented example to the EventSub message shape", () => {
    const message = only(
      "@badge-info=;badges=turbo/1;color=#0D4200;display-name=ronni;emotes=25:0-4,12-16/1902:6-10;id=b34ccfc7-4977-403a-8a94-33c6bac34fb8;mod=0;room-id=12345678;subscriber=0;tmi-sent-ts=1507246572675;turbo=1;user-id=1337;user-type=global_mod :ronni!ronni@ronni.tmi.twitch.tv PRIVMSG #ronni :Kappa Keepo Kappa",
    );
    expect(message).toEqual({
      id: "b34ccfc7-4977-403a-8a94-33c6bac34fb8",
      channelId: channel,
      userId: twitchUserIdSchema.parse("1337"),
      name: "ronni",
      login: "ronni",
      text: "Kappa Keepo Kappa",
      color: "#0D4200",
      badges: [{ setId: "turbo", version: "1" }],
      parts: [
        { kind: "emote", text: "Kappa", id: "25", animated: false },
        { kind: "text", text: " " },
        { kind: "emote", text: "Keepo", id: "1902", animated: false },
        { kind: "text", text: " " },
        { kind: "emote", text: "Kappa", id: "25", animated: false },
      ],
      reply: null,
      source: null,
    });
  });

  it("carries subscribed months, replies, bits, rewards, styles and shared-chat sources", () => {
    const message = only(
      "@badge-info=subscriber/14;badges=subscriber/12,bits/100;bits=100;color=;custom-reward-id=f1a2;display-name=MemberA;emotes=;first-msg=0;id=m1;msg-id=highlighted-message;reply-parent-display-name=SampleViewer;reply-parent-msg-body=calls\\sare\\sopen;reply-parent-msg-id=p1;reply-parent-user-id=1001;reply-parent-user-login=sampleviewer;room-id=12345678;source-room-id=4004;user-id=3003 :membera!membera@membera.tmi.twitch.tv PRIVMSG #dallas :@SampleViewer cheer100 nice",
    );
    expect(message.badges).toEqual([
      { setId: "subscriber", version: "12", months: 14 },
      { setId: "bits", version: "100" },
    ]);
    expect(message.color).toBeNull();
    expect(message.reply).toEqual({
      messageId: "p1",
      userId: user("1001"),
      name: "SampleViewer",
      login: "sampleviewer",
      text: "calls are open",
    });
    expect(message.bits).toBe(100);
    expect(message.rewardId).toBe("f1a2");
    expect(message.style).toBe("highlighted");
    expect(message.source).toEqual({ channelId: user("4004"), name: "membera" });
    // A login seen in chat becomes a mention; an unknown one stays text.
    expect(message.parts).toEqual([
      { kind: "mention", userId: user("1001"), text: "@SampleViewer" },
      { kind: "text", text: " cheer100 nice" },
    ]);
  });

  it("marks a first message as an intro and a power-up effect, and unwraps /me", () => {
    const intro = only(
      "@first-msg=1;id=m2;room-id=12345678;user-id=3003 :new!new@new.tmi.twitch.tv PRIVMSG #dallas :\u0001ACTION waves Kappa\u0001",
    );
    expect(intro.style).toBe("intro");
    expect(intro.text).toBe("waves Kappa");
    const effect = only(
      "@animated-message-id=sim;id=m3;room-id=12345678;user-id=3003 :new!new@new.tmi.twitch.tv PRIVMSG #dallas :wow",
    );
    expect(effect.style).toBe("effect");
    // Emote positions in /me count from after "ACTION ".
    expect(
      only(
        "@emotes=25:6-10;id=m4;room-id=12345678;user-id=3003 :new!new@new.tmi.twitch.tv PRIVMSG #dallas :\u0001ACTION waves Kappa\u0001",
      ).parts,
    ).toEqual([
      { kind: "text", text: "waves " },
      { kind: "emote", text: "Kappa", id: "25", animated: false },
    ]);
  });

  it("refuses a line for another room or without a sender", () => {
    const other = IrcMessage.parse(
      "@id=m5;room-id=999;user-id=3003 :a!a@a.tmi.twitch.tv PRIVMSG #dallas :hi",
    );
    const anonymous = IrcMessage.parse("@id=m6;room-id=12345678 :a!a@a PRIVMSG #dallas :hi");
    if (!other || !anonymous) throw new Error("parse");
    expect(ircChatEvents(other, channel, context).kind).toBe("unreadable");
    expect(ircChatEvents(anonymous, channel, context).kind).toBe("unreadable");
  });
});

describe("emote positions", () => {
  it("count code points, so emoji and other astral characters before an emote do not shift it", () => {
    // "😀 " is two code points but three UTF-16 units; 👍🏽 is two code points (the skin tone is its own).
    expect(ircMessageParts("😀 Kappa 👍🏽 Keepo", "25:2-6/1902:11-15", context)).toEqual([
      { kind: "text", text: "😀 " },
      { kind: "emote", text: "Kappa", id: "25", animated: false },
      { kind: "text", text: " 👍🏽 " },
      { kind: "emote", text: "Keepo", id: "1902", animated: false },
    ]);
  });

  it("keep emote IDs with colons' prefixes and drop out-of-range or overlapping ranges", () => {
    expect(ircMessageParts("ab", "emotesv2_abc:0-1", context)).toEqual([
      { kind: "emote", text: "ab", id: "emotesv2_abc", animated: false },
    ]);
    expect(ircMessageParts("Kappa", "25:0-9", context)).toEqual([{ kind: "text", text: "Kappa" }]);
    expect(ircMessageParts("Kappa", "25:0-4/26:2-3", context)).toEqual([
      { kind: "emote", text: "Kappa", id: "25", animated: false },
    ]);
    expect(ircMessageParts("Kappa", "25:x-y", context)).toEqual([{ kind: "text", text: "Kappa" }]);
  });
});

describe("USERNOTICE", () => {
  it("maps a resub with its message and Twitch's sentence", () => {
    const message = only(
      String.raw`@badge-info=subscriber/6;badges=subscriber/6;color=#008000;display-name=ronni;emotes=;id=db25007f-7a18-43eb-9379-80131e44d633;login=ronni;mod=0;msg-id=resub;msg-param-cumulative-months=6;room-id=12345678;subscriber=1;system-msg=ronni\shas\ssubscribed\sfor\s6\smonths!;tmi-sent-ts=1507246572675;user-id=87654321 :tmi.twitch.tv USERNOTICE #dallas :Great stream -- keep it up!`,
    );
    expect(message.notice).toEqual({ type: "resub", system: "ronni has subscribed for 6 months!" });
    expect(message.text).toBe("Great stream -- keep it up!");
    expect(message.login).toBe("ronni");
    expect(message.badges).toEqual([{ setId: "subscriber", version: "6", months: 6 }]);
  });

  it("maps gifts, raids, announcements, watch streaks and unknown kinds", () => {
    const notice = (tags: string) =>
      only(
        `@id=n1;login=tww2;display-name=TWW2;room-id=12345678;user-id=87654321;system-msg=sys;${tags} :tmi.twitch.tv USERNOTICE #dallas`,
      ).notice;
    expect(notice("msg-id=subgift")).toEqual({ type: "sub_gift", system: "sys" });
    expect(notice("msg-id=submysterygift")).toEqual({ type: "community_sub_gift", system: "sys" });
    expect(notice("msg-id=raid;msg-param-viewerCount=15")).toEqual({ type: "raid", system: "sys" });
    expect(notice("msg-id=unraid")).toEqual({ type: "unraid", system: "sys" });
    expect(notice("msg-id=bitsbadgetier;msg-param-threshold=1000")).toEqual({
      type: "bits_badge_tier",
      system: "sys",
    });
    expect(notice("msg-id=announcement;msg-param-color=BLUE")).toEqual({
      type: "announcement",
      color: "blue",
      system: "sys",
    });
    expect(notice("msg-id=announcement;msg-param-color=RAINBOW")).toEqual({
      type: "announcement",
      color: "primary",
      system: "sys",
    });
    expect(notice("msg-id=viewermilestone;msg-param-category=watch-streak")).toEqual({
      type: "watch_streak",
      system: "sys",
    });
    expect(notice("msg-id=rewardgift")).toEqual({ type: "other", system: "sys" });
    // Shared chat names the source channel's kind.
    expect(notice("msg-id=sharedchatnotice;source-msg-id=resub;source-room-id=4004")).toEqual({
      type: "resub",
      system: "sys",
    });
  });

  it("leaves out a gift that is part of a community gift", () => {
    const message = IrcMessage.parse(
      "@id=n2;login=tww2;room-id=12345678;user-id=87654321;msg-id=subgift;msg-param-community-gift-id=777 :tmi.twitch.tv USERNOTICE #dallas",
    );
    if (!message) throw new Error("parse");
    expect(ircChatEvents(message, channel, context).kind).toBe("ignored");
  });
});

describe("CLEARMSG and CLEARCHAT", () => {
  it("map a deletion, even without the room ID", () => {
    expect(
      read(
        "@login=ronni;room-id=;target-msg-id=abc-123-def;tmi-sent-ts=1642720582342 :tmi.twitch.tv CLEARMSG #dallas :HeyGuys",
      ),
    ).toEqual([{ kind: "delete", channelId: channel, messageId: "abc-123-def" }]);
  });

  it("map a timeout with its length and a ban without one, after clearing the user", () => {
    const who = { userId: twitchUserIdSchema.parse("87654321"), login: "ronni", name: "ronni" };
    expect(
      read(
        "@ban-duration=350;room-id=12345678;target-user-id=87654321;tmi-sent-ts=1642719320727 :tmi.twitch.tv CLEARCHAT #dallas :ronni",
      ),
    ).toEqual([
      { kind: "clear_user", channelId: channel, ...who },
      {
        kind: "moderated",
        channelId: channel,
        action: { kind: "timeout", ...who, seconds: 350, moderator: "", reason: null },
      },
    ]);
    expect(
      read(
        "@room-id=12345678;target-user-id=87654321;tmi-sent-ts=1642715756806 :tmi.twitch.tv CLEARCHAT #dallas :ronni",
      )[1],
    ).toEqual({
      kind: "moderated",
      channelId: channel,
      action: { kind: "ban", ...who, moderator: "", reason: null },
    });
  });

  it("map a whole-chat clear", () => {
    expect(
      read("@room-id=12345678;tmi-sent-ts=1642715695392 :tmi.twitch.tv CLEARCHAT #dallas"),
    ).toEqual([{ kind: "clear", channelId: channel }]);
  });

  it("ignore what chat does not draw", () => {
    const roomstate = IrcMessage.parse(
      "@emote-only=0;room-id=12345678;slow=0 :tmi.twitch.tv ROOMSTATE #dallas",
    );
    if (!roomstate) throw new Error("parse");
    expect(ircChatEvents(roomstate, channel, context).kind).toBe("ignored");
  });
});
