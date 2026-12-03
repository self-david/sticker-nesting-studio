import type { FacetCount, MergeGroup } from "../types";
import { fold } from "./search";

/** The name reduced to the letters and words that identify the work. */
function keyOf(value: string): string {
  return fold(value)
    .replace(/[^a-z0-9]+/g, " ")
    .trim();
}

/**
 * Two names that look like the same work, found without asking anyone: the
 * same words once accents, case and punctuation are folded, or one name carried
 * inside the other at a word boundary («Dragon Ball» / «Dragon Ball Z»).
 */
function sameWork(a: string, b: string): boolean {
  if (a === b) return true;
  const [short, long] = a.length <= b.length ? [a, b] : [b, a];
  if (long.startsWith(`${short} `)) return true;
  // The same work written without the space: «dragonballz».
  const compactShort = short.replace(/ /g, "");
  const compactLong = long.replace(/ /g, "");
  return compactShort.length >= 6 && compactLong.startsWith(compactShort);
}

/**
 * Series that look like the same work, grouped into proposals. The name with
 * the most stickers is the one that stays; nothing is written here, so the user
 * still chooses which groups to apply. Only the plain spelling is matched: a
 * sequel that does not share the words («Naruto» / «Boruto») is the model's job.
 */
export function localSeriesGroups(series: FacetCount[]): MergeGroup[] {
  const entries = series
    .filter((facet) => facet.value.trim() !== "")
    .map((facet) => ({ value: facet.value, count: facet.count, key: keyOf(facet.value) }))
    .filter((entry) => entry.key !== "");
  if (entries.length < 2) return [];

  // Union-find, so «A» / «A Z» / «A Super» end up as one group.
  const parent = entries.map((_, index) => index);
  const root = (index: number): number => {
    let at = index;
    while (parent[at] !== at) {
      parent[at] = parent[parent[at]];
      at = parent[at];
    }
    return at;
  };
  const union = (a: number, b: number) => {
    const left = root(a);
    const right = root(b);
    if (left !== right) parent[right] = left;
  };

  for (let i = 0; i < entries.length; i += 1) {
    for (let j = i + 1; j < entries.length; j += 1) {
      if (sameWork(entries[i].key, entries[j].key)) union(i, j);
    }
  }

  const buckets = new Map<number, typeof entries>();
  entries.forEach((entry, index) => {
    const key = root(index);
    const bucket = buckets.get(key);
    if (bucket) bucket.push(entry);
    else buckets.set(key, [entry]);
  });

  return [...buckets.values()]
    .filter((bucket) => bucket.length > 1)
    .map((bucket) => {
      const [head, ...rest] = [...bucket].sort(
        (a, b) =>
          b.count - a.count ||
          a.key.length - b.key.length ||
          a.key.localeCompare(b.key, "es"),
      );
      return { canonico: head.value, variantes: rest.map((entry) => entry.value) };
    })
    .sort(
      (a, b) =>
        b.variantes.length - a.variantes.length || a.canonico.localeCompare(b.canonico, "es"),
    );
}
