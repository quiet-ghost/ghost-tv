import { expect, it } from "bun:test";
import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createEventSubSession } from "./eventsub-session";
import type {
  EventSubConsumer,
  EventSubConsumerState,
  EventSubNotification,
  EventSubRequest,
  EventSubSocket,
} from "./eventsub-session";
import { EventSubSessionCount } from "./eventsub-session-count";
import type { EventSubSessionLog } from "./eventsub-session-count";

const owner = "1001";
const other = "2002";

/** A socket the test drives: frames in with `send`, loss with `drop`. */
class FakeSocket implements EventSubSocket {
  closed = false;
  private handlers: Parameters<EventSubSocket["listen"]>[0] | null = null;
  constructor(readonly url: string) {}
  listen(handlers: Parameters<EventSubSocket["listen"]>[0]) {
    this.handlers = handlers;
  }
  close() {
    this.closed = true;
  }
  send(
    type: string,
    payload: z.infer<ReturnType<typeof z.json>>,
    at = "2026-11-11T12:00:00.123456789Z",
  ) {
    this.handlers?.message(
      JSON.stringify({
        metadata: { message_id: crypto.randomUUID(), message_type: type, message_timestamp: at },
        payload,
      }),
    );
  }
  welcome(id: string) {
    this.send("session_welcome", { session: { id, keepalive_timeout_seconds: 10 } });
  }
  drop() {
    this.handlers?.close();
  }
}

const createBody = z.object({
  type: z.string(),
  version: z.string(),
  condition: z.record(z.string(), z.string()),
  transport: z.object({ method: z.literal("websocket"), session_id: z.string() }),
});
type Call =
  | { readonly method: "POST"; readonly body: z.infer<typeof createBody>; readonly token: string }
  | { readonly method: "DELETE"; readonly id: string; readonly token: string };

/** A session over fake sockets and an in-process Helix; `reply` picks each create's status. */
function fixture(reply: (body: z.infer<typeof createBody>) => number = () => 202) {
  const sockets: FakeSocket[] = [];
  const calls: Call[] = [];
  const logs: EventSubSessionLog[] = [];
  const sessions = EventSubSessionCount.create("test", 1, (event, fields) => {
    if (event === "eventsub_sessions") logs.push(fields);
  });
  let created = 0;
  const session = createEventSubSession({
    clientId: "fixture-app",
    fetcher: async (request) => {
      const token = request.headers.get("Authorization") ?? "";
      if (request.method === "DELETE") {
        calls.push({
          method: "DELETE",
          id: new URL(request.url).searchParams.get("id") ?? "",
          token,
        });
        return new Response(null, { status: 204 });
      }
      const body = createBody.parse(await request.json());
      calls.push({ method: "POST", body, token });
      const status = reply(body);
      created += 1;
      return status === 202
        ? Response.json({ data: [{ id: `sub-${created}`, status: "enabled" }] }, { status: 202 })
        : Response.json({ message: "refused" }, { status });
    },
    connectSocket: (url) => {
      const socket = new FakeSocket(url);
      sockets.push(socket);
      return socket;
    },
    initialUrl: "wss://eventsub.test/ws",
    count: { sessions, holder: "shared" },
    backoffMs: () => 0,
  });
  return { session, sockets, calls, sessions, logs };
}

/** A recording consumer. */
function consumer(
  name: string,
  subscriptions: readonly EventSubRequest[],
  options: Partial<Pick<EventSubConsumer, "require" | "retry">> = {},
) {
  const states: EventSubConsumerState[] = [];
  const notifications: EventSubNotification[] = [];
  const definition: EventSubConsumer = {
    name,
    subscriptions,
    require: options.require ?? "all",
    retry: options.retry ?? true,
    token: async () => LedgerResult.ok(`${name}-token`),
    onState: (state) => states.push(state),
    onNotification: (notification) => notifications.push(notification),
  };
  const last = () => states.at(-1)?.kind;
  return { definition, states, notifications, last };
}

const settle = async (check: () => boolean) => {
  for (let attempt = 0; attempt < 500 && !check(); attempt++) await Bun.sleep(1);
  expect(check()).toBe(true);
};
const request = (type: string, condition: Record<string, string>, version = "1") => ({
  type,
  version,
  condition,
});
const notify = (
  socket: FakeSocket | undefined,
  type: string,
  condition: Record<string, string>,
  event: z.infer<ReturnType<typeof z.json>>,
  version = "1",
) => socket?.send("notification", { subscription: { type, version, condition }, event });

