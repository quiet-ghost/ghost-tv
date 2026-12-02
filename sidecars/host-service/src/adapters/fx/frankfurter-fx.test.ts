import { expect, it } from "bun:test";
import { createFrankfurterFxSource } from "./frankfurter-fx";

it("ignores the prior business-day boundary quote without rejecting usable weekend-start history", async () => {
  let dates = ["2026-01-23", "2026-01-26", "2026-02-06"];
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch(request) {
      const url = new URL(request.url);
      expect(url.searchParams.get("from")).toBe("2026-01-24");
      return Response.json(
        dates.flatMap((date) =>
          (url.searchParams.get("quotes") ?? "").split(",").map((quote) => ({
            date,
            base: "USD",
            quote,
            rate: 2,
          })),
        ),
      );
    },
  });
  const fetcher: typeof fetch = Object.assign(
    (input: Parameters<typeof fetch>[0], init: Parameters<typeof fetch>[1]) => {
      const url = new URL(input instanceof Request ? input.url : String(input));
      return fetch(new URL(url.pathname + url.search, server.url), init);
    },
    { preconnect: fetch.preconnect },
  );
  try {
    const source = createFrankfurterFxSource(fetcher, () => new Date("2026-02-08T12:00:00Z"));
    const result = await source.load("2026-02-07", "2026-02-08", new AbortController().signal);
    if (!result.ok) throw new Error(result.error.message);
    expect(result.value).toHaveLength(34);
    expect([...new Set(result.value.map((quote) => quote.date))].toSorted()).toEqual([
      "2026-01-26",
      "2026-02-06",
    ]);

    dates = ["2026-01-23"];
    const outside = await source.load("2026-02-07", "2026-02-08", new AbortController().signal);
    expect(outside.ok).toBe(false);
    if (!outside.ok) expect(outside.error.code).toBe("fx_unavailable");

    dates = ["2026-02-06", "2026-02-09"];
    const future = await source.load("2026-02-07", "2026-02-08", new AbortController().signal);
    expect(future.ok).toBe(false);
    if (!future.ok) expect(future.error.code).toBe("fx_unavailable");
  } finally {
    await server.stop(true);
  }
});

it("loads all non-USD wallet currencies with explicit provider attribution and rejects partial/bad responses", async () => {
  const requests: URL[] = [];
  let failEcb = false;
  let wrongEcbQuote = false;
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch(request) {
      const url = new URL(request.url);
      requests.push(url);
      const ecb = url.pathname.includes("/ECB/");
      if (ecb && failEcb) return new Response("unavailable", { status: 503 });
      const codes = (url.searchParams.get("quotes") ?? "").split(",");
      return Response.json(
        codes.map((quote) => ({
          date: "2026-09-16",
          base: "USD",
          quote: ecb && wrongEcbQuote ? "EUR" : quote,
          rate: 2,
        })),
      );
    },
  });
  const fetcher: typeof fetch = Object.assign(
    (input: Parameters<typeof fetch>[0], init: Parameters<typeof fetch>[1]) => {
      const url = new URL(input instanceof Request ? input.url : String(input));
      expect(url.origin).toBe("https://api.frankfurter.dev");
      return fetch(new URL(url.pathname + url.search, server.url), init);
    },
    { preconnect: fetch.preconnect },
  );
  try {
    const source = createFrankfurterFxSource(fetcher, () => new Date("2026-09-18T12:00:00Z"));
    const result = await source.load("2026-09-16", "2026-09-18", new AbortController().signal);
    if (!result.ok) throw new Error(result.error.message);
    expect(result.value).toHaveLength(17);
    expect(
      result.value
        .filter((quote) => quote.provider === "ECB")
        .map((quote) => quote.currency)
        .toSorted(),
    ).toEqual(["MXN", "PHP"]);
    expect(
      result.value
        .filter((quote) => quote.provider === "BCRA")
        .map((quote) => quote.currency)
        .toSorted(),
    ).toEqual([
      "ARS",
      "AUD",
      "BRL",
      "CAD",
      "CHF",
      "CNY",
      "DKK",
      "EUR",
      "GBP",
      "HKD",
      "JPY",
      "RUB",
      "SEK",
      "SGD",
      "TRY",
    ]);
    expect(requests).toHaveLength(2);
    for (const url of requests) {
      expect(url.searchParams.get("from")).toBe("2026-09-02");
      expect(url.searchParams.get("base")).toBe("USD");
    }
    failEcb = true;
    const unavailable = await source.load("2026-09-16", "2026-09-18", new AbortController().signal);
    expect(unavailable.ok).toBe(false);
    if (!unavailable.ok) expect(unavailable.error.message).toContain("ECB");
    failEcb = false;
    wrongEcbQuote = true;
    expect((await source.load("2026-09-16", "2026-09-18", new AbortController().signal)).ok).toBe(
      false,
    );
  } finally {
    await server.stop(true);
  }
});
