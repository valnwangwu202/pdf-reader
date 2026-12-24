/**
 * Reads a page list such as "1-3, 7, 10-" into zero-based page numbers, in the
 * order written and without repeats. Returns null when the text makes no sense.
 */
export function parsePageRange(text: string, pageCount: number): number[] | null {
  const pages: number[] = [];
  const seen = new Set<number>();
  const parts = text.split(/[,;]/).map((p) => p.trim());
  if (parts.every((p) => p === "")) return null;
  for (const part of parts) {
    if (part === "") continue;
    const match = /^(\d+)?\s*(-|–)?\s*(\d+)?$/.exec(part);
    if (!match || (match[1] === undefined && match[3] === undefined)) return null;
    const isRange = match[2] !== undefined;
    const first = match[1] !== undefined ? Number(match[1]) : 1;
    const last = match[3] !== undefined ? Number(match[3]) : isRange ? pageCount : first;
    if (first < 1 || last < 1 || first > pageCount || last > pageCount) return null;
    const step = first <= last ? 1 : -1;
    for (let n = first; step > 0 ? n <= last : n >= last; n += step) {
      if (!seen.has(n - 1)) {
        seen.add(n - 1);
        pages.push(n - 1);
      }
    }
  }
  return pages.length > 0 ? pages : null;
}