it("puts two consumers on one socket and routes each notification to its subscriber", async () => {
  const f = fixture();
  const collection = consumer("collection", [
    request("channel.ban", { broadcaster_user_id: owner }),
  ]);
  const stream = consumer(
    "stream",
    [
      request("stream.online", { broadcaster_user_id: owner }),
      request("channel.follow", { broadcaster_user_id: owner, moderator_user_id: owner }, "2"),
    ],
    { require: "available" },
  );
  const first = f.session.attach(collection.definition);
  const second = f.session.attach(stream.definition);
  expect(f.sockets).toHaveLength(1);
  f.sockets[0]?.welcome("session-1");
  await settle(() => collection.last() === "live" && stream.last() === "live");
  expect(stream.states.at(-1)).toEqual({ kind: "live", refused: [] });
  expect(f.session.status()).toEqual({ sockets: 1, consumers: 2, subscriptions: 3 });
  expect(
    f.calls.every(
      (call) => call.method === "POST" && call.body.transport.session_id === "session-1",
    ),
  ).toBe(true);
  // Each consumer subscribes with its own token.
  expect(f.calls.map((call) => call.token)).toEqual([
    "Bearer collection-token",
    "Bearer stream-token",
    "Bearer stream-token",
  ]);

  notify(f.sockets[0], "channel.ban", { broadcaster_user_id: owner }, { user_id: "9" });
  // Twitch echoes unset condition fields as empty strings; they do not change the route.
  notify(
    f.sockets[0],
    "channel.follow",
    { broadcaster_user_id: owner, moderator_user_id: owner, user_id: "" },
    { user_id: "8" },
    "2",
  );
  // Another channel's event, or a version nobody asked for, reaches no consumer.
  notify(f.sockets[0], "channel.ban", { broadcaster_user_id: other }, { user_id: "7" });
  notify(
    f.sockets[0],
    "channel.follow",
    { broadcaster_user_id: owner, moderator_user_id: owner },
    {},
  );
  expect(collection.notifications.map((entry) => entry.event)).toEqual([{ user_id: "9" }]);
  expect(collection.notifications[0]?.timestamp).toBe("2026-11-11T12:00:00.123456789Z");
  expect(stream.notifications.map((entry) => entry.request.type)).toEqual(["channel.follow"]);

  await first.close();
  await second.close();
  expect(f.sockets[0]?.closed).toBe(true);
});

it("keeps one consumer working while another's subscription is refused", async () => {
  const f = fixture((body) => (body.type === "channel.moderate" ? 403 : 202));
  const collection = consumer("collection", [
    request("channel.chat.message", { broadcaster_user_id: owner, user_id: owner }),
  ]);
  // A strict consumer is unavailable and does not retry; an `available` one goes live without the refused type.
  const moderation = consumer(
    "moderation",
    [request("channel.moderate", { broadcaster_user_id: owner, moderator_user_id: owner }, "2")],
    { retry: false },
  );
  const stream = consumer(
    "stream",
    [
      request("channel.moderate", { broadcaster_user_id: other, moderator_user_id: owner }, "2"),
      request("stream.online", { broadcaster_user_id: owner }),
    ],
    { require: "available" },
  );
  const attachments = [collection, moderation, stream].map((entry) =>
    f.session.attach(entry.definition),
  );
  f.sockets[0]?.welcome("session-1");
  await settle(
    () =>
      collection.last() === "live" &&
      moderation.last() === "unavailable" &&
      stream.last() === "live",
  );
  expect(stream.states.at(-1)).toEqual({
    kind: "live",
    refused: [
      request("channel.moderate", { broadcaster_user_id: other, moderator_user_id: owner }, "2"),
    ],
  });
  notify(
    f.sockets[0],
    "channel.chat.message",
    { broadcaster_user_id: owner, user_id: owner },
    { message_id: "m-1" },
  );
  expect(collection.notifications).toHaveLength(1);
  expect(collection.states.map((state) => state.kind)).toEqual(["connecting", "live"]);
  expect(f.sockets).toHaveLength(1);

  // A consumer's own failure releases only its subscriptions and subscribes it again.
  const streamCreates = () =>
    f.calls.filter((call) => call.method === "POST" && call.token === "Bearer stream-token").length;
  const before = streamCreates();
  attachments[2]?.fail("unavailable");
  await settle(() => stream.last() === "live" && streamCreates() === before + 2);
  expect(f.calls.filter((call) => call.method === "DELETE")).toEqual([
    { method: "DELETE", id: "sub-4", token: "Bearer stream-token" },
  ]);
  expect(collection.states.map((state) => state.kind)).toEqual(["connecting", "live"]);
  notify(
    f.sockets[0],
    "channel.chat.message",
    { broadcaster_user_id: owner, user_id: owner },
    { message_id: "m-2" },
  );
  expect(collection.notifications).toHaveLength(2);
  await Promise.all(attachments.map((attachment) => attachment.close()));
});

