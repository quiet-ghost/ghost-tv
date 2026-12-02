/** Twitch enables at most this many EventSub WebSocket sessions per user and client. */
export const eventSubTransportLimit = 3;

/** Open sessions in total and by holder, e.g. `{ total: 2, holders: { shared: 1, chat: 1 } }`. */
export type EventSubSessionTally = {
  readonly total: number;
  readonly holders: Readonly<Record<string, number>>;
};

/**
 * The EventSub WebSocket sessions one user's token holds, counted by holder (the shared session, the chat reader) and
 * logged on every change without tokens or session IDs. Past `target` it warns: Twitch refuses a fourth session with
 * `websocket transports limit exceeded`, and whichever feature connects last loses its events.
 */
export type EventSubSessionCount = {
  opened(holder: string): void;
  closed(holder: string): void;
  current(): EventSubSessionTally;
};

type Log = (
  event: "eventsub_sessions" | "eventsub_sessions_over_target",
  fields: EventSubSessionLog,
) => void;
export type EventSubSessionLog = EventSubSessionTally & {
  readonly scope: string;
  readonly target: number;
};

const defaultLog: Log = (event, fields) =>
  event === "eventsub_sessions" ? console.info(event, fields) : console.warn(event, fields);

export const EventSubSessionCount = {
  create(scope: string, target: number, log: Log = defaultLog): EventSubSessionCount {
    const holders = new Map<string, number>();
    const current = (): EventSubSessionTally => {
      const entries = [...holders].filter(([, count]) => count > 0);
      return {
        total: entries.reduce((sum, [, count]) => sum + count, 0),
        holders: Object.fromEntries(entries),
      };
    };
    const changed = () => {
      const tally = current();
      const fields = { scope, target, ...tally };
      log("eventsub_sessions", fields);
      if (tally.total > target) log("eventsub_sessions_over_target", fields);
    };
    return {
      opened(holder) {
        holders.set(holder, (holders.get(holder) ?? 0) + 1);
        changed();
      },
      closed(holder) {
        const count = holders.get(holder) ?? 0;
        if (count === 0) return;
        holders.set(holder, count - 1);
        changed();
      },
      current,
    };
  },
} as const;
