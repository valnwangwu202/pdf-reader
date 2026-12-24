import { describe, expect, it } from "vitest";
import { tilesFor } from "./tiles";

describe("tilesFor", () => {
  it("covers the visible area exactly once and stays inside the page", () => {
    const tiles = tilesFor(2000, 3000, { left: 100, top: 900, right: 1900, bottom: 1700 }, 768);
    const keys = new Set(tiles.map((t) => `${t.col}:${t.row}`));
    expect(keys.size).toBe(tiles.length);
    // Columns 0..2, rows 1..2.
    expect(tiles.length).toBe(6);
    for (const t of tiles) {
      expect(t.x + t.w).toBeLessThanOrEqual(2000);
      expect(t.y + t.h).toBeLessThanOrEqual(3000);
      expect(t.w).toBeGreaterThan(0);
    }
  });

  it("trims the last column and row to the page edge", () => {
    const tiles = tilesFor(1000, 800, { left: 0, top: 0, right: 1000, bottom: 800 }, 768);
    const corner = tiles.find((t) => t.col === 1 && t.row === 1)!;
    expect(corner).toMatchObject({ x: 768, y: 768, w: 232, h: 32 });
  });

  it("returns nothing when the page is out of view", () => {
    expect(tilesFor(1000, 1000, { left: 0, top: 1200, right: 1000, bottom: 2000 })).toEqual([]);
    expect(tilesFor(1000, 1000, { left: 0, top: -500, right: 1000, bottom: 0 })).toEqual([]);
  });

  it("orders tiles from the middle of the visible area outwards", () => {
    const tiles = tilesFor(768 * 3, 768 * 3, { left: 0, top: 0, right: 768 * 3, bottom: 768 * 3 }, 768);
    expect(tiles[0]).toMatchObject({ col: 1, row: 1 });
  });
});
