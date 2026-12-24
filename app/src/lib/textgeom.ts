// Working with a page's characters and their boxes: hit testing, selection shapes, words.
import type { PageText, Rect } from "../backend";

/** A page's text prepared for fast lookups. */
export interface TextPage {
  /** One entry per character (a full Unicode scalar, never half a surrogate pair). */
  chars: string[];
  /** Flat [x, y, w, h] per character, in points. */
  boxes: Float32Array;
}

export function prepareText(text: PageText): TextPage {
  return { chars: Array.from(text.text), boxes: Float32Array.from(text.boxes) };
}

function hasBox(page: TextPage, i: number): boolean {
  return page.boxes[i * 4 + 2]! > 0 || page.boxes[i * 4 + 3]! > 0;
}

/**
 * The character nearest to a point, or -1 if the page has no text. Vertical distance
 * counts for more than horizontal so that dragging past the end of a line stays on it.
 */
export function charAt(page: TextPage, x: number, y: number): number {
  let best = -1;
  let bestScore = Infinity;
  for (let i = 0; i < page.chars.length; i++) {
    if (!hasBox(page, i)) continue;
    const bx = page.boxes[i * 4]!;
    const by = page.boxes[i * 4 + 1]!;
    const bw = page.boxes[i * 4 + 2]!;
    const bh = page.boxes[i * 4 + 3]!;
    const dx = x < bx ? bx - x : x > bx + bw ? x - (bx + bw) : 0;
    const dy = y < by ? by - y : y > by + bh ? y - (by + bh) : 0;
    const score = dx + dy * 4;
    if (score < bestScore) {
      bestScore = score;
      best = i;
      if (score === 0) break;
    }
  }
  return best;
}

/** True if the point is on or very near some text. */
export function isOverText(page: TextPage, x: number, y: number, slack = 3): boolean {
  const i = charAt(page, x, y);
  if (i < 0) return false;
  const bx = page.boxes[i * 4]!;
  const by = page.boxes[i * 4 + 1]!;
  const bw = page.boxes[i * 4 + 2]!;
  const bh = page.boxes[i * 4 + 3]!;
  return x >= bx - slack && x <= bx + bw + slack && y >= by - slack && y <= by + bh + slack;
}

/**
 * The caret position for a point: an index from 0 to chars.length. Clicking the right
 * half of a character puts the caret after it.
 */
export function caretAt(page: TextPage, x: number, y: number): number {
  const i = charAt(page, x, y);
  if (i < 0) return 0;
  const bx = page.boxes[i * 4]!;
  const bw = page.boxes[i * 4 + 2]!;
  return x > bx + bw / 2 ? i + 1 : i;
}

/** Merges the boxes of characters in [start, end) into one rectangle per line. */
export function rangeRects(page: TextPage, start: number, end: number): Rect[] {
  const rects: Rect[] = [];
  const from = Math.max(0, start);
  const to = Math.min(page.chars.length, end);
  for (let i = from; i < to; i++) {
    if (!hasBox(page, i)) continue;
    const x = page.boxes[i * 4]!;
    const y = page.boxes[i * 4 + 1]!;
    const w = page.boxes[i * 4 + 2]!;
    const h = page.boxes[i * 4 + 3]!;
    const last = rects[rects.length - 1];
    const overlap = last ? Math.min(last.y + last.h, y + h) - Math.max(last.y, y) : 0;
    if (last && overlap > 0.5 * Math.min(last.h, h) && x + w >= last.x - last.h) {
      const right = Math.max(last.x + last.w, x + w);
      const bottom = Math.max(last.y + last.h, y + h);
      last.x = Math.min(last.x, x);
      last.y = Math.min(last.y, y);
      last.w = right - last.x;
      last.h = bottom - last.y;
    } else {
      rects.push({ x, y, w, h });
    }
  }
  return rects;
}

const WORD = /[\p{L}\p{N}_'’]/u;

/** The [start, end) range of the word around a caret position. */
export function wordAt(page: TextPage, index: number): [number, number] {
  const n = page.chars.length;
  if (n === 0) return [0, 0];
  let i = Math.min(Math.max(index, 0), n - 1);
  if (!WORD.test(page.chars[i]!) && i > 0 && WORD.test(page.chars[i - 1]!)) i--;
  if (!WORD.test(page.chars[i]!)) return [i, i + 1];
  let start = i;
  let end = i + 1;
  while (start > 0 && WORD.test(page.chars[start - 1]!)) start--;
  while (end < n && WORD.test(page.chars[end]!)) end++;
  return [start, end];
}

/** The [start, end) range of the line around a caret position. */
export function lineAt(page: TextPage, index: number): [number, number] {
  const n = page.chars.length;
  if (n === 0) return [0, 0];
  const i = Math.min(Math.max(index, 0), n - 1);
  const isBreak = (c: string) => c === "\n" || c === "\r";
  let start = i;
  let end = i;
  while (start > 0 && !isBreak(page.chars[start - 1]!)) start--;
  while (end < n && !isBreak(page.chars[end]!)) end++;
  return [start, end];
}

/** The text of [start, end) as a person would expect it on the clipboard. */
export function plainText(page: TextPage, start: number, end: number): string {
  return page.chars
    .slice(Math.max(0, start), Math.min(page.chars.length, end))
    .join("")
    .replace(/\u0002/g, "-")
    .replace(/\r\n?/g, "\n")
    .replace(/\u0000|\uFFFE|\uFFFF/g, "");
}
