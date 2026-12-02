import { expect, it } from "bun:test";
import { createRainbetGameCatalogSource } from "./rainbet-game-catalog";

it("indexes only slot URLs and resolves verified Unicode game metadata from the public page", async () => {
  const requests: string[] = [];
  const source = createRainbetGameCatalogSource(async (input) => {
    requests.push(String(input));
    return new Response(
      String(input).endsWith("games.xml")
        ? "<urlset><loc>https://rainbet.com/casino/slots/provider-lucky</loc><loc>https://rainbet.com/casino/live/roulette</loc></urlset>"
        : `<script id="__NEXT_DATA__" type="application/json">${JSON.stringify({ props: { pageProps: { fallback: { "/api/slots/details/provider-lucky/slot/en": { id: 12, title: "幸運 — Lucky", producer: "Provider", type: "slots", custom_banner: "https://assets.rbgcdn.com/game.png", statistics: { irrelevant: true } } } } } })}</script>`,
    );
  });
  expect(await source.index(new AbortController().signal)).toEqual({
    ok: true,
    value: ["provider-lucky"],
  });
  const game = await source.game("provider-lucky", new AbortController().signal);
  expect(game).toMatchObject({
    ok: true,
    value: { key: "rainbet:12", title: "幸運 — Lucky", provider: "Provider", source: "catalog" },
  });
  expect((await source.game("../../private", new AbortController().signal)).ok).toBe(false);
  expect(requests).toEqual([
    "https://rainbet.com/sitemap/games.xml",
    "https://rainbet.com/casino/slots/provider-lucky",
  ]);
});

it("returns an actionable failure instead of accepting a challenge page as an empty catalog", async () => {
  const source = createRainbetGameCatalogSource(async () => new Response("<html>Challenge</html>"));
  expect(await source.index(new AbortController().signal)).toMatchObject({
    ok: false,
    error: { code: "catalog_unavailable" },
  });
});

it("reads public provider names and preserves known multi-word URL aliases", async () => {
  const source = createRainbetGameCatalogSource(
    async () =>
      new Response(
        `<script id="__NEXT_DATA__">${JSON.stringify({ props: { pageProps: { providers: [{ name: "Pragmatic Play" }, { name: "VoltEnt (Wazdan)" }, { name: "True Labs" }, { name: "Play'n Go" }] } } })}</script>`,
      ),
  );
  const result = await source.providers?.(new AbortController().signal);
  expect(result).toMatchObject({
    ok: true,
    value: [
      { name: "Pragmatic Play", prefixes: ["pragmatic-play"] },
      { name: "VoltEnt (Wazdan)", prefixes: ["voltent-wazdan", "wazdan", "voltent"] },
      { name: "True Labs", prefixes: ["true-labs", "truelab"] },
      { name: "Play'n Go", prefixes: ["playn-go"] },
    ],
  });
});

it("names itself to Rainbet, whose edge refuses the runtime's default user agent", async () => {
  const agents: (string | null)[] = [];
  const source = createRainbetGameCatalogSource(async (_input, init) => {
    agents.push(new Headers(init?.headers).get("user-agent"));
    return new Response(
      "<urlset><loc>https://rainbet.com/casino/slots/provider-lucky</loc></urlset>",
    );
  });
  await source.index(new AbortController().signal);
  expect(agents).toEqual([expect.stringMatching(/^ghost-stream\//)]);
});
