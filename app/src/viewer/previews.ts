// Small whole-page renders, shared by the page view (as a placeholder while sharp
// tiles load) and the thumbnail strip.
import { newTicket, type Backend, type DocInfo } from "../backend";
import { Lru } from "../lib/lru";

/** Longest edge of a preview, in device pixels. */
const PREVIEW_EDGE = 360;

export class PreviewCache {
  private readonly cache = new Lru<number, Promise<HTMLCanvasElement>>(240, (pending) => {
    void pending.then((canvas) => (canvas.width = 0)).catch(() => undefined);
  });
  private readonly tickets = new Map<number, number>();
  private readonly listeners = new Set<(page: number) => void>();

  constructor(
    private readonly doc: DocInfo,
    private readonly backend: Backend,
  ) {}

  /** `background` renders behind everything on screen; use it for thumbnails. */
  get(page: number, background: boolean): Promise<HTMLCanvasElement> {
    const cached = this.cache.get(page);
    if (cached) return cached;

    const size = this.doc.pages[page]!;
    const scale = PREVIEW_EDGE / Math.max(size.w, size.h);
    const w = Math.max(1, Math.round(size.w * scale));
    const h = Math.max(1, Math.round(size.h * scale));
    const ticket = newTicket();
    this.tickets.set(page, ticket);

    const pending = this.backend
      .renderTile({ doc: this.doc.id, page, scale, x: 0, y: 0, w, h }, background, ticket)
      .then((buffer) => {
        const canvas = document.createElement("canvas");
        canvas.width = w;
        canvas.height = h;
        canvas.getContext("2d")!.putImageData(new ImageData(new Uint8ClampedArray(buffer), w, h), 0, 0);
        return canvas;
      })
      .finally(() => this.tickets.delete(page));
    pending.catch(() => this.cache.delete(page));
    this.cache.set(page, pending);
    return pending;
  }

  /** Abandons a queued preview that is no longer needed. */
  cancel(page: number): void {
    const ticket = this.tickets.get(page);
    if (ticket !== undefined) this.backend.cancel([ticket]);
  }

  /** Forgets a page's preview because the page now looks different. */
  invalidate(page: number): void {
    this.cancel(page);
    this.cache.delete(page);
    for (const listener of this.listeners) listener(page);
  }

  /** Called with a page number when its preview should be fetched again. */
  onInvalidate(listener: (page: number) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  clear(): void {
    this.backend.cancel([...this.tickets.values()]);
    this.cache.clear();
  }
}
