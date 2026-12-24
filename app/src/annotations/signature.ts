// A hand-drawn signature: kept on this computer, and stamped onto pages as ink.
import { simplifyStroke, smoothStroke } from "./shapes";

/** Strokes scaled so the signature is 1 wide and `aspect` tall; each is x, y, x, y, ... */
export interface Signature {
  strokes: number[][];
  aspect: number;
}

const KEY = "signature";
/** How wide a signature lands on the page, in points (about 5.5 cm). */
export const SIGNATURE_WIDTH = 160;

/** Trims the empty space around what was drawn on the pad; null if nothing worth keeping was drawn. */
export function normalise(drawn: number[][]): Signature | null {
  const strokes = drawn.filter((s) => s.length >= 4);
  let [x1, y1, x2, y2] = [Infinity, Infinity, -Infinity, -Infinity];
  for (const s of strokes) {
    for (let i = 0; i < s.length; i += 2) {
      x1 = Math.min(x1, s[i]!);
      x2 = Math.max(x2, s[i]!);
      y1 = Math.min(y1, s[i + 1]!);
      y2 = Math.max(y2, s[i + 1]!);
    }
  }
  const w = x2 - x1;
  const h = y2 - y1;
  // A dot or a stray tap is not a signature.
  if (strokes.length === 0 || Math.max(w, h) < 12) return null;
  const size = Math.max(w, 1);
  return {
    strokes: strokes.map((s) => simplifyStroke(s, 0.4).map((v, i) => Number(((v - (i % 2 === 0 ? x1 : y1)) / size).toFixed(4)))),
    aspect: Math.max(h / size, 0.05),
  };
}

/**
 * The signature's strokes in page points, centred on (cx, cy) and kept inside the page.
 * A tall signature is narrowed so it is never more than 80 points high.
 */
export function place(signature: Signature, cx: number, cy: number, pageW: number, pageH: number): number[][] {
  const margin = 2;
  let width = Math.min(SIGNATURE_WIDTH, pageW - 2 * margin, 80 / signature.aspect);
  width = Math.min(width, (pageH - 2 * margin) / signature.aspect);
  const height = width * signature.aspect;
  const left = Math.min(Math.max(cx - width / 2, margin), pageW - margin - width);
  const top = Math.min(Math.max(cy - height / 2, margin), pageH - margin - height);
  // Rounded here, so the signature on the page is curves and not a chain of straight lines.
  return signature.strokes.map((s) => smoothStroke(s).map((v, i) => (i % 2 === 0 ? left : top) + v * width));
}

export function loadSignature(): Signature | null {
  try {
    const found = JSON.parse(localStorage.getItem(KEY) ?? "null") as Signature | null;
    if (found && Array.isArray(found.strokes) && found.strokes.length > 0 && typeof found.aspect === "number") return found;
  } catch {
    // Unreadable: treat as none saved.
  }
  return null;
}

export function saveSignature(signature: Signature | null): void {
  if (signature) localStorage.setItem(KEY, JSON.stringify(signature));
  else localStorage.removeItem(KEY);
}
