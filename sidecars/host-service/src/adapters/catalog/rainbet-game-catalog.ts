import { z } from "zod";
import { bonusGameSchema } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import { rainbetSlotSlugSchema } from "@ghost-stream/domain/catalog/game-catalog.ts";
import type { GameCatalogSource } from "@ghost-stream/domain/catalog/game-catalog.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { GameProvider } from "@ghost-stream/domain/catalog/game-provider.ts";

const providerPageSchema = z.object({
  props: z.object({
    pageProps: z.object({
      providers: z
        .array(z.object({ name: z.string().trim().min(1).max(150) }))
        .min(1)
        .max(300),
    }),
  }),
});

const gamePageSchema = z.object({
  props: z.object({
    pageProps: z.object({
      fallback: z.record(
        z.string(),
        z.object({
          id: z.number().int().positive(),
          title: z.string(),
          producer: z.string(),
          type: z.literal("slots"),
          custom_banner: z.string().nullable().optional(),
          icon: z.string().nullable().optional(),
        }),
      ),
    }),
  }),
});
/** How the service names itself to Rainbet's public pages. */
const catalogUserAgent = "ghost-stream/1.0 (game catalogue)";

const unavailable = <T>(message: string) =>
  LedgerResult.error<T>(
    "catalog_unavailable",
    `${message} Cached games and your hunt are preserved. Retry or add the game manually.`,
  );

/** Reads a public sitemap and selected public page metadata, with bounded response size and time. */
export function createRainbetGameCatalogSource(
  fetcher: (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>,
): GameCatalogSource {
  const text = async (url: string, signal: AbortSignal): Promise<LedgerResult<string>> => {
    try {
      const response = await fetcher(url, {
        signal: AbortSignal.any([signal, AbortSignal.timeout(15_000)]),
        redirect: "error",
        // Rainbet's edge refuses the runtime's default `Bun/<version>` agent with 403; an honest app name is accepted.
        headers: { Accept: "text/html, application/xml", "User-Agent": catalogUserAgent },
      });
      if (!response.ok || !response.body)
        return unavailable(`Rainbet catalog returned HTTP ${response.status}.`);
      const reader = response.body.getReader();
      const decoder = new TextDecoder("utf-8", { fatal: true });
      let result = "";
      let size = 0;
      try {
        for (;;) {
          const chunk = await reader.read();
          if (chunk.done) break;
          size += chunk.value.byteLength;
          if (size > 5 * 1024 * 1024) {
            await reader.cancel();
            return unavailable("Rainbet catalog response exceeded 5 MiB.");
          }
          result += decoder.decode(chunk.value, { stream: true });
        }
        return LedgerResult.ok(result + decoder.decode());
      } finally {
        reader.releaseLock();
      }
    } catch {
      return unavailable("Could not reach or decode Rainbet's public catalog.");
    }
  };
  return {
    async providers(signal) {
      const response = await text("https://rainbet.com/casino/slots", signal);
      if (!response.ok) return response;
      const script = response.value.match(
        /<script[^>]*id="__NEXT_DATA__"[^>]*>([\s\S]*?)<\/script>/,
      )?.[1];
      if (!script) return unavailable("The public lobby did not expose its provider list.");
      try {
        const parsed = providerPageSchema.safeParse(JSON.parse(script));
        return parsed.success
          ? LedgerResult.ok(
              parsed.data.props.pageProps.providers.map((provider) =>
                GameProvider.fromName(provider.name),
              ),
            )
          : unavailable("The public provider list has an unexpected format.");
      } catch {
        return unavailable("The public provider list could not be read.");
      }
    },
    async index(signal) {
      const response = await text("https://rainbet.com/sitemap/games.xml", signal);
      if (!response.ok) return response;
      const slugs = [
        ...new Set(
          [
            ...response.value.matchAll(
              /<loc>\s*https:\/\/rainbet\.com\/casino\/slots\/([^<\s]+)\s*<\/loc>/g,
            ),
          ].flatMap((match) => (match[1] ? [match[1]] : [])),
        ),
      ];
      const parsed = z.array(rainbetSlotSlugSchema).min(1).max(25_000).safeParse(slugs);
      return parsed.success
        ? LedgerResult.ok(parsed.data)
        : unavailable("The public game index did not contain a valid slot inventory.");
    },
    async game(slug, signal) {
      const valid = rainbetSlotSlugSchema.safeParse(slug);
      if (!valid.success)
        return LedgerResult.error("invalid_input", "Select a game from the Rainbet catalog.");
      const response = await text(`https://rainbet.com/casino/slots/${valid.data}`, signal);
      if (!response.ok) return response;
      const script = response.value.match(
        /<script[^>]*id="__NEXT_DATA__"[^>]*>([\s\S]*?)<\/script>/,
      )?.[1];
      if (!script) return unavailable("The public game page did not expose its game metadata.");
      try {
        const parsed = gamePageSchema.safeParse(JSON.parse(script));
        if (!parsed.success)
          return unavailable("Rainbet's game metadata has an unexpected format.");
        const data = parsed.data.props.pageProps.fallback[`/api/slots/details/${slug}/slot/en`];
        if (!data) return unavailable("No matching slot metadata was found on the selected page.");
        const image = bonusGameSchema
          .pick({ imageUrl: true })
          .safeParse({ imageUrl: data.custom_banner ?? data.icon ?? null });
        const game = bonusGameSchema.safeParse({
          key: `rainbet:${data.id}`,
          source: "catalog",
          title: data.title,
          provider: data.producer,
          imageUrl: image.success ? image.data.imageUrl : null,
        });
        return game.success
          ? LedgerResult.ok(game.data)
          : unavailable("The game title or provider could not be validated.");
      } catch {
        return unavailable("The public game metadata could not be read.");
      }
    },
  };
}
