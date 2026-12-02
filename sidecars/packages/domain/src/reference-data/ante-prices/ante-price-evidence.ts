import type { AntePriceEvidence } from "../../ante-prices/ante-prices";

/**
 * The ante evidence shipped with the app: none. Ante prices come in a separate data pack,
 * coming later; until then every indexed slot is listed as Undocumented and the ante view says so.
 */
export const antePriceEvidence: readonly AntePriceEvidence[] = [];
