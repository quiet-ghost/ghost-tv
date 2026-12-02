import { expect, it } from "bun:test";
import { LedgerCache } from "./ledger-cache";

it("bounds cached data by both entry count and weight, retaining recently used results", () => {
  const cache = LedgerCache.create<string>(2, 6, (value) => value.length);
  cache.set("first", "aaa");
  cache.set("second", "bb");
  expect(cache.get("first")).toBe("aaa");
  cache.set("third", "cc");
  expect(cache.get("second")).toBeUndefined();
  expect(cache.get("first")).toBe("aaa");
  cache.set("large", "123456");
  expect(cache.get("first")).toBeUndefined();
  expect(cache.get("third")).toBeUndefined();
  expect(cache.get("large")).toBe("123456");
  cache.set("oversized", "1234567");
  expect(cache.get("oversized")).toBeUndefined();
  expect(cache.get("large")).toBe("123456");
  cache.set("large", "a");
  cache.set("next", "12345");
  expect(cache.get("large")).toBe("a");
  cache.clear();
  expect(cache.get("next")).toBeUndefined();
});
