// Geometry for drawing and picking annotations. Everything is in points from the
// page's top-left corner.
import type { Annotation, Rect } from "../backend";

/** Thins out a freehand stroke (flat x, y list) without visibly changing its shape. */
export function simplifyStroke(points: number[], tolerance: number): number[] {
  const n = points.length / 2;
  if (n <= 2) return points.slice();
  const keep = new Uint8Array(n);
  keep[0] = 1;
  keep[n - 1] = 1;
  const stack: [number, number][] = [[0, n - 1]];
  while (stack.length > 0) {
    const [first, last] = stack.pop()!;
    let worst = 0;
    let index = -1;
    for (let i = first + 1; i < last; i++) {
      const d = distanceToSegment(
        points[i * 2]!,
        points[i * 2 + 1]!,
        points[first * 2]!,
        points[first * 2 + 1]!,
        points[last * 2]!,
        points[last * 2 + 1]!,
      );
      if (d > worst) {
        worst = d;
        index = i;
      }
    }
    if (index >= 0 && worst > tolerance) {
      keep[index] = 1;
      stack.push([first, index], [index, last]);
    }
  }
  const out: number[] = [];
  for (let i = 0; i < n; i++) if (keep[i]) out.push(points[i * 2]!, points[i * 2 + 1]!);
  return out;
}

export function distanceToSegment(px: number, py: number, ax: number, ay: number, bx: number, by: number): number {
  const dx = bx - ax;
  const dy = by - ay;
  const lengthSq = dx * dx + dy * dy;
  const t = lengthSq === 0 ? 0 : Math.min(1, Math.max(0, ((px - ax) * dx + (py - ay) * dy) / lengthSq));
  return Math.hypot(px - (ax + t * dx), py - (ay + t * dy));
}

/** The strokes of an arrow from one point to another: the shaft, then the two barbs. */
export function arrowStrokes(x1: number, y1: number, x2: number, y2: number, width: number): number[][] {
  const length = Math.hypot(x2 - x1, y2 - y1);
  if (length === 0) return [[x1, y1, x2, y2]];
  const head = Math.min(length * 0.6, Math.max(8, width * 4));
  const angle = Math.atan2(y2 - y1, x2 - x1);
  const spread = Math.PI / 7;
  const barb = (side: number) => [x2 - head * Math.cos(angle + side * spread), y2 - head * Math.sin(angle + side * spread)];
  const [lx, ly] = barb(1) as [number, number];
  const [rx, ry] = barb(-1) as [number, number];
  return [
    [x1, y1, x2, y2],
    [lx, ly, x2, y2, rx, ry],
  ];
}

/** An arrow with a head at both ends. */
export function doubleArrowStrokes(x1: number, y1: number, x2: number, y2: number, width: number): number[][] {
  const forward = arrowStrokes(x1, y1, x2, y2, width);
  const back = arrowStrokes(x2, y2, x1, y1, width);
  return back[1] ? [...forward, back[1]] : forward;
}

/** A straight line broken into dashes that grow with the line's thickness. */
export function dashedStrokes(x1: number, y1: number, x2: number, y2: number, width: number): number[][] {
  const length = Math.hypot(x2 - x1, y2 - y1);
  const dash = Math.max(6, width * 4);
  const gap = Math.max(4, width * 3);
  if (length <= dash) return [[x1, y1, x2, y2]];
  const [ux, uy] = [(x2 - x1) / length, (y2 - y1) / length];
  const strokes: number[][] = [];
  for (let at = 0; at < length; at += dash + gap) {
    const end = Math.min(length, at + dash);
    strokes.push([x1 + ux * at, y1 + uy * at, x1 + ux * end, y1 + uy * end]);
  }
  return strokes;
}

/** The shapes that are drawn as one closed outline inside the box dragged out for them. */
export type OutlineShape = "triangle" | "diamond" | "pentagon" | "hexagon" | "star";

/** The corners of a shape, as fractions of its box (0 to 1 across and down). */
function corners(shape: OutlineShape): [number, number][] {
  const ring = (count: number, turn: number, radius: (i: number) => number): [number, number][] =>
    Array.from({ length: count }, (_, i) => {
      const angle = turn + (i * 2 * Math.PI) / count;
      return [Math.cos(angle) * radius(i), Math.sin(angle) * radius(i)] as [number, number];
    });
  let points: [number, number][];
  switch (shape) {
    case "triangle":
      return [[0.5, 0], [1, 1], [0, 1]];
    case "diamond":
      return [[0.5, 0], [1, 0.5], [0.5, 1], [0, 0.5]];
    case "pentagon":
      points = ring(5, -Math.PI / 2, () => 1);
      break;
    case "hexagon":
      points = ring(6, 0, () => 1);
      break;
    case "star":
      points = ring(10, -Math.PI / 2, (i) => (i % 2 === 0 ? 1 : 0.4));
      break;
  }
  // Stretch the ring so it touches every side of the box.
  const xs = points.map((p) => p[0]);
  const ys = points.map((p) => p[1]);
  const [minX, maxX, minY, maxY] = [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)];
  return points.map(([x, y]) => [(x - minX) / (maxX - minX), (y - minY) / (maxY - minY)]);
}

