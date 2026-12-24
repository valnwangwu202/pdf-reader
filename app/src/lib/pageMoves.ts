// Working out where pages land when they are dragged or nudged in the Pages panel.

/**
 * Pages dropped into the gap before page `gap` (0 = very top, pageCount = very bottom).
 * Returns the position the group starts at afterwards, or null when nothing would change.
 */
export function dropTarget(pages: number[], gap: number): number | null {
  if (pages.length === 0) return null;
  const sorted = [...pages].sort((a, b) => a - b);
  const to = gap - sorted.filter((p) => p < gap).length;
  // Already sitting together at that spot?
  const unchanged = sorted.every((p, i) => p === to + i);
  return unchanged ? null : to;
}

/** Where the given pages are after moving them to start at `to`. */
export function movedPages(pages: number[], to: number): number[] {
  return pages.map((_, i) => to + i);
}

/** The gap a nudge up (-1) or down (+1) drops the pages into, or null at the edge of the document. */
export function nudgeGap(pages: number[], direction: -1 | 1, pageCount: number): number | null {
  if (pages.length === 0) return null;
  const sorted = [...pages].sort((a, b) => a - b);
  const first = sorted[0]!;
  const last = sorted[sorted.length - 1]!;
  const together = last - first === sorted.length - 1;
  if (direction < 0) {
    if (first === 0) return together ? null : 0;
    return first - 1;
  }
  if (last === pageCount - 1) return together ? null : pageCount;
  return last + 2;
}

/** The selection after a click, with Ctrl (toggle one) and Shift (a run from the last click). */
export function clickSelection(old: ReadonlySet<number>, anchor: number | null, page: number, ctrl: boolean, shift: boolean): Set<number> {
  if (shift && anchor !== null) {
    const next = new Set<number>(ctrl ? old : []);
    for (let p = Math.min(anchor, page); p <= Math.max(anchor, page); p++) next.add(p);
    return next;
  }
  if (ctrl) {
    const next = new Set(old);
    if (next.has(page)) next.delete(page);
    else next.add(page);
    return next;
  }
  return new Set([page]);
}
