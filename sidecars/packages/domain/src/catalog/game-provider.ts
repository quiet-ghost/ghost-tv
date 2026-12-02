import { z } from "zod";

/** Provider labels come from Rainbet's public lobby; prefixes cover its catalog URL naming. */
export const gameProviderSchema = z.object({
  name: z.string().trim().min(1).max(150),
  prefixes: z
    .array(
      z
        .string()
        .min(1)
        .max(150)
        .regex(/^[a-z0-9]+(?:-[a-z0-9]+)*$/),
    )
    .max(8),
});
/** An empty prefix list leaves unresolved titles unclassified instead of guessing ownership. */
export type GameProvider = z.infer<typeof gameProviderSchema>;

// These alternate URL prefixes were verified against public game-page producers on 2026-09-20.
const aliases = new Map<string, readonly string[]>([
  ["VoltEnt (Wazdan)", ["wazdan", "voltent"]],
  ["True Labs", ["truelab"]],
  ["Clutch Gaming", ["clutch"]],
]);
const slugName = (name: string) =>
  name
    .toLowerCase()
    .replace(/['’]/g, "")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");

/** Multi-word matching and explicit aliases avoid treating the first dash as a provider boundary. */
export const GameProvider = {
  fromName(name: string): GameProvider {
    const normalized = slugName(name);
    return gameProviderSchema.parse({
      name,
      prefixes: [...new Set([...(normalized ? [normalized] : []), ...(aliases.get(name) ?? [])])],
    });
  },
  prefixes(providers: readonly GameProvider[]) {
    return providers
      .flatMap((provider) => provider.prefixes.map((prefix) => ({ name: provider.name, prefix })))
      .toSorted((left, right) => right.prefix.length - left.prefix.length);
  },
  canonical(name: string, providers: readonly GameProvider[]): string {
    return (
      providers.find(
        (provider) => provider.name === name || provider.prefixes.includes(slugName(name)),
      )?.name ?? name
    );
  },
} as const;
