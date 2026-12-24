import { describe, expect, it } from "vitest";
import { normalise, place, SIGNATURE_WIDTH } from "./signature";

describe("normalise", () => {
  it("trims the space around the drawing and scales it to 1 wide", () => {
    const s = normalise([[100, 50, 300, 150]])!;
    expect(s.aspect).toBeCloseTo(0.5);
    expect(s.strokes).toEqual([[0, 0, 1, 0.5]]);
  });
  it("keeps several strokes in step with each other", () => {
    const s = normalise([
      [10, 10, 110, 10],
      [60, 10, 60, 60],
    ])!;
    expect(s.strokes[1]).toEqual([0.5, 0, 0.5, 0.5]);
  });
  it("refuses a dot or nothing at all", () => {
    expect(normalise([])).toBeNull();
    expect(normalise([[5, 5]])).toBeNull();
    expect(normalise([[5, 5, 7, 6]])).toBeNull();
  });
});

describe("place", () => {
  const wide = { strokes: [[0, 0, 1, 0.25]], aspect: 0.25 };
  it("centres the signature on the click", () => {
    const [stroke] = place(wide, 300, 400, 600, 800);
    expect(stroke).toEqual([300 - SIGNATURE_WIDTH / 2, 400 - 20, 300 + SIGNATURE_WIDTH / 2, 400 + 20]);
  });
  it("keeps it on the page near an edge", () => {
    const [stroke] = place(wide, 595, 5, 600, 800);
    expect(stroke![2]).toBeLessThanOrEqual(598);
    expect(stroke![1]).toBeGreaterThanOrEqual(2);
    expect(stroke![2]! - stroke![0]!).toBeCloseTo(SIGNATURE_WIDTH);
  });
  it("narrows a tall signature", () => {
    const tall = { strokes: [[0, 0, 1, 2]], aspect: 2 };
    const [stroke] = place(tall, 300, 400, 600, 800);
    expect(stroke![3]! - stroke![1]!).toBeCloseTo(80);
    expect(stroke![2]! - stroke![0]!).toBeCloseTo(40);
  });
});