it("subscribes every consumer again after the socket is lost, and hands sessions over without re-subscribing", async () => {
  const f = fixture();
  const collection = consumer("collection", [
    request("channel.ban", { broadcaster_user_id: owner }),
  ]);
  const stream = consumer("stream", [request("stream.online", { broadcaster_user_id: owner })], {
    require: "available",
  });
  const a = f.session.attach(collection.definition);
  const b = f.session.attach(stream.definition);
  f.sockets[0]?.welcome("session-1");
  await settle(() => collection.last() === "live" && stream.last() === "live");

  f.sockets[0]?.send("session_reconnect", {
    session: { reconnect_url: "wss://eventsub.test/ws?handover=1" },
  });
  expect(f.sockets).toHaveLength(2);
  f.sockets[1]?.welcome("session-2");
  expect(f.sockets[0]?.closed).toBe(true);
  expect(f.calls).toHaveLength(2);
  expect(f.session.status().sockets).toBe(1);
  notify(f.sockets[1], "stream.online", { broadcaster_user_id: owner }, {});
  expect(stream.notifications).toHaveLength(1);

  f.sockets[1]?.drop();
  expect(collection.last()).toBe("gap");
  expect(stream.last()).toBe("gap");
  await settle(() => f.sockets.length === 3);
  f.sockets[2]?.welcome("session-3");
  await settle(() => collection.last() === "live" && stream.last() === "live");
  const resubscribed = f.calls.slice(2);
  expect(resubscribed.map((call) => (call.method === "POST" ? call.body.type : call.id))).toEqual([
    "channel.ban",
    "stream.online",
  ]);
  expect(
    resubscribed.every(
      (call) => call.method === "POST" && call.body.transport.session_id === "session-3",
    ),
  ).toBe(true);
  expect(collection.states.map((state) => state.kind)).toEqual([
    "connecting",
    "live",
    "gap",
    "connecting",
    "live",
  ]);
  // Only ever one socket at a time, besides the handover.
  expect(f.logs.map((log) => log.total)).toEqual([1, 2, 1, 0, 1]);
  await a.close();
  await b.close();
});

it("fails one consumer for a revocation, leaving the others subscribed", async () => {
  const f = fixture();
  const moderation = consumer("moderation", [
    request("channel.moderate", { broadcaster_user_id: owner, moderator_user_id: owner }, "2"),
  ]);
  const stream = consumer("stream", [request("stream.online", { broadcaster_user_id: owner })]);
  const a = f.session.attach(moderation.definition);
  const b = f.session.attach(stream.definition);
  f.sockets[0]?.welcome("session-1");
  await settle(() => moderation.last() === "live" && stream.last() === "live");
  f.sockets[0]?.send("revocation", {
    subscription: {
      id: "sub-1",
      type: "channel.moderate",
      version: "2",
      status: "authorization_revoked",
      condition: { broadcaster_user_id: owner, moderator_user_id: owner },
    },
  });
  expect(moderation.states.map((state) => state.kind)).toContain("unavailable");
  await settle(() => moderation.last() === "live");
  // Twitch removed the revoked subscription itself, so nothing is deleted.
  expect(f.calls.filter((call) => call.method === "DELETE")).toEqual([]);
  expect(stream.states.map((state) => state.kind)).toEqual(["connecting", "live"]);
  await a.close();
  await b.close();
});