/** The outline of a shape filling a box, as one closed stroke. */
export function outlineStrokes(shape: OutlineShape, r: Rect): number[][] {
  const points = corners(shape);
  const stroke: number[] = [];
  for (const [fx, fy] of [...points, points[0]!]) stroke.push(r.x + fx * r.w, r.y + fy * r.h);
  return [stroke];
}

function inside(r: Rect, x: number, y: number, slack: number): boolean {
  return x >= r.x - slack && x <= r.x + r.w + slack && y >= r.y - slack && y <= r.y + r.h + slack;
}

/** Whether a point is on an annotation, with `slack` points of forgiveness. */
export function hits(a: Annotation, x: number, y: number, slack: number): boolean {
  switch (a.kind) {
    case "highlight":
    case "underline":
    case "strikeout":
    case "squiggly":
      return a.quads.some((q) => inside(q, x, y, 0));
    case "note":
    case "text":
      return inside(a.bounds, x, y, slack);
    case "ink": {
      const reach = a.width / 2 + slack;
      if (!inside(a.bounds, x, y, reach)) return false;
      return a.strokes.some((s) => {
        for (let i = 0; i + 3 < s.length; i += 2) {
          if (distanceToSegment(x, y, s[i]!, s[i + 1]!, s[i + 2]!, s[i + 3]!) <= reach) return true;
        }
        return false;
      });
    }
    case "rectangle": {
      if (!inside(a.bounds, x, y, slack)) return false;
      if (a.fill) return true;
      const reach = a.width / 2 + slack;
      const r = a.bounds;
      // Only the outline counts for a hollow shape, so what is inside it stays reachable.
      return x - r.x <= reach || r.x + r.w - x <= reach || y - r.y <= reach || r.y + r.h - y <= reach;
    }
    case "ellipse": {
      const r = a.bounds;
      const reach = a.width / 2 + slack;
      const [cx, cy, rx, ry] = [r.x + r.w / 2, r.y + r.h / 2, r.w / 2, r.h / 2];
      const scaled = (ex: number, ey: number) => (ex <= 0 || ey <= 0 ? Infinity : ((x - cx) / ex) ** 2 + ((y - cy) / ey) ** 2);
      if (scaled(rx + reach, ry + reach) > 1) return false;
      return a.fill ? true : scaled(rx - reach, ry - reach) >= 1;
    }
  }
}

/** The annotation under a point; later (topmost) ones win. */
export function annotationAt(list: readonly Annotation[], x: number, y: number, slack: number): Annotation | null {
  for (let i = list.length - 1; i >= 0; i--) {
    if (hits(list[i]!, x, y, slack)) return list[i]!;
  }
  return null;
}

/** Moves a rectangle so it lies fully on a page of the given size. */
export function clampRect(r: Rect, pageW: number, pageH: number): Rect {
  const w = Math.min(r.w, pageW);
  const h = Math.min(r.h, pageH);
  return { x: Math.min(Math.max(0, r.x), pageW - w), y: Math.min(Math.max(0, r.y), pageH - h), w, h };
}

/**
 * Rounds the corners of a stroke (flat [x, y, x, y, ...]) by cutting each one twice,
 * so a line kept as a few points is drawn as a curve. The ends stay where they are.
 */
export function smoothStroke(points: number[], rounds = 2): number[] {
  let p = points;
  for (let r = 0; r < rounds && p.length >= 6; r++) {
    const out = [p[0]!, p[1]!];
    for (let i = 0; i + 3 < p.length; i += 2) {
      const [ax, ay, bx, by] = [p[i]!, p[i + 1]!, p[i + 2]!, p[i + 3]!];
      out.push(ax * 0.75 + bx * 0.25, ay * 0.75 + by * 0.25, ax * 0.25 + bx * 0.75, ay * 0.25 + by * 0.75);
    }
    out.push(p[p.length - 2]!, p[p.length - 1]!);
    p = out;
  }
  return p;
}
