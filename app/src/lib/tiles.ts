// Splitting a page into fixed-size tiles in device pixels. Pure arithmetic, no DOM.

/** Tile edge in device pixels. */
export const TILE_SIZE = 768;

export interface TileSpec {
  col: number;
  row: number;
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface PixelRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/**
 * The tiles of a `pageW` x `pageH` device-pixel page that overlap `visible`
 * (also in device pixels, relative to the page), nearest the middle of it first.
 */
export function tilesFor(pageW: number, pageH: number, visible: PixelRect, tileSize = TILE_SIZE): TileSpec[] {
  const left = Math.max(0, visible.left);
  const top = Math.max(0, visible.top);
  const right = Math.min(pageW, visible.right);
  const bottom = Math.min(pageH, visible.bottom);
  if (right <= left || bottom <= top) return [];

  const firstCol = Math.floor(left / tileSize);
  const lastCol = Math.floor((right - 1) / tileSize);
  const firstRow = Math.floor(top / tileSize);
  const lastRow = Math.floor((bottom - 1) / tileSize);

  const tiles: TileSpec[] = [];
  for (let row = firstRow; row <= lastRow; row++) {
    for (let col = firstCol; col <= lastCol; col++) {
      const x = col * tileSize;
      const y = row * tileSize;
      tiles.push({ col, row, x, y, w: Math.min(tileSize, pageW - x), h: Math.min(tileSize, pageH - y) });
    }
  }
  const cx = (left + right) / 2;
  const cy = (top + bottom) / 2;
  const distance = (t: TileSpec) => Math.abs(t.x + t.w / 2 - cx) + Math.abs(t.y + t.h / 2 - cy);
  return tiles.sort((a, b) => distance(a) - distance(b));
}

export function tileKey(t: { col: number; row: number }): string {
  return `${t.col}:${t.row}`;
}
