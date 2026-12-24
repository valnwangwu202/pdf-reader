import { describe, expect, it } from "vitest";
import { clickSelection, dropTarget, nudgeGap } from "./pageMoves";

describe("dropTarget", () => {
  it("moves one page down", () => {
    // Page 0 dropped before page 3: it ends up at position 2.
    expect(dropTarget([0], 3)).toBe(2);
  });
  it("moves one page up", () => {
    expect(dropTarget([4], 1)).toBe(1);
  });
  it("does nothing when dropped beside itself", () => {
    expect(dropTarget([2], 2)).toBeNull();
    expect(dropTarget([2], 3)).toBeNull();
    expect(dropTarget([1, 2], 2)).toBeNull();
  });
  it("gathers scattered pages", () => {
    expect(dropTarget([1, 4], 3)).toBe(2);
    expect(dropTarget([0, 2], 1)).toBe(0); // 0 stays, 2 joins it
  });
  it("handles the ends of the document", () => {
    expect(dropTarget([3], 0)).toBe(0);
    expect(dropTarget([0], 5)).toBe(4);
    expect(dropTarget([], 2)).toBeNull();
  });
});

describe("nudgeGap", () => {
  it("steps a page up and down", () => {
    expect(dropTarget([2], nudgeGap([2], -1, 5)!)).toBe(1);
    expect(dropTarget([2], nudgeGap([2], 1, 5)!)).toBe(3);
  });
  it("stops at the edges", () => {
    expect(nudgeGap([0], -1, 5)).toBeNull();
    expect(nudgeGap([4], 1, 5)).toBeNull();
    expect(nudgeGap([0, 1], -1, 5)).toBeNull();
  });
  it("gathers scattered pages at an edge", () => {
    expect(dropTarget([0, 3], nudgeGap([0, 3], -1, 5)!)).toBe(0);
    expect(dropTarget([1, 4], nudgeGap([1, 4], 1, 5)!)).toBe(3);
  });
  it("moves a group as one", () => {
    expect(dropTarget([1, 2], nudgeGap([1, 2], 1, 5)!)).toBe(2);
    expect(dropTarget([1, 2], nudgeGap([1, 2], -1, 5)!)).toBe(0);
  });
});

describe("clickSelection", () => {
  it("picks one page on a plain click", () => {
    expect([...clickSelection(new Set([1, 2]), 1, 4, false, false)]).toEqual([4]);
  });
  it("toggles with Ctrl", () => {
    expect([...clickSelection(new Set([1]), 1, 3, true, false)].sort()).toEqual([1, 3]);
    expect([...clickSelection(new Set([1, 3]), 1, 3, true, false)]).toEqual([1]);
  });
  it("selects a run with Shift", () => {
    expect([...clickSelection(new Set([4]), 4, 1, false, true)].sort()).toEqual([1, 2, 3, 4]);
  });
});
