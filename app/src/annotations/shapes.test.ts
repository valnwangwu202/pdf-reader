import { describe, expect, it } from "vitest";
import type { Annotation } from "../backend";
import { annotationAt, arrowStrokes, clampRect, dashedStrokes, doubleArrowStrokes, hits, outlineStrokes, simplifyStroke } from "./shapes";

const base: Annotation = {
  id: "a",
  kind: "rectangle",
  quads: [],
  strokes: [],
  rect: { x: 100, y: 100, w: 100, h: 50 },
  bounds: { x: 100, y: 100, w: 100, h: 50 },
  color: "#000000",
  fill: null,
  opacity: 1,
  width: 2,
  fontSize: 12,
  contents: "",
  author: "",
  modified: "",
};

describe("simplifyStroke", () => {
  it("drops points that lie on a straight run and keeps corners", () => {
    const line = [0, 0, 1, 0.01, 2, 0, 3, -0.01, 4, 0];
    expect(simplifyStroke(line, 0.2)).toEqual([0, 0, 4, 0]);
    const corner = [0, 0, 5, 0, 10, 0, 10, 5, 10, 10];
    expect(simplifyStroke(corner, 0.2)).toEqual([0, 0, 10, 0, 10, 10]);
    expect(simplifyStroke([1, 2, 3, 4], 5)).toEqual([1, 2, 3, 4]);
  });
});

describe("arrowStrokes", () => {
  it("draws a shaft and a head that ends at the tip", () => {
    const [shaft, head] = arrowStrokes(0, 0, 100, 0, 2);
    expect(shaft).toEqual([0, 0, 100, 0]);
    expect(head!.slice(2, 4)).toEqual([100, 0]);
    // Barbs sit behind the tip, one each side of the shaft.
    expect(head![0]).toBeLessThan(100);
    expect(Math.sign(head![1]!)).toBe(-Math.sign(head![5]!));
    expect(arrowStrokes(5, 5, 5, 5, 2)).toHaveLength(1);
  });
});

describe("hits", () => {
  it("picks a hollow rectangle by its outline only", () => {
    expect(hits(base, 100, 120, 3)).toBe(true);
    expect(hits(base, 150, 125, 3)).toBe(false);
    expect(hits({ ...base, fill: "#ffffff" }, 150, 125, 3)).toBe(true);
    expect(hits(base, 90, 120, 3)).toBe(false);
  });
  it("picks an ellipse by its outline, or anywhere inside when filled", () => {
    const oval: Annotation = { ...base, kind: "ellipse" };
    expect(hits(oval, 100, 125, 3)).toBe(true);
    expect(hits(oval, 150, 125, 3)).toBe(false);
    expect(hits(oval, 101, 101, 3)).toBe(false); // the corner of its box is outside the oval
    expect(hits({ ...oval, fill: "#ffffff" }, 150, 125, 3)).toBe(true);
  });
  it("picks ink near its strokes", () => {
    const ink: Annotation = { ...base, kind: "ink", rect: null, strokes: [[100, 100, 200, 150]], width: 4 };
    expect(hits(ink, 150, 125, 3)).toBe(true);
    expect(hits(ink, 150, 135, 3)).toBe(false);
  });
  it("picks text markup inside its lines only", () => {
    const mark: Annotation = { ...base, kind: "highlight", rect: null, quads: [{ x: 100, y: 100, w: 100, h: 12 }, { x: 100, y: 138, w: 40, h: 12 }] };
    expect(hits(mark, 150, 105, 3)).toBe(true);
    expect(hits(mark, 150, 125, 3)).toBe(false);
    expect(hits(mark, 120, 140, 3)).toBe(true);
  });
  it("prefers the annotation drawn last", () => {
    const under: Annotation = { ...base, id: "under", fill: "#fff" };
    const over: Annotation = { ...base, id: "over", fill: "#fff" };
    expect(annotationAt([under, over], 150, 125, 3)?.id).toBe("over");
    expect(annotationAt([under, over], 5, 5, 3)).toBeNull();
  });
});

describe("clampRect", () => {
  it("keeps a box on the page", () => {
    expect(clampRect({ x: -5, y: 790, w: 20, h: 20 }, 600, 800)).toEqual({ x: 0, y: 780, w: 20, h: 20 });
  });
});

describe("more lines and shapes", () => {
  it("puts a head on both ends of a two-way arrow", () => {
    const strokes = doubleArrowStrokes(0, 0, 100, 0, 2);
    expect(strokes).toHaveLength(3);
    expect(strokes[1]!.slice(2, 4)).toEqual([100, 0]);
    expect(strokes[2]!.slice(2, 4)).toEqual([0, 0]);
  });

  it("breaks a dashed line into pieces that start and end on the line", () => {
    const strokes = dashedStrokes(0, 0, 100, 0, 2);
    expect(strokes.length).toBeGreaterThan(3);
    expect(strokes[0]!.slice(0, 2)).toEqual([0, 0]);
    for (const s of strokes) {
      expect(s[1]).toBeCloseTo(0);
      expect(s[2]!).toBeLessThanOrEqual(100);
    }
  });

  it("draws each outline closed and touching every side of its box", () => {
    const box = { x: 10, y: 20, w: 80, h: 40 };
    for (const shape of ["triangle", "diamond", "pentagon", "hexagon", "star"] as const) {
      const [stroke] = outlineStrokes(shape, box);
      const xs = stroke!.filter((_, i) => i % 2 === 0);
      const ys = stroke!.filter((_, i) => i % 2 === 1);
      expect(Math.min(...xs)).toBeCloseTo(10);
      expect(Math.max(...xs)).toBeCloseTo(90);
      expect(Math.min(...ys)).toBeCloseTo(20);
      expect(Math.max(...ys)).toBeCloseTo(60);
      expect(stroke!.slice(0, 2)).toEqual(stroke!.slice(-2));
    }
  });
});
