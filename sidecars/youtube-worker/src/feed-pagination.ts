import * as Effect from "effect/Effect";
import { InvalidRequest, ProviderUnavailable, type ProviderFailure, type SessionExpired } from "./worker-errors.js";
import { describeYouTubeFailure } from "./youtube-failure-diagnostic.js";

/** Why a following page isn't there; the feed's cursor stays usable for a retry. */
export type FeedFailure = ProviderUnavailable | SessionExpired;

/** A single upstream page; fetching its successor is deferred until scrolling needs it. */
export type FeedSource<T> = {
  readonly items: readonly T[];
  readonly hasMore: boolean;
  /** The following page. A ProviderFailure is one the source couldn't classify: the pager reports it. */
  readonly next: Effect.Effect<FeedSource<T>, FeedFailure | ProviderFailure>;
};

/** Small wire pages preserve all upstream items, even when an upstream page exceeds 30. */
export type FeedPage<T> = {
  feed_id: string;
  page: number;
  continuation: string | null;
  items: T[];
};

/** Own one feed's cursor. Old-view or already-consumed cursors cannot append the wrong page. */
export class FeedPagination<T> {
  private offset = 0;
  private pageNumber = 0;

  constructor(private source: FeedSource<T>, private readonly feedId: string) {}

  first(): FeedPage<T> {
    this.offset = Math.min(30, this.source.items.length);
    return this.describe(this.source.items.slice(0, this.offset));
  }

  /** Provider/parse failures do not advance or erase a usable feed cursor. */
  next(cursor: string): Effect.Effect<FeedPage<T>, InvalidRequest | FeedFailure> {
    return Effect.suspend((): Effect.Effect<FeedPage<T>, InvalidRequest | FeedFailure> => {
      if (cursor !== this.cursor()) {
        return Effect.fail(new InvalidRequest({ message: "This feed cursor has expired. Refresh the current page." }));
      }
      const buffered = this.offset < this.source.items.length;
      const following = buffered ? Effect.succeed({ source: this.source, offset: this.offset })
        : this.source.next.pipe(
          Effect.map((source) => ({ source, offset: 0 })),
          Effect.catchTag("ProviderFailure", (failure) => Effect.fail(new ProviderUnavailable({
            message: "Could not load the next YouTube page. Existing videos are intact; use Load more to retry. "
              + `Diagnostic: ${describeYouTubeFailure(failure.cause)}.`,
          }))),
        );
      return Effect.map(following, ({ source, offset }) => {
        const items = source.items.slice(offset, offset + 30);
        this.source = source;
        this.offset = offset + items.length;
        this.pageNumber += 1;
        return this.describe(items);
      });
    });
  }

  private cursor(): string | null {
    return this.offset < this.source.items.length || this.source.hasMore
      ? `${this.feedId}.${this.pageNumber + 1}` : null;
  }

  private describe(items: readonly T[]): FeedPage<T> {
    return { feed_id: this.feedId, page: this.pageNumber, continuation: this.cursor(), items: [...items] };
  }
}
