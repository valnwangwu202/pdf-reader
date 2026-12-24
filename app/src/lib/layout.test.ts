import { describe, expect, it } from "vitest";
import { CSS_PX_PER_POINT, Layout, nextZoomStep, PAGE_GAP } from "./layout";

const A4 = { w: 595, h: 842 };
const WIDE = { w: 842, h: 595 };

describe("Layout", () => {
  const layout = new Layout([A4, A4, WIDE, A4]);

  it("stacks pages top to bottom with a gap between them", () => {
    const first = layout.pageBox(0, 1, 2000);
    const second = layout.pageBox(1, 1, 2000);
    expect(first.top).toBe(PAGE_GAP);
    expect(first.height).toBe(Math.round(842 * CSS_PX_PER_POINT));
    expect(second.top - (first.top + first.height)).toBeGreaterThanOrEqual(PAGE_GAP - 1);
    expect(second.top - (first.top + first.height)).toBeLessThanOrEqual(PAGE_GAP + 1);
  });

  it("centres each page, including narrower ones beside a wide page", () => {
    const narrow = layout.pageBox(0, 1, 2000);
    const wide = layout.pageBox(2, 1, 2000);
    expect(Math.abs(narrow.left + narrow.width / 2 - 1000)).toBeLessThanOrEqual(1);
    expect(Math.abs(wide.left + wide.width / 2 - 1000)).toBeLessThanOrEqual(1);
    // In a viewport narrower than the widest page, content is as wide as that page.
    expect(layout.contentWidth(1, 300)).toBe(Math.ceil(842 * CSS_PX_PER_POINT) + 2 * PAGE_GAP);
  });

  it("finds the page at a scroll offset", () => {
    for (let i = 0; i < 4; i++) {
      const box = layout.pageBox(i, 1.5, 1000);
      expect(layout.pageAt(box.top, 1.5)).toBe(i);
      expect(layout.pageAt(box.top + box.height - 1, 1.5)).toBe(i);
    }
    expect(layout.pageAt(0, 1)).toBe(0);
    expect(layout.pageAt(1e9, 1)).toBe(3);
  });

  it("reports the page that fills most of the viewport as current", () => {
    const second = layout.pageBox(1, 1, 1000);
    // Viewport mostly on page 2 with a strip of page 1 above it.
    expect(layout.currentPage(second.top - 100, 800, 1, 1000)).toBe(1);
    // Viewport mostly still on page 1.
    expect(layout.currentPage(second.top - 700, 800, 1, 1000)).toBe(0);
  });

  it("fits the widest page to the viewport width", () => {
    const zoom = layout.fitWidthZoom(1200);
    const wide = layout.pageBox(2, zoom, 1200);
    expect(wide.width).toBeGreaterThan(1200 - 2 * PAGE_GAP - 2);
    expect(wide.width).toBeLessThanOrEqual(1200 - 2 * PAGE_GAP);
  });

  it("fits a whole page inside the viewport", () => {
    const zoom = layout.fitPageZoom(0, 1200, 700);
    const box = layout.pageBox(0, zoom, 1200);
    expect(box.height).toBeLessThanOrEqual(700 - 2 * PAGE_GAP);
    expect(box.height).toBeGreaterThan(700 - 2 * PAGE_GAP - 2);
  });

  it("total height covers the last page plus a gap", () => {
    const last = layout.pageBox(3, 2, 1000);
    const total = layout.contentHeight(2);
    expect(total - (last.top + last.height)).toBeGreaterThanOrEqual(PAGE_GAP - 2);
    expect(total - (last.top + last.height)).toBeLessThanOrEqual(PAGE_GAP + 2);
  });
});

describe("nextZoomStep", () => {
  it("moves to the neighbouring preset", () => {
    expect(nextZoomStep(1, 1)).toBe(1.1);
    expect(nextZoomStep(1, -1)).toBe(0.9);
    expect(nextZoomStep(1.07, 1)).toBe(1.1);
    expect(nextZoomStep(1.07, -1)).toBe(1);
  });
  it("stops at the limits", () => {
    expect(nextZoomStep(64, 1)).toBe(64);
    expect(nextZoomStep(0.1, -1)).toBe(0.1);
  });
});