it("deletes a closing consumer's subscriptions, waits for them before a successor subscribes, and closes when unused", async () => {
  const f = fixture();
  const condition = { broadcaster_user_id: owner, moderator_user_id: owner };
  const collection = consumer("collection", [
    request("channel.ban", { broadcaster_user_id: owner }),
  ]);
  const first = consumer("moderation", [request("channel.moderate", condition, "2")]);
  const kept = f.session.attach(collection.definition);
  const old = f.session.attach(first.definition);
  f.sockets[0]?.welcome("session-1");
  await settle(() => collection.last() === "live" && first.last() === "live");

  // A rebuild closes the old reader and attaches a new one for the same subscription at once.
  const closed = old.close();
  const next = consumer("moderation", [request("channel.moderate", condition, "2")]);
  const replaced = f.session.attach(next.definition);
  await closed;
  await settle(() => next.last() === "live");
  expect(
    f.calls.map((call) =>
      call.method === "POST" ? `POST ${call.body.type}` : `DELETE ${call.id}`,
    ),
  ).toEqual(["POST channel.ban", "POST channel.moderate", "DELETE sub-2", "POST channel.moderate"]);
  expect(f.sockets).toHaveLength(1);
  expect(f.session.status()).toEqual({ sockets: 1, consumers: 2, subscriptions: 2 });

  await replaced.close();
  expect(f.sockets[0]?.closed).toBe(false);
  await kept.close();
  // The last consumer closes the socket; its subscriptions end with it rather than one by one.
  expect(f.sockets[0]?.closed).toBe(true);
  expect(f.calls.filter((call) => call.method === "DELETE")).toHaveLength(2);
  expect(f.session.status()).toEqual({ sockets: 0, consumers: 0, subscriptions: 0 });
  expect(f.sessions.current()).toEqual({ total: 0, holders: {} });

  // A later consumer opens a new socket.
  const again = f.session.attach(collection.definition);
  expect(f.sockets).toHaveLength(2);
  await again.close();
});

it("refuses a second holder of a live subscription and caps a session at Twitch's limit", async () => {
  const f = fixture();
  const one = consumer("one", [request("channel.ban", { broadcaster_user_id: owner })], {
    require: "available",
  });
  const two = consumer("two", [request("channel.ban", { broadcaster_user_id: owner })], {
    require: "available",
  });
  const many = consumer(
    "many",
    Array.from({ length: 300 }, (_, index) =>
      request("channel.ban", { broadcaster_user_id: String(3000 + index) }),
    ),
    { require: "available" },
  );
  const a = f.session.attach(one.definition);
  f.sockets[0]?.welcome("session-1");
  await settle(() => one.last() === "live");
  const b = f.session.attach(two.definition);
  await settle(() => two.last() === "live");
  expect(two.states.at(-1)).toEqual({
    kind: "live",
    refused: [request("channel.ban", { broadcaster_user_id: owner })],
  });
  const c = f.session.attach(many.definition);
  await settle(() => many.last() === "live");
  expect(f.session.status().subscriptions).toBe(300);
  expect(many.states.at(-1)).toEqual({
    kind: "live",
    refused: [request("channel.ban", { broadcaster_user_id: "3299" })],
  });
  await Promise.all([a.close(), b.close(), c.close()]);
});

it("isolates a consumer whose handler throws, and restarts the session only for a create Twitch may have kept", async () => {
  let failing = false;
  const f = fixture((body) => (failing && body.type === "stream.online" ? 503 : 202));
  const collection = consumer("collection", [
    request("channel.ban", { broadcaster_user_id: owner }),
  ]);
  const stream = consumer("stream", [request("stream.online", { broadcaster_user_id: owner })], {
    require: "available",
  });
  const throwing: EventSubConsumer = {
    ...stream.definition,
    onNotification: () => {
      throw new Error("unreadable");
    },
  };
  const a = f.session.attach(collection.definition);
  const b = f.session.attach(throwing);
  f.sockets[0]?.welcome("session-1");
  await settle(() => collection.last() === "live" && stream.last() === "live");
  failing = true;
  notify(f.sockets[0], "stream.online", { broadcaster_user_id: owner }, {});
  expect(stream.states.map((state) => state.kind)).toContain("unavailable");
  expect(collection.states.map((state) => state.kind)).toEqual(["connecting", "live"]);
  // The retry's 503 may have created the subscription; only a new socket certainly removes it.
  await settle(() => f.sockets.length === 2);
  expect(collection.states.map((state) => state.kind)).toEqual([
    "connecting",
    "live",
    "unavailable",
    "connecting",
  ]);
  failing = false;
  f.sockets[1]?.welcome("session-2");
  await settle(() => collection.last() === "live" && stream.last() === "live");
  await a.close();
  await b.close();
});
