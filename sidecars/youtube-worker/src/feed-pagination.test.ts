import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import { FeedPagination, type FeedSource } from "./feed-pagination.js";
import { InvalidRequest, ProviderFailure } from "./worker-errors.js";

function lastPage(items: number[]): FeedSource<number> {
  return { items, hasMore: false, next: Effect.fail(new ProviderFailure({ cause: new Error("No next page") })) };
}

describe("feed continuation", () => {
  it.effect("continues beyond a twelve-video Home page", () => Effect.gen(function* () {
    let fetches = 0;
    const pager = new FeedPagination({
      items: Array.from({ length: 12 }, (_, index) => index), hasMore: true,
      next: Effect.sync(() => { fetches += 1; return lastPage([12, 13, 14]); }),
    }, "1");
    expect(pager.first().continuation).toBe("1.1");
    expect(fetches).toBe(0);
    const next = yield* pager.next("1.1");
    expect(next).toMatchObject({ page: 1, items: [12, 13, 14], continuation: null });
  }));

  it.effect("never loses the tail of a large upstream page", () => Effect.gen(function* () {
    const pager = new FeedPagination(lastPage(Array.from({ length: 65 }, (_, n) => n)), "2");
    expect(pager.first().items).toHaveLength(30);
    const second = yield* pager.next("2.1");
    const third = yield* pager.next("2.2");
    expect(second.items).toHaveLength(30);
    expect(third.items).toEqual([60, 61, 62, 63, 64]);
    expect(third.continuation).toBe(null);
  }));

  it.effect("keeps a retryable cursor on a failed continuation", () => Effect.gen(function* () {
    let attempts = 0;
    const pager = new FeedPagination({ items: [1], hasMore: true, next: Effect.suspend(() => {
      attempts += 1;
      if (attempts === 1) return Effect.fail(new ProviderFailure({ cause: new Error("Provider request with sensitive details failed") }));
      return Effect.succeed(lastPage([2]));
    }) }, "3");
    pager.first();
    const failure = yield* Effect.flip(pager.next("3.1"));
    expect(failure.message).toContain("Could not load the next YouTube page");
    expect(JSON.stringify(failure)).not.toContain("sensitive");
    yield* pager.next("3.1");
    const stale = yield* Effect.flip(pager.next("3.1"));
    expect(stale).toBeInstanceOf(InvalidRequest);
  }));
});
