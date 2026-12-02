/** Bounded LRU storage: average O(1) hits, with explicit entry and retained-data limits. */
export type LedgerCache<T> = {
  get(key: string): T | undefined;
  set(key: string, value: T): void;
  delete(key: string): void;
  clear(): void;
};

/** Cache weights count rows or bytes; oversized results are returned by callers without retention. */
export const LedgerCache = {
  create<T>(maxEntries: number, maxWeight: number, weigh: (value: T) => number): LedgerCache<T> {
    const entries = new Map<string, { value: T; weight: number }>();
    let weight = 0;
    const remove = (key: string) => {
      const entry = entries.get(key);
      if (!entry) return;
      weight -= entry.weight;
      entries.delete(key);
    };
    return {
      get(key) {
        const entry = entries.get(key);
        if (!entry) return undefined;
        entries.delete(key);
        entries.set(key, entry);
        return entry.value;
      },
      set(key, value) {
        const size = weigh(value);
        remove(key);
        if (size > maxWeight || maxEntries < 1) return;
        entries.set(key, { value, weight: size });
        weight += size;
        while (entries.size > maxEntries || weight > maxWeight) {
          const oldest = entries.entries().next();
          if (oldest.done) break;
          entries.delete(oldest.value[0]);
          weight -= oldest.value[1].weight;
        }
      },
      delete: remove,
      clear() {
        entries.clear();
        weight = 0;
      },
    };
  },
} as const;
