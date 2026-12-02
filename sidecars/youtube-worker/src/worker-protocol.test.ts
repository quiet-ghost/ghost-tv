import { describe, expect, it } from "@effect/vitest";
import * as Result from "effect/Result";
import { parseWorkerRequest as parseLine } from "./worker-protocol.js";

/** The parse as the loop uses it: the request, or the reply refusing the line. */
const parseWorkerRequest = (line: string) => Result.match(parseLine(line), {
  onSuccess: (value) => ({ ok: true, value }) as const,
  onFailure: (rejected) => ({ ok: false, response: rejected.response }) as const,
});

describe("worker request boundary", () => {
  it("accepts live, subscription-directory paging, and validated channel sorting", () => {
    for (const request of [
      { id: "1", method: "section", section: "live" },
      { id: "6", method: "section", section: "shorts" },
      { id: "2", method: "subscription_channels" },
      { id: "3", method: "next_channel_page", cursor: "7.2" },
      { id: "4", method: "channel", channel_id: "UCabcdefghijklmnopqrstuv", sort: "oldest" },
    ]) expect(parseWorkerRequest(JSON.stringify(request)).ok).toBe(true);
    expect(parseWorkerRequest(JSON.stringify({ id: "5", method: "channel",
      channel_id: "https://example.com", sort: "newest" })).ok).toBe(false);
  });
  it("parses and trims a search query", () => {
    expect(parseWorkerRequest('{"id":"1","method":"search","query":"  NASA  "}'))
      .toEqual({ ok: true, value: { id: "1", method: "search", query: "NASA",
        filters: { type: "video", upload_date: "all", duration: "all", prioritize: "relevance", features: [] } } });
  });

  it("keeps a valid id on a refused line so the app can match the reply", () => {
    expect(parseWorkerRequest('{"id":"7","method":"status","cookie":"secret"}')).toEqual({ ok: false, response: {
      id: "7", ok: false, error: { code: "invalid_request",
        message: "The worker request is invalid. Rebuild the worker and restart the app." } } });
    expect(parseWorkerRequest('{"id":"x7","method":"status"}').ok && "accepted").toBe(false);
  });

  it("parses and trims a search-suggestions query", () => {
    expect(parseWorkerRequest('{"id":"1","method":"search_suggestions","query":" lofi "}'))
      .toEqual({ ok: true, value: { id: "1", method: "search_suggestions", query: "lofi" } });
  });

  it.each([
    '{"id":"1","method":"search_suggestions","query":"  "}',
    JSON.stringify({ id: "1", method: "search_suggestions", query: "x".repeat(201) }),
    "not JSON",
    '{"id":"1","method":"search","query":"   "}',
    '{"id":"1","method":"execute","command":"arbitrary shell"}',
    '{"id":"1","method":"status","cookie":"secret"}',
    JSON.stringify({ id: "1", method: "connect", cookie: "SAPISID=secret\r\nX-Bad: injected",
      history_sync: true, account_index: 0 }),
    JSON.stringify({ id: "1", method: "history", video_id: "dQw4w9WgXcQ",
      playback_id: "example_playback_12345", seconds_played: 0 }),
    JSON.stringify({ id: "1", method: "search", query: "x".repeat(201) }),
  ])("rejects invalid input without echoing its contents", (line) => {
    const result = parseWorkerRequest(line);
    expect(result.ok).toBe(false);
    for (const value of [result, parseLine(line)]) {
      expect(JSON.stringify(value)).not.toContain("secret");
      expect(JSON.stringify(value)).not.toContain("arbitrary shell");
    }
  });
});
