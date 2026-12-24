// Where every page sits in the scrolling view. Pure arithmetic, no DOM.
import type { PageSize } from "../backend";

/** CSS pixels per point at 100% zoom (96 dpi screen, 72 points per inch). */
export const CSS_PX_PER_POINT = 96 / 72;
/** Space between pages and around the document, in CSS pixels. */
export const PAGE_GAP = 12;
export const MIN_ZOOM = 0.1;
export const MAX_ZOOM = 64;

export type FitMode = "custom" | "width" | "page";

export interface PageBox {
  left: number;
  top: number;
  width: number;
  height: number;
}

export class Layout {
  /** cumulative[i] = total height in points of pages before page i. */
  private readonly cumulative: Float64Array;
  readonly maxWidthPt: number;
  readonly maxHeightPt: number;

  constructor(readonly pages: readonly PageSize[]) {
    this.cumulative = new Float64Array(pages.length + 1);
    let maxW = 0;
    let maxH = 0;
    pages.forEach((p, i) => {
      this.cumulative[i + 1] = this.cumulative[i]! + p.h;
      maxW = Math.max(maxW, p.w);
      maxH = Math.max(maxH, p.h);
    });
    this.maxWidthPt = maxW;
    this.maxHeightPt = maxH;
  }

  get pageCount(): number {
    return this.pages.length;
  }

  /** CSS pixels per point at the given zoom. */
  static scale(zoom: number): number {
    return zoom * CSS_PX_PER_POINT;
  }

  contentWidth(zoom: number, viewportWidth: number): number {
    return Math.max(viewportWidth, Math.ceil(this.maxWidthPt * Layout.scale(zoom)) + 2 * PAGE_GAP);
  }

  contentHeight(zoom: number): number {
    const n = this.pageCount;
    return Math.ceil(this.cumulative[n]! * Layout.scale(zoom)) + (n + 1) * PAGE_GAP;
  }

  pageBox(index: number, zoom: number, viewportWidth: number): PageBox {
    const s = Layout.scale(zoom);
    const page = this.pages[index]!;
    const width = Math.round(page.w * s);
    const height = Math.round(page.h * s);
    const left = Math.round((this.contentWidth(zoom, viewportWidth) - width) / 2);
    const top = Math.round(this.cumulative[index]! * s) + (index + 1) * PAGE_GAP;
    return { left, top, width, height };
  }

  /** The page whose box (including the gap above it) contains content offset `y`. */
  pageAt(y: number, zoom: number): number {
    const s = Layout.scale(zoom);
    let lo = 0;
    let hi = this.pageCount - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      const top = this.cumulative[mid]! * s + mid * PAGE_GAP;
      if (top <= y) lo = mid;
      else hi = mid - 1;
    }
    return lo;
  }

  /** First and last page that overlap the vertical range, inclusive. */
  visibleRange(scrollTop: number, viewportHeight: number, zoom: number): [number, number] {
    return [this.pageAt(scrollTop, zoom), this.pageAt(scrollTop + Math.max(0, viewportHeight - 1), zoom)];
  }

  /**
   * The page a reader would say they are "on": the one covering the most of the viewport,
   * with ties going to the earlier page.
   */
  currentPage(scrollTop: number, viewportHeight: number, zoom: number, viewportWidth: number): number {
    const [first, last] = this.visibleRange(scrollTop, viewportHeight, zoom);
    let best = first;
    let bestArea = -1;
    for (let i = first; i <= last; i++) {
      const box = this.pageBox(i, zoom, viewportWidth);
      const visible = Math.min(box.top + box.height, scrollTop + viewportHeight) - Math.max(box.top, scrollTop);
      if (visible > bestArea + 0.5) {
        best = i;
        bestArea = visible;
      }
    }
    return best;
  }

  /** The zoom that makes the widest page fill the viewport width. */
  fitWidthZoom(viewportWidth: number): number {
    const usable = Math.max(50, viewportWidth - 2 * PAGE_GAP);
    return clampZoom(usable / (this.maxWidthPt * CSS_PX_PER_POINT));
  }

  /** The zoom that shows the whole of `page` at once. */
  fitPageZoom(page: number, viewportWidth: number, viewportHeight: number): number {
    const size = this.pages[page] ?? this.pages[0]!;
    const usableW = Math.max(50, viewportWidth - 2 * PAGE_GAP);
    const usableH = Math.max(50, viewportHeight - 2 * PAGE_GAP);
    return clampZoom(Math.min(usableW / (size.w * CSS_PX_PER_POINT), usableH / (size.h * CSS_PX_PER_POINT)));
  }
}

export function clampZoom(zoom: number): number {
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, zoom));
}

/** The zoom levels the + and - buttons step through. */
export const ZOOM_STEPS = [0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3, 4, 6, 8, 12, 16, 24, 32, 64];

export function nextZoomStep(zoom: number, direction: 1 | -1): number {
  const eps = 0.001;
  if (direction > 0) {
    return ZOOM_STEPS.find((z) => z > zoom + eps) ?? MAX_ZOOM;
  }
  return [...ZOOM_STEPS].reverse().find((z) => z < zoom - eps) ?? MIN_ZOOM;
}
