// The scrolling page view. Written against the DOM directly rather than as React
// components because it redraws on every scroll frame and manages its own canvases.
import { place as placeSignature, type Signature } from "../annotations/signature";
import { annotationAt, arrowStrokes, clampRect, simplifyStroke, dashedStrokes, doubleArrowStrokes, outlineStrokes, type OutlineShape } from "../annotations/shapes";
import type { AnnotationStore } from "../annotations/store";
import {
  draftOf,
  newTicket,
  type Annotation,
  type AnnotationDraft,
  type AnnotationKind,
  type Backend,
  type DocInfo,
  type FieldChange,
  type FormField,
  type TextEditResult,
  type TextLine,
  type LinkInfo,
  type Rect,
  type SearchHit,
} from "../backend";
import { clampZoom, Layout, nextZoomStep, type FitMode, type PageBox } from "../lib/layout";
import { Lru } from "../lib/lru";
import {
  caretAt,
  isOverText,
  lineAt,
  plainText,
  prepareText,
  rangeRects,
  wordAt,
  type TextPage,
} from "../lib/textgeom";
import { tileKey, tilesFor, type TileSpec } from "../lib/tiles";
import type { PreviewCache } from "./previews";

export interface ViewState {
  /** Zero-based page the reader is on. */
  page: number;
  zoom: number;
  fit: FitMode;
}

export interface ViewerCallbacks {
  onViewChange(state: ViewState): void;
  onSelectionChange(hasSelection: boolean): void;
  onOpenUrl(url: string): void;
  /** An annotation was picked (or none). `anchor` sits just below it, for a popup. */
  onAnnotationSelect?(id: string | null, anchor: HTMLElement | null): void;
  /** The viewer switched tool by itself, e.g. back to selecting after placing a note. */
  onToolChange?(tool: Tool): void;
  /** The number of areas marked for blacking out changed. */
  onRedactMarks?(count: number): void;
  /** Something worth telling the person, such as a font that was swapped. */
  onNotice?(message: string): void;
  onError?(error: unknown): void;
}

export type MarkupTool = "highlight" | "underline" | "strikeout" | "squiggly";
export type DrawTool = "pen" | "line" | "arrow" | "doubleArrow" | "dashed" | "rectangle" | "ellipse" | OutlineShape;
export type Tool = "select" | MarkupTool | DrawTool | "note" | "text" | "sign" | "edit" | "redact";

export interface ToolStyle {
  /** "#rrggbb" */
  color: string;
  /** Line width in points, for the pen and shapes. */
  width: number;
}

const MARKUP_TOOLS: readonly string[] = ["highlight", "underline", "strikeout", "squiggly"];
const DRAW_TOOLS: readonly string[] = ["pen", "line", "arrow", "doubleArrow", "dashed", "rectangle", "ellipse", "triangle", "diamond", "pentagon", "hexagon", "star"];
const SVG_NS = "http://www.w3.org/2000/svg";

/** What the pointer is in the middle of doing with an annotation tool. */
/** What a press, move or release needs to know; a mouse or pen event, or a finger tap made to look like one. */
interface Press {
  readonly button: number;
  readonly detail: number;
  readonly shiftKey: boolean;
  readonly clientX: number;
  readonly clientY: number;
  readonly pointerId: number;
  readonly target: EventTarget | null;
  readonly type: string;
  preventDefault(): void;
}

type TouchState =
  /** A finger is down and has not moved far: it may turn out to be a tap. */
  | { mode: "wait"; start: { x: number; y: number; time: number }; target: EventTarget | null }
  | { mode: "pan"; last: number; vx: number; vy: number }
  | { mode: "pinch"; spread: number; zoom: number; middle: { x: number; y: number } }
  /** The finger is working the chosen tool, as a mouse would. */
  | { mode: "tool" };

/** Signatures go on in dark blue-black, like pen ink. */
const SIGNATURE_INK = "#10206b";

/** How far a finger may wander and still count as a tap, in pixels. */
const TAP_SLOP = 8;
/** How much speed a gliding page keeps from one frame to the next. */
const GLIDE_FRICTION = 0.95;

const spreadOf = (a: { x: number; y: number }, b: { x: number; y: number }): number => Math.hypot(a.x - b.x, a.y - b.y);
const middleOf = (a: { x: number; y: number }, b: { x: number; y: number }) => ({ x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 });

type Gesture =
  | { type: "draw"; tool: DrawTool; page: number; points: number[] }
  | { type: "redact"; page: number; points: number[] }
  | { type: "move"; page: number; annotation: Annotation; fromX: number; fromY: number; dx: number; dy: number; moved: boolean };

export interface ViewerOptions {
  zoom?: number;
  fit?: FitMode;
  page?: number;
  /** Offset from the top of `page`, in points. */
  offset?: number;
}

/** A position in the document's text: a page and a caret index within it. */
interface TextPoint {
  page: number;
  index: number;
}

interface Tile {
  spec: TileSpec;
  canvas: HTMLCanvasElement;
  loaded: boolean;
  ticket: number | null;
  /** Gives back the drawing slot of a request that is no longer wanted. */
  release?: () => void;
}

interface TileLayer {
  el: HTMLDivElement;
  /** Device pixels per point this layer was drawn at. */
  scale: number;
  /** CSS width of the page when the layer was created, to scale it while stale. */
  cssWidth: number;
  pageW: number;
  pageH: number;
  tiles: Map<string, Tile>;
}

interface PageView {
  index: number;
  el: HTMLDivElement;
  preview: HTMLCanvasElement;
  layer: TileLayer | null;
  stale: TileLayer | null;
  overlay: HTMLDivElement;
  /** Vector layer for annotation outlines and shapes being drawn; its units are points. */
  marks: SVGSVGElement;
  /** Shapes left on screen until the page has been redrawn with the real annotation. */
  pending: SVGElement[];
  links: HTMLDivElement;
  linksLoaded: boolean;
  /** Boxes to type in and tick, laid over the form controls drawn on the page. */
  fields: HTMLDivElement;
  /** Outlines of the page's own text while "Edit PDF" is on. */
  edit: HTMLDivElement;
  /** The areas marked for blacking out. */
  redact: HTMLDivElement;
}

/** How many tile renders may be waiting on the engine at once. */
const MAX_IN_FLIGHT = 3;
/** Pages kept mounted beyond the visible ones, on each side. */
const MOUNT_MARGIN = 1;
/** Pause after the last zoom step before re-rendering, so a pinch does not render every step. */
const ZOOM_SETTLE_MS = 90;
/** How long one sharp piece of a page may take before it is given up and asked for again. */
const TILE_PATIENCE_MS = 8_000;
/** How often the page on screen is checked for pieces that are still not sharp. */
const TILE_CHECK_MS = 1_500;

export class Viewer {
  readonly root: HTMLDivElement;
  private readonly content: HTMLDivElement;
  private readonly layout: Layout;
  private readonly pages = new Map<number, PageView>();
  private readonly text = new Lru<number, Promise<TextPage>>(40);
  private readonly textReady = new Map<number, TextPage>();
  private readonly linkCache = new Lru<number, Promise<LinkInfo[]>>(60);

  private zoom: number;
  private fit: FitMode;
  private lastReported: ViewState | null = null;
  private frame = 0;
  private settleTimer = 0;
  private holdTilesUntil = 0;
  private inFlight = 0;
  private tileFailures = 0;
  private holdTimer = 0;
  private sharpAt = performance.now();
  private blurNoted = false;
  private checkTimer = 0;
  private suspended = false;
  private destroyed = false;
  private readonly resizeObserver: ResizeObserver;
  private dprQuery: MediaQueryList | null = null;

  private selection: { anchor: TextPoint; focus: TextPoint } | null = null;
  private dragging: null | { mode: "char" | "word" | "line"; origin: [TextPoint, TextPoint] } = null;
  private lastPointer: { x: number; y: number } | null = null;
  private autoScrollTimer = 0;

  private hits = new Map<number, SearchHit[]>();
  private currentHit: SearchHit | null = null;

  private store: AnnotationStore | null = null;
  private stopStore: (() => void) | null = null;
  private tool: Tool = "select";
  private style: ToolStyle = { color: "#ffeb3c", width: 2 };
  /** Type size for new text boxes, in points. */
  private textSize = 14;
  private gesture: Gesture | null = null;
  private signature: Signature | null = null;
  /** Fingers on the screen right now, by pointer id. */
  private readonly fingers = new Map<number, { x: number; y: number }>();
  private touch: TouchState | null = null;
  /** Once a pen has been used, fingers only move the page, so a resting hand never draws. */
  private penSeen = false;
  private lastTap = { time: 0, x: 0, y: 0, count: 0 };
  private glide = 0;
  private selectedId: string | null = null;
  /** The annotation under the pointer when it went down, picked on release if nothing was dragged. */
  private pressedId: string | null = null;
  private readonly popupAnchor: HTMLDivElement;
  /** The box being typed into, for a new text box or one being changed. */
  private editor: { el: HTMLTextAreaElement; page: number; x: number; y: number; existing: Annotation | null; fontSize: number } | null = null;

  constructor(
    host: HTMLElement,
    private readonly doc: DocInfo,
    private readonly backend: Backend,
    private readonly previews: PreviewCache,
    private readonly callbacks: ViewerCallbacks,
    private readonly options: ViewerOptions = {},
  ) {
    this.layout = new Layout(doc.pages);
    this.zoom = clampZoom(options.zoom ?? 1);
    this.fit = options.fit ?? "width";

    this.root = document.createElement("div");
    this.root.className = "viewer";
    this.root.tabIndex = 0;
    this.content = document.createElement("div");
    this.content.className = "viewer-content";
    this.root.appendChild(this.content);
    this.popupAnchor = document.createElement("div");
    this.popupAnchor.className = "annot-anchor";
    host.appendChild(this.root);

    this.root.addEventListener("scroll", this.onScroll, { passive: true });
    this.root.addEventListener("wheel", this.onWheel, { passive: false });
    this.root.addEventListener("pointerdown", this.onPointerDown);
    this.root.addEventListener("pointermove", this.onPointerMove);
    this.root.addEventListener("pointerup", this.onPointerUp);
    this.root.addEventListener("pointercancel", this.onPointerUp);

    this.resizeObserver = new ResizeObserver(() => this.onResize());
    this.resizeObserver.observe(this.root);
    this.watchPixelRatio();
    // A safety net: whatever went wrong before, a page left blurry is asked for again.
    this.checkTimer = window.setInterval(() => this.checkSharp(), TILE_CHECK_MS);

    this.applyFit();
    this.relayout();
    if (options.page !== undefined) {
      this.goToPage(options.page, options.offset ?? 0);
    }
  }

  // ---- public API ---------------------------------------------------------------

  destroy(): void {
    this.stopGlide();
    this.closeTextEditor(true);
    this.destroyed = true;
    this.stopStore?.();
    cancelAnimationFrame(this.frame);
    clearTimeout(this.settleTimer);
    clearTimeout(this.holdTimer);
    clearInterval(this.checkTimer);
    clearInterval(this.autoScrollTimer);
    this.resizeObserver.disconnect();
    this.dprQuery?.removeEventListener("change", this.onPixelRatioChange);
    for (const index of [...this.pages.keys()]) this.unmountPage(index);
    this.root.remove();
  }

  /** Frees canvases while the tab is hidden. */
  suspend(): void {
    this.suspended = true;
    for (const index of [...this.pages.keys()]) this.unmountPage(index);
  }

  resume(): void {
    this.suspended = false;
    this.onResize();
  }

  focus(): void {
    this.root.focus({ preventScroll: true });
  }

  getState(): ViewState {
    return { page: this.currentPage(), zoom: this.zoom, fit: this.fit };
  }

  /** Where the top of the viewport is, for restoring later. */
  getPosition(): { page: number; offset: number } {
    const page = this.layout.pageAt(this.root.scrollTop, this.zoom);
    const box = this.box(page);
    return { page, offset: Math.max(0, (this.root.scrollTop - box.top) / Layout.scale(this.zoom)) };
  }

  setZoom(zoom: number, anchor?: { clientX: number; clientY: number }): void {
    this.fit = "custom";
    this.changeZoom(clampZoom(zoom), anchor);
  }

  zoomStep(direction: 1 | -1): void {
    this.setZoom(nextZoomStep(this.zoom, direction));
  }

  setFit(fit: FitMode): void {
    this.fit = fit;
    if (fit === "custom") {
      this.report();
      return;
    }
    const page = this.currentPage();
    const before = this.zoom;
    this.applyFit();
    if (before !== this.zoom) {
      this.relayout();
      this.markZoomChanged();
    }
    if (fit === "page") this.goToPage(page);
    this.report();
  }

  goToPage(page: number, offsetPt = 0): void {
    const index = Math.min(Math.max(0, page), this.layout.pageCount - 1);
    const box = this.box(index);
    // Show a sliver of the gap above the page so its top edge is visible.
    const top = box.top + offsetPt * Layout.scale(this.zoom) - (offsetPt > 0 ? 24 : 6);
    this.root.scrollTop = Math.max(0, top);
    this.schedule();
  }

  /** Scrolls the least distance needed to bring a rectangle (in points) into view. */
  revealRect(page: number, rect: Rect): void {
    const box = this.box(page);
    const s = Layout.scale(this.zoom);
    const top = box.top + rect.y * s;
    const bottom = top + rect.h * s;
    const left = box.left + rect.x * s;
    const right = left + rect.w * s;
    const view = this.root;
    const margin = Math.min(120, view.clientHeight / 4);
    if (top < view.scrollTop + margin || bottom > view.scrollTop + view.clientHeight - margin) {
      view.scrollTop = Math.max(0, (top + bottom) / 2 - view.clientHeight / 2);
    }
    if (left < view.scrollLeft || right > view.scrollLeft + view.clientWidth) {
      view.scrollLeft = Math.max(0, left - 40);
    }
    this.schedule();
  }

  setSearchHits(hits: Map<number, SearchHit[]>, current: SearchHit | null): void {
    this.hits = hits;
    this.currentHit = current;
    for (const view of this.pages.values()) this.drawOverlay(view);
  }

  hasSelection(): boolean {
    return this.selection !== null && !samePoint(this.selection.anchor, this.selection.focus);
  }

  clearSelection(): void {
    if (!this.selection) return;
    this.selection = null;
    this.selectionChanged();
  }

  selectAll(): void {
    this.selection = {
      anchor: { page: 0, index: 0 },
      focus: { page: this.layout.pageCount - 1, index: Number.MAX_SAFE_INTEGER },
    };
    this.selectionChanged();
  }

  /** The selected text, reading pages from the engine as needed. */
  async selectedText(): Promise<string> {
    if (!this.hasSelection() || !this.selection) return "";
    const [start, end] = ordered(this.selection.anchor, this.selection.focus);
    const parts: string[] = [];
    for (let page = start.page; page <= end.page; page++) {
      const text = await this.loadText(page);
      const from = page === start.page ? start.index : 0;
      const to = page === end.page ? end.index : text.chars.length;
      parts.push(plainText(text, from, to));
    }
    return parts.join("\n");
  }

  // ---- annotations: public API --------------------------------------------------

  attachAnnotations(store: AnnotationStore): void {
    this.stopStore?.();
    this.store = store;
    this.stopStore = store.onPageChanged((page) => this.refreshPage(page));
    for (const view of this.pages.values()) void store.load(view.index).catch(() => undefined);
  }

  getTool(): Tool {
    return this.tool;
  }

  setTool(tool: Tool): void {
    if (this.tool === tool) return;
    this.tool = tool;
    this.gesture = null;
    this.root.classList.toggle("drawing", DRAW_TOOLS.includes(tool) || tool === "note" || tool === "sign");
    this.root.classList.toggle("typing", tool === "text");
    this.root.classList.toggle("editing", tool === "edit");
    this.root.classList.toggle("redacting", tool === "redact");
    if (tool !== "edit") this.closeLineEditor(true);
    for (const view of this.pages.values()) {
      if (tool === "edit") this.loadEditLines(view);
      else view.edit.replaceChildren();
    }
    this.root.classList.toggle("marking", MARKUP_TOOLS.includes(tool));
    if (tool !== "select") this.selectAnnotation(null);
    for (const view of this.pages.values()) this.drawMarks(view);
  }

  /** The signature the "sign" tool stamps where the page is clicked. */
  setSignature(signature: Signature | null): void {
    this.signature = signature;
  }

  setStyle(style: ToolStyle): void {
    this.style = style;
  }

  /** Turns the selected text into highlights (or underlines, ...), one per page. */
  async markSelection(kind: MarkupTool): Promise<number> {
    if (!this.store || !this.selection || !this.hasSelection()) return 0;
    const [start, end] = ordered(this.selection.anchor, this.selection.focus);
    let made = 0;
    for (let page = start.page; page <= end.page; page++) {
      const text = await this.loadText(page);
      const from = page === start.page ? start.index : 0;
      const to = page === end.page ? end.index : text.chars.length;
      const quads = rangeRects(text, from, to).filter((r) => r.w > 0 && r.h > 0);
      if (quads.length === 0) continue;
      const contents = "";
      await this.store.add(page, { ...this.blankDraft(kind), quads, contents });
      made++;
    }
    this.clearSelection();
    return made;
  }

  selectedAnnotation(): string | null {
    return this.selectedId;
  }

  /** Picks an annotation, optionally scrolling to it. Pass null to pick nothing. */
  selectAnnotation(id: string | null, reveal = false): void {
    const found = id && this.store ? this.store.find(id) : null;
    const next = found ? id : null;
    if (reveal && found) this.revealRect(found.page, found.annotation.bounds);
    if (next === this.selectedId && !reveal) {
      this.placeAnchor();
      return;
    }
    this.selectedId = next;
    for (const view of this.pages.values()) this.drawMarks(view);
    this.placeAnchor();
    this.callbacks.onAnnotationSelect?.(next, next ? this.popupAnchor : null);
  }

  /** The areas marked for blacking out, page by page. */
  redactMarks(): { page: number; areas: Rect[] }[] {
    return [...this.marked.entries()].filter(([, areas]) => areas.length > 0).map(([page, areas]) => ({ page, areas: [...areas] }));
  }

  /** Takes all the marks for blacking out off the pages. */
  clearRedactMarks(): void {
    this.marked.clear();
    for (const view of this.pages.values()) this.drawRedactMarks(view);
    this.callbacks.onRedactMarks?.(0);
  }

  private redactCount(): number {
    let count = 0;
    for (const areas of this.marked.values()) count += areas.length;
    return count;
  }

  private drawRedactMarks(view: PageView): void {
    const size = this.doc.pages[view.index]!;
    const place = (el: HTMLElement, r: Rect) => {
      el.style.left = `${(r.x / size.w) * 100}%`;
      el.style.top = `${(r.y / size.h) * 100}%`;
      el.style.width = `${(r.w / size.w) * 100}%`;
      el.style.height = `${(r.h / size.h) * 100}%`;
    };
    const marks = (this.marked.get(view.index) ?? []).map((area, at) => {
      const el = document.createElement("div");
      el.className = "redact-mark";
      place(el, area);
      const remove = document.createElement("button");
      remove.className = "redact-remove";
      remove.title = "Take this mark away";
      remove.textContent = "\u00d7";
      remove.dataset.mark = String(at);
      el.appendChild(remove);
      return el;
    });
    const g = this.gesture;
    if (g?.type === "redact" && g.page === view.index && g.points.length === 4) {
      const el = document.createElement("div");
      el.className = "redact-mark drafting";
      place(el, rectOfCorners(g.points));
      marks.push(el);
    }
    view.redact.replaceChildren(...marks);
  }

  /** Forgets what was read from the pages: their words have changed (a scan was read). */
  textChanged(): void {
    this.text.clear();
    this.textReady.clear();
    this.editLines.clear();
    for (const view of this.pages.values()) {
      void this.loadText(view.index).then(() => {
        if (this.pages.get(view.index) === view) this.drawOverlay(view);
      });
      if (this.tool === "edit") this.loadEditLines(view);
    }
  }

  /** Redraws a page whose contents changed (an annotation was added or removed). */
  refreshPage(page: number): void {
    this.previews.invalidate(page);
    const view = this.pages.get(page);
    if (!view) return;
    if (view.layer) {
      const hasPixels = [...view.layer.tiles.values()].some((t) => t.loaded);
      if (hasPixels && !view.stale) {
        this.cancelPending(view.layer);
        view.stale = view.layer;
        view.stale.el.classList.add("stale");
      } else {
        this.dropLayer(view.layer);
      }
      view.layer = null;
    }
    void this.previews.get(page, false).then((image) => {
      if (this.pages.get(page) !== view) return;
      view.preview.width = image.width;
      view.preview.height = image.height;
      view.preview.getContext("2d")!.drawImage(image, 0, 0);
    });
    if (!view.stale) this.clearPending(view);
    // The selected annotation may have moved or gone.
    if (this.selectedId && !this.store?.find(this.selectedId)) this.selectAnnotation(null);
    this.drawMarks(view);
    this.placeAnchor();
    this.schedule();
  }

  // ---- layout and scrolling -----------------------------------------------------

  private viewportWidth(): number {
    return this.root.clientWidth;
  }

  private box(index: number): PageBox {
    return this.layout.pageBox(index, this.zoom, this.viewportWidth());
  }

  private currentPage(): number {
    return this.layout.currentPage(this.root.scrollTop, this.root.clientHeight, this.zoom, this.viewportWidth());
  }

  private applyFit(): void {
    const width = this.viewportWidth();
    const height = this.root.clientHeight;
    if (width === 0 || height === 0) return;
    if (this.fit === "width") {
      this.zoom = this.layout.fitWidthZoom(width);
    } else if (this.fit === "page") {
      this.zoom = this.layout.fitPageZoom(this.currentPageSafe(), width, height);
    }
  }

  private currentPageSafe(): number {
    return this.content.style.height ? this.currentPage() : (this.options.page ?? 0);
  }

  private relayout(): void {
    const width = this.layout.contentWidth(this.zoom, this.viewportWidth());
    this.content.style.width = `${width}px`;
    this.content.style.height = `${this.layout.contentHeight(this.zoom)}px`;
    for (const view of this.pages.values()) this.placePage(view);
    this.schedule();
  }

  private changeZoom(zoom: number, anchor?: { clientX: number; clientY: number }): void {
    if (zoom === this.zoom) {
      this.report();
      return;
    }
    const rect = this.root.getBoundingClientRect();
    const ax = anchor ? anchor.clientX - rect.left : this.root.clientWidth / 2;
    const ay = anchor ? anchor.clientY - rect.top : this.root.clientHeight / 2;

    // Remember which point of which page sits under the anchor...
    const page = this.layout.pageAt(this.root.scrollTop + ay, this.zoom);
    const before = this.box(page);
    const fx = (this.root.scrollLeft + ax - before.left) / before.width;
    const fy = (this.root.scrollTop + ay - before.top) / before.height;

    this.zoom = zoom;
    this.relayout();

    // ...and put the same point back under it.
    const after = this.box(page);
    this.root.scrollLeft = Math.max(0, after.left + fx * after.width - ax);
    this.root.scrollTop = Math.max(0, after.top + fy * after.height - ay);
    this.markZoomChanged();
    this.report();
  }

  private markZoomChanged(): void {
    this.holdTilesUntil = performance.now() + ZOOM_SETTLE_MS;
    clearTimeout(this.settleTimer);
    this.settleTimer = window.setTimeout(() => this.schedule(), ZOOM_SETTLE_MS + 5);
  }

  private onResize(): void {
    if (this.destroyed || this.suspended) return;
    if (this.root.clientWidth === 0 || this.root.clientHeight === 0) return;
    const position = this.getPosition();
    const before = this.zoom;
    this.applyFit();
    this.relayout();
    if (before !== this.zoom) {
      this.markZoomChanged();
      this.goToRaw(position.page, position.offset);
    }
    this.report();
  }

  private goToRaw(page: number, offsetPt: number): void {
    const box = this.box(page);
    this.root.scrollTop = Math.max(0, box.top + offsetPt * Layout.scale(this.zoom));
  }

  private watchPixelRatio(): void {
    this.dprQuery?.removeEventListener("change", this.onPixelRatioChange);
    this.dprQuery = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    this.dprQuery.addEventListener("change", this.onPixelRatioChange);
  }

  private readonly onPixelRatioChange = (): void => {
    this.watchPixelRatio();
    this.relayout();
  };

  private readonly onScroll = (): void => {
    this.schedule();
  };

  private lastClick = { time: 0, x: 0, y: 0 };
  private clickCount = 0;

  /** How many presses in a row this one makes at the same spot: 2 for a double-click.
   *  Counted here because not every system fills in the count for a press, and a
   *  double tap on a trackpad lands a few pixels apart. */
  private countClick(event: Press): number {
    const now = performance.now();
    const last = this.lastClick;
    const near = Math.hypot(event.clientX - last.x, event.clientY - last.y) < 12;
    this.clickCount = now - last.time < 500 && near ? this.clickCount + 1 : 1;
    this.lastClick = { time: now, x: event.clientX, y: event.clientY };
    // Where the system does count presses, its count wins.
    if (event.detail > 0) this.clickCount = event.detail;
    return this.clickCount;
  }

  private readonly onWheel = (event: WheelEvent): void => {
    if (!event.ctrlKey && !event.metaKey) return;
    event.preventDefault();
    // A pinch on a trackpad arrives as a stream of small, fractional steps and should
    // follow the fingers; a mouse wheel turns in big notches.
    const pinch = event.deltaMode === 0 && (!Number.isInteger(event.deltaY) || Math.abs(event.deltaY) < 40);
    const delta = Math.max(-200, Math.min(200, event.deltaY));
    this.setZoom(this.zoom * Math.exp(-delta * (pinch ? 0.01 : 0.002)), event);
  };

  private schedule(): void {
    if (this.frame || this.destroyed) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.update();
    });
  }

  private report(): void {
    const state = this.getState();
    const last = this.lastReported;
    if (last && last.page === state.page && last.zoom === state.zoom && last.fit === state.fit) return;
    this.lastReported = state;
    this.callbacks.onViewChange(state);
  }

  // ---- mounting pages -----------------------------------------------------------

  private update(): void {
    if (this.destroyed || this.suspended) return;
    const height = this.root.clientHeight;
    if (height === 0 || this.root.clientWidth === 0) return;

    const [first, last] = this.layout.visibleRange(this.root.scrollTop, height, this.zoom);
    const from = Math.max(0, first - MOUNT_MARGIN);
    const to = Math.min(this.layout.pageCount - 1, last + MOUNT_MARGIN);

    for (const index of [...this.pages.keys()]) {
      if (index < from || index > to) this.unmountPage(index);
    }
    for (let index = from; index <= to; index++) {
      if (!this.pages.has(index)) this.mountPage(index);
    }
    this.pumpTiles();
    this.report();
  }

  private mountPage(index: number): void {
    const el = document.createElement("div");
    el.className = "page";
    el.dataset.page = String(index);

    const preview = document.createElement("canvas");
    preview.className = "page-preview";
    const overlay = document.createElement("div");
    overlay.className = "page-overlay";
    const links = document.createElement("div");
    links.className = "page-links";
    const marks = document.createElementNS(SVG_NS, "svg");
    marks.setAttribute("class", "page-marks");
    const size = this.doc.pages[index]!;
    marks.setAttribute("viewBox", `0 0 ${size.w} ${size.h}`);
    marks.setAttribute("preserveAspectRatio", "none");
    const fields = document.createElement("div");
    fields.className = "page-fields";
    const edit = document.createElement("div");
    edit.className = "page-edit";
    const redact = document.createElement("div");
    redact.className = "page-redact";
    el.append(preview, overlay, marks, links, fields, edit, redact);

    const view: PageView = { index, el, preview, layer: null, stale: null, overlay, marks, pending: [], links, linksLoaded: false, fields, edit, redact };
    this.pages.set(index, view);
    this.placePage(view);
    this.content.appendChild(el);

    void this.previews.get(index, false).then((image) => {
      if (this.pages.get(index) !== view) return;
      preview.width = image.width;
      preview.height = image.height;
      preview.getContext("2d")!.drawImage(image, 0, 0);
      preview.classList.add("ready");
    });
    void this.loadText(index).then(() => {
      if (this.pages.get(index) === view) this.drawOverlay(view);
    });
    void this.loadLinks(index).then((links) => {
      if (this.pages.get(index) === view) this.drawLinks(view, links);
    });
    this.drawOverlay(view);
    if (this.doc.hasForm) {
      void this.backend
        .formFields(this.doc.id, index)
        .then((found) => {
          if (this.pages.get(index) === view) this.drawFields(view, found);
        })
        .catch(() => undefined);
    }
    if (this.tool === "edit") this.loadEditLines(view);
    this.drawRedactMarks(view);
    if (this.store) {
      void this.store
        .load(index)
        .then(() => {
          if (this.pages.get(index) === view) this.drawMarks(view);
        })
        .catch(() => undefined);
    }
  }

  private unmountPage(index: number): void {
    const view = this.pages.get(index);
    if (!view) return;
    this.dropLayer(view.layer);
    this.dropLayer(view.stale);
    view.preview.width = 0;
    view.el.remove();
    this.pages.delete(index);
  }

  private placePage(view: PageView): void {
    const box = this.box(view.index);
    const style = view.el.style;
    style.left = `${box.left}px`;
    style.top = `${box.top}px`;
    style.width = `${box.width}px`;
    style.height = `${box.height}px`;
    // Inside the form layer one "em" is one point, so typed text grows with the zoom.
    view.fields.style.fontSize = `${Layout.scale(this.zoom)}px`;

    const scale = this.deviceScale();
    if (view.layer && view.layer.scale !== scale) {
      // Keep what is already drawn, stretched, until sharp tiles replace it.
      const hasPixels = [...view.layer.tiles.values()].some((t) => t.loaded);
      if (hasPixels && !view.stale) {
        this.cancelPending(view.layer);
        view.stale = view.layer;
        view.stale.el.classList.add("stale");
      } else {
        this.dropLayer(view.layer);
      }
      view.layer = null;
    }
    if (view.stale) {
      view.stale.el.style.transform = `scale(${box.width / view.stale.cssWidth})`;
    }
    this.drawOverlay(view);
    if (this.selectedId) this.placeAnchor();
    if (this.editor?.page === view.index) this.placeEditor();
    if (this.lineEditor?.page === view.index) this.placeLineEditor();
    if (view.linksLoaded) {
      void this.loadLinks(view.index).then((links) => {
        if (this.pages.get(view.index) === view) this.drawLinks(view, links);
      });
    }
  }

  // ---- tiles --------------------------------------------------------------------

  /** Device pixels per point at the current zoom. */
  private deviceScale(): number {
    return Layout.scale(this.zoom) * window.devicePixelRatio;
  }

  private ensureLayer(view: PageView): TileLayer {
    if (view.layer) return view.layer;
    const size = this.doc.pages[view.index]!;
    const scale = this.deviceScale();
    const el = document.createElement("div");
    el.className = "page-tiles";
    view.el.insertBefore(el, view.overlay);
    view.layer = {
      el,
      scale,
      cssWidth: this.box(view.index).width,
      pageW: Math.max(1, Math.round(size.w * scale)),
      pageH: Math.max(1, Math.round(size.h * scale)),
      tiles: new Map(),
    };
    return view.layer;
  }

  private dropLayer(layer: TileLayer | null): void {
    if (!layer) return;
    this.cancelPending(layer);
    for (const tile of layer.tiles.values()) tile.canvas.width = 0;
    layer.tiles.clear();
    layer.el.remove();
  }

  private cancelPending(layer: TileLayer): void {
    const tickets: number[] = [];
    for (const [key, tile] of layer.tiles) {
      if (!tile.loaded) {
        if (tile.ticket !== null) tickets.push(tile.ticket);
        tile.canvas.remove();
        layer.tiles.delete(key);
        tile.release?.();
      }
    }
    this.backend.cancel(tickets);
  }

  /** Works out which tiles are wanted and starts as many renders as allowed. */
  private pumpTiles(): void {
    const wait = this.holdTilesUntil - performance.now();
    if (wait > 0) {
      // Come back when the pause is over, whatever else happens in between.
      clearTimeout(this.holdTimer);
      this.holdTimer = window.setTimeout(() => this.schedule(), wait + 5);
      return;
    }
    const dpr = window.devicePixelRatio;
    const viewTop = this.root.scrollTop;
    const viewLeft = this.root.scrollLeft;
    const viewH = this.root.clientHeight;
    const viewW = this.root.clientWidth;
    // Draw a little beyond the viewport so short scrolls reveal finished pixels.
    const marginY = Math.min(600, viewH / 2);

    const wanted: { view: PageView; layer: TileLayer; spec: TileSpec; distance: number }[] = [];
    const centre = viewTop + viewH / 2;

    for (const view of this.pages.values()) {
      const box = this.box(view.index);
      const visible = {
        left: (viewLeft - box.left) * dpr,
        right: (viewLeft + viewW - box.left) * dpr,
        top: (viewTop - marginY - box.top) * dpr,
        bottom: (viewTop + viewH + marginY - box.top) * dpr,
      };
      const size = this.doc.pages[view.index]!;
      const scale = this.deviceScale();
      const pageW = Math.max(1, Math.round(size.w * scale));
      const pageH = Math.max(1, Math.round(size.h * scale));
      const specs = tilesFor(pageW, pageH, visible);
      if (specs.length === 0) {
        // Out of sight: the stretched old tiles are not worth keeping; the preview shows instead.
        if (view.stale) {
          this.dropLayer(view.stale);
          view.stale = null;
          this.clearPending(view);
        }
        continue;
      }

      const layer = this.ensureLayer(view);
      const keep = new Set(specs.map(tileKey));

      // Forget tiles that are far out of view on very tall or zoomed pages.
      const tickets: number[] = [];
      for (const [key, tile] of layer.tiles) {
        if (keep.has(key)) continue;
        const far =
          tile.spec.y + tile.spec.h < visible.top - 2 * viewH * dpr ||
          tile.spec.y > visible.bottom + 2 * viewH * dpr ||
          tile.spec.x + tile.spec.w < visible.left - 2 * viewW * dpr ||
          tile.spec.x > visible.right + 2 * viewW * dpr;
        if (!tile.loaded || far) {
          if (tile.ticket !== null) tickets.push(tile.ticket);
          tile.canvas.width = 0;
          tile.canvas.remove();
          layer.tiles.delete(key);
          tile.release?.();
        }
      }
      this.backend.cancel(tickets);

      for (const spec of specs) {
        if (layer.tiles.has(tileKey(spec))) continue;
        const tileCentre = box.top + (spec.y + spec.h / 2) / dpr;
        wanted.push({ view, layer, spec, distance: Math.abs(tileCentre - centre) });
      }
      this.retireStale(view);
    }

    wanted.sort((a, b) => a.distance - b.distance);
    for (const item of wanted) {
      if (this.inFlight >= MAX_IN_FLIGHT) break;
      this.startTile(item.view, item.layer, item.spec);
    }
  }

  private startTile(view: PageView, layer: TileLayer, spec: TileSpec): void {
    const dpr = window.devicePixelRatio;
    const canvas = document.createElement("canvas");
    canvas.className = "tile";
    canvas.width = spec.w;
    canvas.height = spec.h;
    canvas.style.left = `${spec.x / dpr}px`;
    canvas.style.top = `${spec.y / dpr}px`;
    canvas.style.width = `${spec.w / dpr}px`;
    canvas.style.height = `${spec.h / dpr}px`;

    const ticket = newTicket();
    const tile: Tile = { spec, canvas, loaded: false, ticket };
    const key = tileKey(spec);
    layer.tiles.set(key, tile);
    this.inFlight++;

    // A request that never comes back must not hold one of the few drawing slots for good.
    let settled = false;
    const settle = (): void => {
      if (settled) return;
      settled = true;
      clearTimeout(watchdog);
      this.inFlight--;
      // On the next frame: this can be called while the tiles are being worked out.
      if (!this.destroyed && !this.suspended) this.schedule();
    };
    tile.release = settle;
    const fail = (why: string): void => {
      if (layer.tiles.get(key) === tile) {
        layer.tiles.delete(key);
        this.tileTrouble(view.index, spec, layer.scale, why);
      }
      canvas.width = 0;
    };
    const watchdog = window.setTimeout(() => {
      this.backend.cancel([ticket]);
      fail(`no answer after ${TILE_PATIENCE_MS / 1000} s`);
      settle();
    }, TILE_PATIENCE_MS);

    this.backend
      .renderTile({ doc: this.doc.id, page: view.index, scale: layer.scale, x: spec.x, y: spec.y, w: spec.w, h: spec.h }, false, ticket)
      .then((buffer) => {
        if (settled || layer.tiles.get(key) !== tile) return; // no longer wanted
        const pixels = new Uint8ClampedArray(buffer);
        if (pixels.length !== spec.w * spec.h * 4) {
          fail(`got ${pixels.length} bytes for a ${spec.w} x ${spec.h} tile`);
          return;
        }
        canvas.getContext("2d")!.putImageData(new ImageData(pixels, spec.w, spec.h), 0, 0);
        tile.loaded = true;
        tile.ticket = null;
        layer.el.appendChild(canvas);
        this.tileFailures = 0;
        this.retireStale(view);
      })
      .catch((error: unknown) => {
        const kind = (error as { kind?: string } | null)?.kind;
        // Scrolled away or zoomed before it was drawn: not a fault.
        if (kind === "cancelled" || layer.tiles.get(key) !== tile) {
          if (layer.tiles.get(key) === tile) layer.tiles.delete(key);
          return;
        }
        fail(describeError(error));
      })
      .finally(settle);
  }

  /** Looks for pages on screen that have stayed blurry, asks for them again and, the
   *  first time, writes what it saw to the diagnostics file. */
  private checkSharp(): void {
    if (this.destroyed || this.suspended || this.root.clientWidth === 0) return;
    let waiting = 0;
    const pages: string[] = [];
    for (const view of this.pages.values()) {
      const tiles = view.layer ? [...view.layer.tiles.values()] : [];
      const loaded = tiles.filter((t) => t.loaded).length;
      if (view.stale || tiles.length > loaded) waiting++;
      pages.push(`${view.index + 1}:${view.layer ? `${loaded}/${tiles.length}` : "none"}${view.stale ? "+old" : ""}`);
    }
    const blank = [...this.pages.values()].every((view) => !view.layer || view.layer.tiles.size === 0);
    const now = performance.now();
    if (waiting === 0 && !(blank && this.pages.size > 0)) {
      this.sharpAt = now;
      return;
    }
    if (now - this.sharpAt > 4000 && !this.blurNoted) {
      this.blurNoted = true;
      this.backend.note(
        `blurry for ${Math.round((now - this.sharpAt) / 1000)} s: in flight ${this.inFlight}, pause ${Math.round(this.holdTilesUntil - now)} ms, failures ${this.tileFailures}, ` +
          `zoom ${this.zoom.toFixed(3)}, fit ${this.fit}, screen scale ${window.devicePixelRatio}, view ${this.root.clientWidth} x ${this.root.clientHeight}, ` +
          `scroll ${Math.round(this.root.scrollLeft)},${Math.round(this.root.scrollTop)}, pages ${pages.join(" ")}, file ${this.doc.path}`,
      );
    }
    if (this.inFlight === 0) this.schedule();
  }

  /** A sharp piece of a page could not be drawn. Says so in the diagnostics file and
   *  tries again after a pause that grows, so a lasting fault cannot spin the processor. */
  private tileTrouble(page: number, spec: TileSpec, scale: number, why: string): void {
    this.tileFailures++;
    if (this.tileFailures <= 5 || this.tileFailures % 50 === 0) {
      this.backend.note(
        `tile failed (${this.tileFailures}): ${why}; page ${page + 1}, x ${spec.x}, y ${spec.y}, ${spec.w} x ${spec.h}, scale ${scale.toFixed(3)}, ` +
          `zoom ${this.zoom.toFixed(3)}, screen scale ${window.devicePixelRatio}, file ${this.doc.path}`,
      );
    }
    this.holdTilesUntil = Math.max(this.holdTilesUntil, performance.now() + Math.min(5000, 150 * this.tileFailures));
    window.setTimeout(() => this.schedule(), Math.min(5000, 150 * this.tileFailures) + 10);
  }

  /** Removes the stretched old tiles once sharp ones cover what is on screen. */
  private retireStale(view: PageView): void {
    if (!view.stale || !view.layer) return;
    const dpr = window.devicePixelRatio;
    const box = this.box(view.index);
    const visible = {
      left: (this.root.scrollLeft - box.left) * dpr,
      right: (this.root.scrollLeft + this.root.clientWidth - box.left) * dpr,
      top: (this.root.scrollTop - box.top) * dpr,
      bottom: (this.root.scrollTop + this.root.clientHeight - box.top) * dpr,
    };
    const needed = tilesFor(view.layer.pageW, view.layer.pageH, visible);
    if (needed.every((spec) => view.layer!.tiles.get(tileKey(spec))?.loaded)) {
      this.dropLayer(view.stale);
      view.stale = null;
      this.clearPending(view);
    }
  }

  // ---- text, selection and links ------------------------------------------------

  private loadText(page: number): Promise<TextPage> {
    let pending = this.text.get(page);
    if (!pending) {
      pending = this.backend.pageText(this.doc.id, page).then((raw) => {
        const prepared = prepareText(raw);
        this.textReady.set(page, prepared);
        // Keep the synchronous map in step with the LRU.
        if (this.textReady.size > 60) {
          for (const key of this.textReady.keys()) {
            if (!this.text.has(key)) this.textReady.delete(key);
          }
        }
        return prepared;
      });
      pending.catch(() => this.text.delete(page));
      this.text.set(page, pending);
    }
    return pending;
  }

  private loadLinks(page: number): Promise<LinkInfo[]> {
    let pending = this.linkCache.get(page);
    if (!pending) {
      pending = this.backend.pageLinks(this.doc.id, page);
      pending.catch(() => this.linkCache.delete(page));
      this.linkCache.set(page, pending);
    }
    return pending;
  }

  private drawLinks(view: PageView, links: LinkInfo[]): void {
    view.linksLoaded = true;
    const s = Layout.scale(this.zoom);
    view.links.replaceChildren(
      ...links.map((link) => {
        const el = document.createElement("a");
        el.className = "link";
        positionRect(el, link.rect, s);
        el.title = link.uri ?? (link.page !== null ? `Go to page ${link.page + 1}` : "");
        el.addEventListener("click", (event) => {
          event.preventDefault();
          void this.followLink(link);
        });
        // Let a drag that starts on a link still select text.
        el.addEventListener("pointerdown", (event) => event.stopPropagation());
        return el;
      }),
    );
  }

  /** Follows a link or bookmark target. */
  async followLink(target: { page: number | null; y: number | null; uri: string | null }): Promise<void> {
    if (target.page !== null) {
      let offset = 0;
      if (target.y !== null) {
        try {
          offset = Math.max(0, await this.backend.viewY(this.doc.id, target.page, target.y));
        } catch {
          offset = 0;
        }
      }
      this.goToPage(target.page, offset);
    } else if (target.uri) {
      this.callbacks.onOpenUrl(target.uri);
    }
  }

  /** Converts a pointer position to a page and a point on it, in points. */
  private locate(clientX: number, clientY: number): { page: number; x: number; y: number } {
    const rect = this.root.getBoundingClientRect();
    const cx = clientX - rect.left + this.root.scrollLeft;
    const cy = clientY - rect.top + this.root.scrollTop;
    const page = this.layout.pageAt(cy, this.zoom);
    const box = this.box(page);
    const s = Layout.scale(this.zoom);
    return { page, x: (cx - box.left) / s, y: (cy - box.top) / s };
  }

  private pointAt(clientX: number, clientY: number): TextPoint | null {
    const where = this.locate(clientX, clientY);
    const text = this.textReady.get(where.page);
    if (!text) {
      void this.loadText(where.page);
      return null;
    }
    return { page: where.page, index: caretAt(text, where.x, where.y) };
  }

  private readonly onPointerDown = (event: PointerEvent): void => {
    if (event.pointerType === "pen") this.penSeen = true;
    if (event.pointerType === "touch") this.touchDown(event);
    else this.press(event);
  };

  /** A press with the mouse or pen, or with a finger that is standing in for one. */
  private press(event: Press): void {
    if (event.button !== 0) return;
    // Clicks on the scrollbars land on the scroller itself; leave those alone.
    if (event.target === this.root) return;
    if ((event.target as Element).closest?.(".annot-anchor, .text-editor, .line-editor")) return;
    const clicks = this.countClick(event);
    if (this.beginAnnotationGesture(event)) return;
    const point = this.pointAt(event.clientX, event.clientY);
    if (!point) {
      this.clearSelection();
      return;
    }
    const text = this.textReady.get(point.page)!;

    if (event.shiftKey && this.selection) {
      this.selection = { anchor: this.selection.anchor, focus: point };
      this.dragging = { mode: "char", origin: [this.selection.anchor, this.selection.anchor] };
    } else if (clicks >= 3) {
      const [a, b] = lineAt(text, point.index);
      const origin: [TextPoint, TextPoint] = [{ page: point.page, index: a }, { page: point.page, index: b }];
      this.selection = { anchor: origin[0], focus: origin[1] };
      this.dragging = { mode: "line", origin };
    } else if (clicks === 2) {
      const [a, b] = wordAt(text, point.index);
      const origin: [TextPoint, TextPoint] = [{ page: point.page, index: a }, { page: point.page, index: b }];
      this.selection = { anchor: origin[0], focus: origin[1] };
      this.dragging = { mode: "word", origin };
    } else {
      this.selection = { anchor: point, focus: point };
      this.dragging = { mode: "char", origin: [point, point] };
    }
    this.capture(event.pointerId);
    this.lastPointer = { x: event.clientX, y: event.clientY };
    this.autoScrollTimer = window.setInterval(this.autoScroll, 40);
    this.selectionChanged();
  }

  private capture(pointerId: number): void {
    try {
      this.root.setPointerCapture(pointerId);
    } catch {
      // The pointer is already gone; the gesture simply ends when it is released.
    }
  }

  private readonly onPointerMove = (event: PointerEvent): void => {
    if (event.pointerType === "touch") this.touchMove(event);
    else this.moved(event);
  };

  private moved(event: Press): void {
    if (this.gesture) {
      this.continueAnnotationGesture(event);
      return;
    }
    if (!this.dragging) {
      // Show a text cursor over text.
      const where = this.locate(event.clientX, event.clientY);
      const text = this.textReady.get(where.page);
      const over = text !== undefined && isOverText(text, where.x, where.y);
      this.root.classList.toggle("over-text", over);
      return;
    }
    this.lastPointer = { x: event.clientX, y: event.clientY };
    this.extendSelection();
  }

  private extendSelection(): void {
    if (!this.dragging || !this.selection || !this.lastPointer) return;
    const point = this.pointAt(this.lastPointer.x, this.lastPointer.y);
    if (!point) return;
    const { mode, origin } = this.dragging;
    if (mode === "char") {
      this.selection = { anchor: this.selection.anchor, focus: point };
    } else {
      // Grow by whole words or lines, keeping the one first clicked selected.
      const text = this.textReady.get(point.page)!;
      const [a, b] = mode === "word" ? wordAt(text, point.index) : lineAt(text, point.index);
      if (comparePoints(point, origin[0]) < 0) {
        this.selection = { anchor: origin[1], focus: { page: point.page, index: a } };
      } else {
        this.selection = { anchor: origin[0], focus: { page: point.page, index: b } };
      }
    }
    this.selectionChanged();
  }

  private readonly autoScroll = (): void => {
    if (!this.dragging || !this.lastPointer) return;
    const rect = this.root.getBoundingClientRect();
    const edge = 28;
    let dy = 0;
    if (this.lastPointer.y < rect.top + edge) dy = -Math.min(40, (rect.top + edge - this.lastPointer.y) / 2 + 4);
    else if (this.lastPointer.y > rect.bottom - edge) dy = Math.min(40, (this.lastPointer.y - rect.bottom + edge) / 2 + 4);
    if (dy !== 0) {
      this.root.scrollTop += dy;
      this.extendSelection();
    }
  };

  private readonly onPointerUp = (event: PointerEvent): void => {
    if (event.pointerType === "touch") this.touchUp(event);
    else this.release(event);
  };

  private release(event: Press): void {
    if (this.gesture) {
      if (this.root.hasPointerCapture(event.pointerId)) this.root.releasePointerCapture(event.pointerId);
      this.finishAnnotationGesture(event.type === "pointercancel");
      return;
    }
    if (!this.dragging) return;
    this.dragging = null;
    clearInterval(this.autoScrollTimer);
    if (this.root.hasPointerCapture(event.pointerId)) this.root.releasePointerCapture(event.pointerId);
    this.selectionChanged();

    if (MARKUP_TOOLS.includes(this.tool)) {
      if (this.hasSelection()) void this.markSelection(this.tool as MarkupTool).catch((e) => this.callbacks.onError?.(e));
    } else if (!this.hasSelection()) {
      // A plain click: pick the annotation under it, or let go of the current one.
      this.selectAnnotation(this.pressedId);
    }
    this.pressedId = null;
  }

  // ---- forms --------------------------------------------------------------------
  //
  // The page picture already shows each form control with its answer. On top of each
  // sits an invisible HTML control of the same size; it shows itself while being typed
  // in, hands the answer to the engine, and the page is drawn again with it.

  private formWork: Promise<void> = Promise.resolve();

  /** Finishes any answer still being typed, and waits for the engine to have them all. */
  async flushForms(): Promise<void> {
    const active = document.activeElement;
    if (active instanceof HTMLElement && active.closest(".page-fields") && this.root.contains(active)) active.blur();
    this.closeLineEditor(true);
    await this.formWork;
    await this.editWork;
  }

  private drawFields(view: PageView, fields: FormField[]): void {
    const size = this.doc.pages[view.index]!;
    const made: HTMLElement[] = [];
    for (const field of fields) {
      if (field.readOnly || field.kind === "button" || field.kind === "signature") continue;
      const el = this.makeField(view, field);
      el.classList.add("field", `field-${field.kind}`);
      el.dataset.index = String(field.index);
      el.dataset.name = field.name;
      el.title = field.label || field.name;
      el.setAttribute("aria-label", field.label || field.name);
      el.style.left = `${(field.rect.x / size.w) * 100}%`;
      el.style.top = `${(field.rect.y / size.h) * 100}%`;
      el.style.width = `${(field.rect.w / size.w) * 100}%`;
      el.style.height = `${(field.rect.h / size.h) * 100}%`;
      // Presses here belong to the control, not to text selection or the annotation tools.
      el.addEventListener("pointerdown", (event) => event.stopPropagation());
      made.push(el);
    }
    view.fields.replaceChildren(...made);
  }

  private makeField(view: PageView, field: FormField): HTMLElement {
    const send = (change: FieldChange) => this.setField(view, field.index, change);
    if (field.kind === "text" || (field.kind === "dropdown" && field.editable && field.options.length === 0)) {
      const el = field.multiline ? document.createElement("textarea") : document.createElement("input");
      if (el instanceof HTMLInputElement) el.type = field.password ? "password" : "text";
      el.value = field.value;
      el.spellcheck = false;
      el.autocomplete = "off";
      // A size that suits the box: most forms leave it to the viewer.
      el.style.fontSize = `${field.multiline ? 10 : Math.max(6, Math.min(12, field.rect.h * 0.62))}em`;
      let sent = field.value;
      el.addEventListener("change", () => {
        if (el.value === sent) return;
        sent = el.value;
        send({ type: "text", value: el.value });
      });
      el.addEventListener("keydown", (event) => {
        const key = (event as KeyboardEvent).key;
        if (key === "Escape") {
          el.value = sent;
          el.blur();
          this.focus();
        } else if (key === "Enter" && !field.multiline) {
          el.blur();
          this.focus();
        }
      });
      return el;
    }
    if (field.kind === "checkbox" || field.kind === "radio") {
      const el = document.createElement("button");
      el.type = "button";
      el.setAttribute("role", field.kind);
      el.setAttribute("aria-checked", String(field.checked));
      el.addEventListener("click", () => {
        const on = el.getAttribute("aria-checked") === "true";
        if (field.kind === "radio" && on) return;
        el.setAttribute("aria-checked", String(!on));
        send({ type: "checked", value: !on });
      });
      return el;
    }
    const el = document.createElement("select");
    el.multiple = field.kind === "list" && field.multiSelect;
    if (field.kind === "list") el.size = Math.max(2, field.options.length);
    field.options.forEach((option, i) => {
      const item = document.createElement("option");
      item.value = String(i);
      item.textContent = option.label;
      item.selected = option.selected;
      el.appendChild(item);
    });
    if (!el.multiple && !field.options.some((o) => o.selected)) el.selectedIndex = -1;
    el.style.fontSize = `${field.kind === "list" ? 10 : Math.max(6, Math.min(12, field.rect.h * 0.62))}em`;
    el.addEventListener("change", () => {
      const picks = [...el.selectedOptions].map((o) => Number(o.value));
      if (picks.length > 0 || el.multiple) send({ type: "select", value: picks });
    });
    return el;
  }

  private setField(view: PageView, index: number, change: FieldChange): void {
    const page = view.index;
    this.formWork = this.formWork.then(async () => {
      try {
        const fields = await this.backend.setFormField(this.doc.id, page, index, change);
        this.store?.markChanged();
        this.refreshPage(page);
        if (this.pages.get(page) === view) this.syncFields(view, fields);
      } catch (e) {
        this.callbacks.onError?.(e);
      }
    });
  }

  /** Brings the controls in line with the engine without disturbing the one in use. */
  private syncFields(view: PageView, fields: FormField[]): void {
    for (const field of fields) {
      const el = view.fields.querySelector<HTMLElement>(`[data-index="${field.index}"]`);
      if (!el || el === document.activeElement) continue;
      if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) el.value = field.value;
      else if (el instanceof HTMLSelectElement) field.options.forEach((o, i) => (el.options[i]!.selected = o.selected));
      else el.setAttribute("aria-checked", String(field.checked));
    }
  }

  // ---- touch --------------------------------------------------------------------
  //
  // One finger moves the page and two fingers zoom, as on a phone. A tap acts like a
  // click and a double tap picks a word. With a drawing or markup tool chosen a finger
  // works the tool, until a pen is used: from then on only the pen does, so the hand
  // holding it can rest on the screen.

  private touchDown(event: PointerEvent): void {
    this.stopGlide();
    if (event.target === this.root) return;
    if ((event.target as Element).closest?.(".annot-anchor, .text-editor")) return;
    this.fingers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    this.capture(event.pointerId);

    if (this.fingers.size >= 2) {
      // A second finger turns whatever was going on into a pinch.
      if (this.touch?.mode === "tool") this.abandonPress();
      const [a, b] = [...this.fingers.values()];
      this.touch = { mode: "pinch", spread: Math.max(1, spreadOf(a!, b!)), zoom: this.zoom, middle: middleOf(a!, b!) };
      return;
    }
    const start = { x: event.clientX, y: event.clientY, time: event.timeStamp };
    // Editing text works by taps, so a finger stays free to move the page.
    if (this.tool !== "select" && this.tool !== "edit" && !this.penSeen) {
      this.touch = { mode: "tool" };
      this.press(event);
    } else {
      this.touch = { mode: "wait", start, target: event.target };
      // Have the page's words ready in case this turns out to be a double tap on one.
      this.pointAt(event.clientX, event.clientY);
    }
  }

  private touchMove(event: PointerEvent): void {
    const finger = this.fingers.get(event.pointerId);
    const state = this.touch;
    if (!finger || !state) return;
    const dx = event.clientX - finger.x;
    const dy = event.clientY - finger.y;

    if (state.mode === "tool") {
      finger.x = event.clientX;
      finger.y = event.clientY;
      this.moved(event);
    } else if (state.mode === "wait") {
      if (Math.hypot(event.clientX - state.start.x, event.clientY - state.start.y) < TAP_SLOP) return;
      finger.x = event.clientX;
      finger.y = event.clientY;
      this.touch = { mode: "pan", last: event.timeStamp, vx: 0, vy: 0 };
      this.root.scrollLeft -= dx;
      this.root.scrollTop -= dy;
    } else if (state.mode === "pan") {
      finger.x = event.clientX;
      finger.y = event.clientY;
      this.root.scrollLeft -= dx;
      this.root.scrollTop -= dy;
      // Remember how fast the page is moving, so it can glide on after the finger lifts.
      const dt = Math.max(1, event.timeStamp - state.last);
      state.vx = 0.7 * (dx / dt) + 0.3 * state.vx;
      state.vy = 0.7 * (dy / dt) + 0.3 * state.vy;
      state.last = event.timeStamp;
    } else {
      finger.x = event.clientX;
      finger.y = event.clientY;
      const [a, b] = [...this.fingers.values()];
      if (!a || !b) return;
      const middle = middleOf(a, b);
      // Follow the fingers, then zoom about the point between them.
      this.root.scrollLeft -= middle.x - state.middle.x;
      this.root.scrollTop -= middle.y - state.middle.y;
      state.middle = middle;
      this.setZoom(state.zoom * (spreadOf(a, b) / state.spread), { clientX: middle.x, clientY: middle.y });
    }
  }

  private touchUp(event: PointerEvent): void {
    if (!this.fingers.delete(event.pointerId)) return;
    if (this.root.hasPointerCapture(event.pointerId)) this.root.releasePointerCapture(event.pointerId);
    const state = this.touch;
    if (!state) return;

    if (state.mode === "pinch") {
      // One finger left: it carries on moving the page.
      this.touch = this.fingers.size === 1 ? { mode: "pan", last: event.timeStamp, vx: 0, vy: 0 } : null;
      return;
    }
    this.touch = null;
    if (state.mode === "tool") {
      this.release(event);
    } else if (state.mode === "pan") {
      const still = event.timeStamp - state.last > 80;
      if (event.type !== "pointercancel" && !still) this.startGlide(state.vx, state.vy);
    } else if (event.type !== "pointercancel") {
      // A tap: the same as a click there. A second tap soon after counts as a double click.
      const again = event.timeStamp - this.lastTap.time < 400 && Math.hypot(event.clientX - this.lastTap.x, event.clientY - this.lastTap.y) < 30;
      const count = again ? this.lastTap.count + 1 : 1;
      this.lastTap = { time: event.timeStamp, x: event.clientX, y: event.clientY, count };
      const tap: Press = {
        button: 0,
        detail: count,
        shiftKey: false,
        clientX: event.clientX,
        clientY: event.clientY,
        pointerId: event.pointerId,
        target: state.target,
        type: "pointerup",
        preventDefault: () => event.preventDefault(),
      };
      this.press(tap);
      this.release(tap);
    }
  }

  /** Drops a half-made drawing or selection without keeping it. */
  private abandonPress(): void {
    if (this.gesture) this.finishAnnotationGesture(true);
    if (this.dragging) {
      this.dragging = null;
      clearInterval(this.autoScrollTimer);
      this.clearSelection();
    }
    this.pressedId = null;
  }

  private startGlide(vx: number, vy: number): void {
    if (Math.hypot(vx, vy) < 0.15) return;
    let last = performance.now();
    const step = (now: number) => {
      const dt = Math.min(50, now - last);
      last = now;
      this.root.scrollLeft -= vx * dt;
      this.root.scrollTop -= vy * dt;
      const slow = Math.pow(GLIDE_FRICTION, dt / 16);
      vx *= slow;
      vy *= slow;
      this.glide = Math.hypot(vx, vy) > 0.02 && !this.destroyed ? requestAnimationFrame(step) : 0;
    };
    this.glide = requestAnimationFrame(step);
  }

  private stopGlide(): void {
    if (this.glide) cancelAnimationFrame(this.glide);
    this.glide = 0;
  }

  // ---- annotation tools ---------------------------------------------------------

  private blankDraft(kind: AnnotationKind): AnnotationDraft {
    return {
      kind,
      quads: [],
      strokes: [],
      rect: null,
      color: this.style.color,
      fill: null,
      opacity: 1,
      width: this.style.width,
      fontSize: 12,
      contents: "",
      author: "",
    };
  }

  // ---- editing the page's own text ----------------------------------------------

  private editLines = new Map<number, TextLine[]>();
  /** Areas marked for blacking out and not yet applied, by page, in points. */
  private marked = new Map<number, Rect[]>();
  private editWork: Promise<void> = Promise.resolve();
  private fontList: Promise<string[]> | null = null;
  private lineEditor: {
    el: HTMLDivElement;
    input: HTMLInputElement;
    page: number;
    /** The stretch being changed, or null when new words are being added. */
    line: TextLine | null;
    x: number;
    baseline: number;
    /** "" keeps the text's own font. */
    font: string;
    size: number;
    bold: boolean;
    italic: boolean;
    color: string;
  } | null = null;

  private loadEditLines(view: PageView): void {
    const page = view.index;
    void this.backend
      .textLines(this.doc.id, page)
      .then((lines) => {
        this.editLines.set(page, lines);
        if (this.pages.get(page) === view && this.tool === "edit") this.drawEditLines(view, lines);
      })
      .catch((e) => this.callbacks.onError?.(e));
  }

  private drawEditLines(view: PageView, lines: TextLine[]): void {
    const size = this.doc.pages[view.index]!;
    view.edit.replaceChildren(
      ...lines.map((line) => {
        const el = document.createElement("div");
        el.className = line.editable ? "edit-line" : "edit-line locked";
        el.dataset.text = line.text;
        el.title = line.editable ? "Click to change these words" : "This text cannot be changed here";
        el.style.left = `${(line.rect.x / size.w) * 100}%`;
        el.style.top = `${(line.rect.y / size.h) * 100}%`;
        el.style.width = `${(line.rect.w / size.w) * 100}%`;
        el.style.height = `${(line.rect.h / size.h) * 100}%`;
        return el;
      }),
    );
  }

  /** Opens the words at a point for changing; on a bare spot, `add` starts new words there. */
  private editAt(page: number, x: number, y: number, add: boolean): void {
    const lines = this.editLines.get(page) ?? [];
    const hit = lines.find((l) => x >= l.rect.x - 1 && x <= l.rect.x + l.rect.w + 1 && y >= l.rect.y - 1 && y <= l.rect.y + l.rect.h + 1);
    if (hit && !hit.editable) {
      this.callbacks.onNotice?.("This text cannot be changed here.");
    } else if (hit) {
      this.openLineEditor(page, hit, hit.rect.x, hit.baseline);
    } else if (add) {
      this.openLineEditor(page, null, x, y);
    }
  }

  private openLineEditor(page: number, line: TextLine | null, x: number, baseline: number): void {
    this.closeLineEditor(true);
    const el = document.createElement("div");
    el.className = "line-editor";
    const bar = document.createElement("div");
    bar.className = "line-editor-bar";
    const font = document.createElement("select");
    font.className = "edit-font";
    font.title = "Font";
    const size = document.createElement("input");
    size.className = "edit-size";
    size.type = "number";
    size.min = "4";
    size.max = "200";
    size.step = "0.5";
    size.title = "Size";
    const toggle = (name: string, label: string, title: string) => {
      const b = document.createElement("button");
      b.type = "button";
      b.className = `edit-${name}`;
      b.textContent = label;
      b.title = title;
      return b;
    };
    const bold = toggle("bold", "B", "Bold");
    const italic = toggle("italic", "I", "Italic");
    const remove = toggle("delete", "Delete", "Delete these words");
    const input = document.createElement("input");
    input.className = "edit-input";
    input.type = "text";
    input.spellcheck = false;
    input.value = line?.text ?? "";
    bar.append(font, size, bold, italic);
    if (line) bar.append(remove);
    el.append(bar, input);

    const remembered = Number(localStorage.getItem("editSize"));
    const state = {
      el,
      input,
      page,
      line,
      x,
      baseline,
      font: line ? "" : (localStorage.getItem("editFont") ?? ""),
      size: line?.size ?? (remembered >= 4 && remembered <= 200 ? remembered : 11),
      bold: line?.bold ?? false,
      italic: line?.italic ?? false,
      color: line?.color ?? "#000000",
    };
    this.lineEditor = state;
    size.value = String(state.size);

    const option = (value: string, label: string) => {
      const o = document.createElement("option");
      o.value = value;
      o.textContent = label;
      return o;
    };
    if (line) font.append(option("", `Document font (${line.font})`));
    else if (state.font) font.append(option(state.font, state.font));
    this.fontList ??= this.backend.fontFamilies();
    void this.fontList
      .then((families) => {
        if (this.lineEditor !== state) return;
        if (!line) {
          // New words start in the font used last, or a plain everyday one.
          if (!families.includes(state.font)) state.font = ["Arial", "Segoe UI", "Liberation Sans", "DejaVu Sans"].find((f) => families.includes(f)) ?? families[0] ?? "";
          font.replaceChildren();
        }
        font.append(...families.map((f) => option(f, f)));
        font.value = state.font;
        look();
      })
      .catch(() => undefined);

    const grow = () => {
      input.style.width = "0";
      // Never narrower than the words being changed, so none of them show from behind.
      const old = line ? line.rect.w * Layout.scale(this.zoom) + 4 : 0;
      // And never past the page's edge: longer typing scrolls inside the box, and
      // the words wrap onto the next line once Enter is pressed.
      const scale = Layout.scale(this.zoom);
      const room = (this.doc.pages[page]!.w - x) * scale - 6;
      input.style.width = `${Math.max(40, Math.min(Math.max(input.scrollWidth + 14, old), room))}px`;
    };
    const look = () => {
      const family = state.font || line?.font || "sans-serif";
      input.style.fontFamily = `"${family.replace(/"/g, "")}", sans-serif`;
      input.style.fontWeight = state.bold ? "700" : "400";
      input.style.fontStyle = state.italic ? "italic" : "normal";
      input.style.color = state.color;
      bold.classList.toggle("on", state.bold);
      italic.classList.toggle("on", state.italic);
      this.placeLineEditor();
      grow();
    };
    font.addEventListener("change", () => {
      state.font = font.value;
      look();
      input.focus();
    });
    size.addEventListener("input", () => {
      const n = Number(size.value);
      if (n >= 4 && n <= 200) {
        state.size = n;
        look();
      }
    });
    bold.addEventListener("click", () => {
      state.bold = !state.bold;
      look();
      input.focus();
    });
    italic.addEventListener("click", () => {
      state.italic = !state.italic;
      look();
      input.focus();
    });
    remove.addEventListener("click", () => {
      input.value = "";
      this.closeLineEditor(true);
    });
    input.addEventListener("input", grow);
    el.addEventListener("keydown", (event) => {
      // Ctrl+S still reaches the app; everything else is typing.
      if (!((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s")) event.stopPropagation();
      if (event.key === "Escape") {
        event.preventDefault();
        this.closeLineEditor(false);
        this.focus();
      } else if (event.key === "Enter") {
        event.preventDefault();
        this.closeLineEditor(true);
        this.focus();
      }
    });
    // Moving between the box and its font controls keeps it open; leaving both finishes.
    el.addEventListener("focusout", (event) => {
      if (this.lineEditor !== state) return;
      const next = event.relatedTarget;
      if (next instanceof Node && el.contains(next)) return;
      this.closeLineEditor(true);
    });
    for (const type of ["pointerdown", "wheel", "dblclick"] as const) el.addEventListener(type, (event) => event.stopPropagation());
    this.content.appendChild(el);
    look();
    requestAnimationFrame(() => {
      if (this.lineEditor !== state) return;
      input.focus();
      input.setSelectionRange(input.value.length, input.value.length);
    });
  }

  private placeLineEditor(): void {
    const e = this.lineEditor;
    if (!e) return;
    const box = this.box(e.page);
    const s = Layout.scale(this.zoom);
    // The box sits on the text's baseline; letters rise about four fifths of their size above it.
    const height = e.size * 1.25;
    e.el.style.left = `${box.left + e.x * s}px`;
    e.el.style.top = `${box.top + (e.baseline - e.size * 0.96) * s}px`;
    e.input.style.fontSize = `${e.size * s}px`;
    e.input.style.height = `${height * s}px`;
    e.input.style.lineHeight = `${height * s}px`;
  }

  /** Brings the screen in line with a page whose own words have just changed. */
  private showTextChange(page: number, lines: TextLine[]): void {
    this.editLines.set(page, lines);
    // What was read for selecting and searching is stale.
    this.text.delete(page);
    this.textReady.delete(page);
    this.refreshPage(page);
    const view = this.pages.get(page);
    if (!view) return;
    if (this.tool === "edit") this.drawEditLines(view, lines);
    void this.loadText(page).then(() => {
      if (this.pages.get(page) === view) this.drawOverlay(view);
    });
  }

  /** Closes the box, making the change unless `keep` is false. */
  private closeLineEditor(keep: boolean): void {
    const e = this.lineEditor;
    if (!e) return;
    this.lineEditor = null;
    const text = e.input.value.trim();
    e.el.remove();
    if (!keep) return;
    const { page, line } = e;
    let work: () => Promise<TextEditResult>;
    if (line) {
      const restyle = {
        font: e.font || null,
        size: e.size !== line.size ? e.size : null,
        bold: e.bold !== line.bold ? e.bold : null,
        italic: e.italic !== line.italic ? e.italic : null,
      };
      if (text === line.text && Object.values(restyle).every((v) => v === null)) return;
      work = () => this.backend.editText(this.doc.id, page, { rect: line.rect, text, ...restyle });
    } else {
      if (text === "") return;
      localStorage.setItem("editFont", e.font);
      localStorage.setItem("editSize", String(e.size));
      work = () => this.backend.addText(this.doc.id, page, { x: e.x, y: e.baseline, text, font: e.font, size: e.size, color: e.color, bold: e.bold, italic: e.italic });
    }
    this.editWork = this.editWork.then(async () => {
      try {
        const result = await work();
        this.showTextChange(page, result.lines);
        // Undo and Redo take the edit back and make it again, in turn with everything else.
        const step = (redo: boolean) => async () => {
          const changed = await this.backend.undoText(this.doc.id, redo);
          if (changed) this.showTextChange(changed.page, changed.lines);
        };
        if (this.store) this.store.noteOutside(step(false), step(true), true);
        // The same family from this computer in place of the file's cut-down copy is no news.
        const sameFamily = line !== null && result.substituted?.toLowerCase() === line.font.toLowerCase();
        if (result.substituted && text !== "" && !sameFamily) {
          const why = line && !e.font ? "The document's own font does not have all of those letters" : "That font could not be used";
          this.callbacks.onNotice?.(`${why}, so the words were set in ${result.substituted}, the closest match on this computer.`);
        }
      } catch (error) {
        this.callbacks.onError?.(error);
      }
    });
  }

  // ---- typing text onto the page ------------------------------------------------

  /** Opens a box to type in, at a point on a page or over an existing text box. */
  private openTextEditor(page: number, x: number, y: number, existing: Annotation | null): void {
    this.closeTextEditor(true);
    const el = document.createElement("textarea");
    el.className = "text-editor";
    el.wrap = "off";
    el.spellcheck = false;
    el.value = existing?.contents ?? "";
    el.style.color = existing?.color ?? this.style.color;
    const fontSize = existing?.fontSize ?? this.textSize;
    this.editor = { el, page, x, y, existing, fontSize };
    const grow = () => {
      el.style.width = "0";
      el.style.height = "0";
      el.style.width = `${el.scrollWidth + 12}px`;
      el.style.height = `${el.scrollHeight}px`;
    };
    el.addEventListener("input", grow);
    el.addEventListener("blur", () => this.closeTextEditor(true));
    el.addEventListener("keydown", (event) => {
      event.stopPropagation();
      if (event.key === "Escape") {
        event.preventDefault();
        this.closeTextEditor(false);
      } else if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
        event.preventDefault();
        this.closeTextEditor(true);
      }
    });
    el.addEventListener("pointerdown", (event) => event.stopPropagation());
    this.content.appendChild(el);
    this.placeEditor();
    grow();
    // Wait for the click that opened it to finish, or it would take the focus straight back.
    requestAnimationFrame(() => {
      el.focus();
      el.setSelectionRange(el.value.length, el.value.length);
    });
  }

  private placeEditor(): void {
    const e = this.editor;
    if (!e) return;
    const box = this.box(e.page);
    const s = Layout.scale(this.zoom);
    e.el.style.left = `${box.left + e.x * s}px`;
    e.el.style.top = `${box.top + e.y * s}px`;
    e.el.style.fontSize = `${e.fontSize * s}px`;
  }

  /** Closes the typing box, keeping what was typed unless `keep` is false. */
  private closeTextEditor(keep: boolean): void {
    const e = this.editor;
    if (!e) return;
    this.editor = null;
    const text = e.el.value.replace(/\s+$/, "");
    e.el.remove();
    if (!keep || !this.store) return;
    const fail = (error: unknown) => this.callbacks.onError?.(error);
    if (e.existing) {
      if (text === e.existing.contents) return;
      if (text === "") void this.store.remove(e.existing.id).catch(fail);
      else void this.store.restyle(e.existing.id, { contents: text }).catch(fail);
    } else if (text !== "") {
      const draft = { ...this.blankDraft("text"), rect: { x: e.x, y: e.y, w: 0, h: 0 }, contents: text, fontSize: e.fontSize };
      void this.store
        .add(e.page, draft)
        .then((made) => this.selectAnnotation(made.id))
        .catch(fail);
    }
  }

  /** Like `locate`, but keeps the point on the given page. */
  private locateOn(page: number, clientX: number, clientY: number): { x: number; y: number } {
    const rect = this.root.getBoundingClientRect();
    const box = this.box(page);
    const s = Layout.scale(this.zoom);
    const size = this.doc.pages[page]!;
    const x = (clientX - rect.left + this.root.scrollLeft - box.left) / s;
    const y = (clientY - rect.top + this.root.scrollTop - box.top) / s;
    return { x: Math.min(Math.max(0, x), size.w), y: Math.min(Math.max(0, y), size.h) };
  }

  /** Starts drawing, placing a note or moving an annotation. Returns false to let text selection run. */
  private beginAnnotationGesture(event: Press): boolean {
    if (!this.store) return false;
    const where = this.locate(event.clientX, event.clientY);
    const size = this.doc.pages[where.page]!;
    const onPage = where.x >= 0 && where.y >= 0 && where.x <= size.w && where.y <= size.h;
    this.pressedId = null;

    if (this.tool === "redact") {
      event.preventDefault();
      const remove = (event.target as Element).closest?.<HTMLElement>(".redact-remove");
      if (remove) {
        const page = Number(remove.closest<HTMLElement>(".page")?.dataset.page);
        const areas = this.marked.get(page);
        if (areas) areas.splice(Number(remove.dataset.mark), 1);
        const view = this.pages.get(page);
        if (view) this.drawRedactMarks(view);
        this.callbacks.onRedactMarks?.(this.redactCount());
        return true;
      }
      if (!onPage) return true;
      this.clearSelection();
      this.gesture = { type: "redact", page: where.page, points: [where.x, where.y] };
      this.capture(event.pointerId);
      return true;
    }
    if (this.tool === "edit") {
      event.preventDefault();
      const busy = this.lineEditor !== null;
      this.closeLineEditor(true);
      if (!onPage) return true;
      // Wait for the change just made: it can move the other words on its line.
      this.editWork = this.editWork.then(() => {
        if (this.tool === "edit") this.editAt(where.page, where.x, where.y, !busy);
      });
      return true;
    }
    if (this.tool === "sign") {
      if (!onPage || !this.signature) return true;
      const strokes = placeSignature(this.signature, where.x, where.y, size.w, size.h);
      this.setTool("select");
      this.callbacks.onToolChange?.("select");
      void this.store
        .add(where.page, { ...this.blankDraft("ink"), strokes, color: SIGNATURE_INK, width: 1.4 })
        .then((made) => this.selectAnnotation(made.id))
        .catch((e) => this.callbacks.onError?.(e));
      return true;
    }
    if (this.tool === "note") {
      if (!onPage) return true;
      const at = clampRect({ x: where.x, y: where.y, w: 20, h: 20 }, size.w, size.h);
      this.setTool("select");
      this.callbacks.onToolChange?.("select");
      void this.store
        .add(where.page, { ...this.blankDraft("note"), rect: at })
        .then((made) => this.selectAnnotation(made.id))
        .catch((e) => this.callbacks.onError?.(e));
      return true;
    }
    if (this.tool === "text") {
      if (!onPage) return true;
      event.preventDefault();
      this.setTool("select");
      this.callbacks.onToolChange?.("select");
      this.openTextEditor(where.page, where.x, Math.max(0, where.y - this.textSize * 0.7), null);
      return true;
    }
    if (DRAW_TOOLS.includes(this.tool)) {
      if (!onPage) return true;
      this.clearSelection();
      this.gesture = { type: "draw", tool: this.tool as DrawTool, page: where.page, points: [where.x, where.y] };
      this.capture(event.pointerId);
      return true;
    }
    if (this.tool === "select" && onPage && !event.shiftKey) {
      const slack = 4 / Layout.scale(this.zoom);
      const hit = annotationAt(this.store.peek(where.page) ?? [], where.x, where.y, slack);
      if (hit) {
        this.pressedId = hit.id;
        if (hit.kind === "text" && this.clickCount === 2) {
          // Double-click a text box to change its words.
          event.preventDefault();
          this.selectAnnotation(null);
          this.openTextEditor(where.page, hit.bounds.x, hit.bounds.y, hit);
          return true;
        }
        // Notes, drawings and shapes can be dragged; text markup stays with its text.
        if (hit.quads.length === 0) {
          this.clearSelection();
          this.gesture = { type: "move", page: where.page, annotation: hit, fromX: where.x, fromY: where.y, dx: 0, dy: 0, moved: false };
          this.capture(event.pointerId);
          return true;
        }
      }
    }
    return false;
  }

  private continueAnnotationGesture(event: Press): void {
    const g = this.gesture;
    if (!g) return;
    const at = this.locateOn(g.page, event.clientX, event.clientY);
    if (g.type === "redact") {
      const size = this.doc.pages[g.page]!;
      g.points = [g.points[0]!, g.points[1]!, Math.min(Math.max(at.x, 0), size.w), Math.min(Math.max(at.y, 0), size.h)];
      const view = this.pages.get(g.page);
      if (view) this.drawRedactMarks(view);
      return;
    }
    if (g.type === "draw") {
      if (g.tool === "pen") {
        const n = g.points.length;
        // Skip points closer than half a screen pixel to the last one.
        if (Math.hypot(at.x - g.points[n - 2]!, at.y - g.points[n - 1]!) * Layout.scale(this.zoom) >= 0.5) g.points.push(at.x, at.y);
      } else {
        g.points = [g.points[0]!, g.points[1]!, at.x, at.y];
      }
    } else {
      const size = this.doc.pages[g.page]!;
      const r = g.annotation.bounds;
      // Keep the whole annotation on the page.
      g.dx = Math.min(Math.max(at.x - g.fromX, -r.x), size.w - r.x - r.w);
      g.dy = Math.min(Math.max(at.y - g.fromY, -r.y), size.h - r.y - r.h);
      if (Math.hypot(g.dx, g.dy) * Layout.scale(this.zoom) > 3) g.moved = true;
    }
    const view = this.pages.get(g.page);
    if (view) this.drawMarks(view);
  }

  private finishAnnotationGesture(cancelled: boolean): void {
    const g = this.gesture;
    this.gesture = null;
    if (!g || !this.store) return;
    const view = this.pages.get(g.page);
    const fail = (e: unknown) => {
      if (view) this.clearPending(view);
      this.callbacks.onError?.(e);
    };

    if (g.type === "redact") {
      const area = g.points.length === 4 ? rectOfCorners(g.points) : null;
      // A drag too small to see is a slip of the hand, not a mark.
      if (!cancelled && area && area.w >= 3 && area.h >= 3) {
        const areas = this.marked.get(g.page) ?? [];
        areas.push(area);
        this.marked.set(g.page, areas);
        this.callbacks.onRedactMarks?.(this.redactCount());
      }
      if (view) this.drawRedactMarks(view);
      return;
    }

    if (g.type === "move") {
      if (cancelled || !g.moved) {
        if (view) this.drawMarks(view);
        if (!cancelled) this.selectAnnotation(g.annotation.id);
        return;
      }
      const a = g.annotation;
      const change: Partial<AnnotationDraft> =
        a.kind === "ink"
          ? { strokes: a.strokes.map((s) => s.map((v, i) => v + (i % 2 === 0 ? g.dx : g.dy))) }
          : { rect: { ...(a.rect ?? a.bounds), x: a.bounds.x + g.dx, y: a.bounds.y + g.dy } };
      if (view) this.keepPending(view, this.shapeFor({ ...draftOf(a), ...change }));
      void this.store
        .restyle(a.id, change)
        .then(() => this.selectAnnotation(a.id))
        .catch(fail);
      return;
    }

    if (view) this.drawMarks(view);
    if (cancelled) return;
    const draft = this.draftFromDrawing(g);
    if (!draft) return;
    if (view) this.keepPending(view, this.shapeFor(draft));
    void this.store.add(g.page, draft).catch(fail);
  }

  /** Turns a finished drag into the annotation to create, or null if it was too small to mean anything. */
  private draftFromDrawing(g: Extract<Gesture, { type: "draw" }>): AnnotationDraft | null {
    const [x1, y1] = [g.points[0]!, g.points[1]!];
    const [x2, y2] = [g.points[g.points.length - 2]!, g.points[g.points.length - 1]!];
    const tiny = 3 / Layout.scale(this.zoom);
    switch (g.tool) {
      case "pen": {
        // A tap makes a dot.
        const points = g.points.length >= 4 ? simplifyStroke(g.points, 0.35 / Layout.scale(this.zoom)) : [x1, y1, x1 + 0.1, y1];
        return { ...this.blankDraft("ink"), strokes: [points] };
      }
      case "line":
      case "arrow":
      case "doubleArrow":
      case "dashed": {
        if (Math.hypot(x2 - x1, y2 - y1) < tiny) return null;
        const width = this.style.width;
        const strokes =
          g.tool === "arrow"
            ? arrowStrokes(x1, y1, x2, y2, width)
            : g.tool === "doubleArrow"
              ? doubleArrowStrokes(x1, y1, x2, y2, width)
              : g.tool === "dashed"
                ? dashedStrokes(x1, y1, x2, y2, width)
                : [[x1, y1, x2, y2]];
        return { ...this.blankDraft("ink"), strokes };
      }
      case "triangle":
      case "diamond":
      case "pentagon":
      case "hexagon":
      case "star": {
        const rect = { x: Math.min(x1, x2), y: Math.min(y1, y2), w: Math.abs(x2 - x1), h: Math.abs(y2 - y1) };
        if (rect.w < tiny || rect.h < tiny) return null;
        return { ...this.blankDraft("ink"), strokes: outlineStrokes(g.tool, rect) };
      }
      case "rectangle":
      case "ellipse": {
        const rect = { x: Math.min(x1, x2), y: Math.min(y1, y2), w: Math.abs(x2 - x1), h: Math.abs(y2 - y1) };
        if (rect.w < tiny || rect.h < tiny) return null;
        return { ...this.blankDraft(g.tool), rect };
      }
    }
  }

  /** A vector drawing of an ink or shape annotation, in points. */
  private shapeFor(draft: AnnotationDraft): SVGElement | null {
    let el: SVGElement;
    if (draft.kind === "ink") {
      el = document.createElementNS(SVG_NS, "path");
      el.setAttribute("d", draft.strokes.map((s) => `M${s[0]} ${s[1]}` + pairs(s.slice(2)).map(([x, y]) => `L${x} ${y}`).join("")).join(""));
      el.setAttribute("stroke-linecap", "round");
      el.setAttribute("stroke-linejoin", "round");
    } else if (draft.kind === "rectangle" && draft.rect) {
      el = document.createElementNS(SVG_NS, "rect");
      for (const [k, v] of Object.entries({ x: draft.rect.x, y: draft.rect.y, width: draft.rect.w, height: draft.rect.h })) el.setAttribute(k, String(v));
    } else if (draft.kind === "ellipse" && draft.rect) {
      el = document.createElementNS(SVG_NS, "ellipse");
      const r = draft.rect;
      for (const [k, v] of Object.entries({ cx: r.x + r.w / 2, cy: r.y + r.h / 2, rx: r.w / 2, ry: r.h / 2 })) el.setAttribute(k, String(v));
    } else {
      return null;
    }
    el.setAttribute("fill", draft.fill ?? "none");
    el.setAttribute("stroke", draft.color);
    el.setAttribute("stroke-width", String(draft.width));
    el.setAttribute("opacity", String(draft.opacity));
    return el;
  }

  private keepPending(view: PageView, shape: SVGElement | null): void {
    if (!shape) return;
    view.pending.push(shape);
    this.drawMarks(view);
    // Never leave a stand-in on screen for long, whatever happens to the redraw.
    window.setTimeout(() => {
      const at = view.pending.indexOf(shape);
      if (at >= 0) {
        view.pending.splice(at, 1);
        this.drawMarks(view);
      }
    }, 4000);
  }

  private clearPending(view: PageView): void {
    if (view.pending.length === 0) return;
    view.pending = [];
    this.drawMarks(view);
  }

  /** Draws the outline of the picked annotation and whatever is being drawn or moved. */
  private drawMarks(view: PageView): void {
    const nodes: SVGElement[] = [...view.pending];
    const g = this.gesture;
    const px = 1 / Layout.scale(this.zoom); // one screen pixel, in points

    const outline = (r: Rect, pad: number) => {
      const el = document.createElementNS(SVG_NS, "rect");
      for (const [k, v] of Object.entries({ x: r.x - pad, y: r.y - pad, width: r.w + 2 * pad, height: r.h + 2 * pad })) el.setAttribute(k, String(v));
      el.setAttribute("class", "annot-outline");
      el.setAttribute("stroke-width", String(1.5 * px));
      el.setAttribute("stroke-dasharray", `${4 * px} ${3 * px}`);
      nodes.push(el);
    };

    if (g && g.page === view.index) {
      if (g.type === "draw") {
        const draft = g.tool === "pen" ? { ...this.blankDraft("ink"), strokes: [g.points.length >= 4 ? g.points : [...g.points, ...g.points]] } : this.draftFromDrawing(g);
        const shape = draft && this.shapeFor(draft);
        if (shape) nodes.push(shape);
      } else if (g.type === "move" && g.moved) {
        const r = g.annotation.bounds;
        // The mark itself travels with the pointer, not only its frame.
        const ghost = this.shapeFor(g.annotation);
        if (ghost) {
          const carried = document.createElementNS(SVG_NS, "g");
          carried.setAttribute("transform", `translate(${g.dx} ${g.dy})`);
          carried.setAttribute("class", "annot-carried");
          carried.appendChild(ghost);
          nodes.push(carried);
        }
        outline({ ...r, x: r.x + g.dx, y: r.y + g.dy }, 2 * px);
      }
    }

    const selected = this.selectedId && !(g?.type === "move" && g.moved) ? this.store?.peek(view.index)?.find((a) => a.id === this.selectedId) : null;
    if (selected) {
      if (selected.quads.length > 0) for (const q of selected.quads) outline(q, px);
      else outline(selected.bounds, 2 * px);
    }
    view.marks.replaceChildren(...nodes);
  }

  /** Moves the popup anchor to just below the picked annotation. */
  private placeAnchor(): void {
    const found = this.selectedId && this.store ? this.store.find(this.selectedId) : null;
    if (!found) {
      this.popupAnchor.remove();
      return;
    }
    const box = this.box(found.page);
    const s = Layout.scale(this.zoom);
    const r = found.annotation.bounds;
    // Keep the popup inside the window: above the annotation when there is no room
    // below it, and pulled in from the right edge.
    const POPUP_W = 240;
    const POPUP_H = 250;
    const below = box.top + (r.y + r.h) * s + 8;
    const above = box.top + r.y * s - 8;
    const flip = below - this.root.scrollTop + POPUP_H > this.root.clientHeight && above - this.root.scrollTop > POPUP_H;
    const maxLeft = this.root.scrollLeft + this.root.clientWidth - POPUP_W;
    this.popupAnchor.classList.toggle("above", flip);
    this.popupAnchor.style.left = `${Math.max(this.root.scrollLeft + 4, Math.min(box.left + r.x * s, maxLeft))}px`;
    this.popupAnchor.style.top = `${flip ? above : below}px`;
    if (this.popupAnchor.parentElement !== this.content) this.content.appendChild(this.popupAnchor);
  }

  private selectionChanged(): void {
    for (const view of this.pages.values()) this.drawOverlay(view);
    this.callbacks.onSelectionChange(this.hasSelection());
  }

  /** Draws selection and search highlights for one page. */
  private drawOverlay(view: PageView): void {
    const s = Layout.scale(this.zoom);
    const nodes: HTMLElement[] = [];

    for (const hit of this.hits.get(view.index) ?? []) {
      for (const rect of hit.rects) {
        const el = document.createElement("div");
        el.className = hit === this.currentHit ? "hit current" : "hit";
        positionRect(el, rect, s, 1);
        nodes.push(el);
      }
    }

    if (this.selection && this.hasSelection()) {
      const [start, end] = ordered(this.selection.anchor, this.selection.focus);
      if (view.index >= start.page && view.index <= end.page) {
        const text = this.textReady.get(view.index);
        if (text) {
          const from = view.index === start.page ? start.index : 0;
          const to = view.index === end.page ? end.index : text.chars.length;
          for (const rect of rangeRects(text, from, to)) {
            const el = document.createElement("div");
            el.className = "sel";
            positionRect(el, rect, s);
            nodes.push(el);
          }
        }
      }
    }
    view.overlay.replaceChildren(...nodes);
  }
}

function positionRect(el: HTMLElement, rect: Rect, scale: number, pad = 0): void {
  el.style.left = `${rect.x * scale - pad}px`;
  el.style.top = `${rect.y * scale - pad}px`;
  el.style.width = `${rect.w * scale + 2 * pad}px`;
  el.style.height = `${rect.h * scale + 2 * pad}px`;
}

function pairs(flat: number[]): [number, number][] {
  const out: [number, number][] = [];
  for (let i = 0; i + 1 < flat.length; i += 2) out.push([flat[i]!, flat[i + 1]!]);
  return out;
}

function comparePoints(a: TextPoint, b: TextPoint): number {
  return a.page !== b.page ? a.page - b.page : a.index - b.index;
}

function samePoint(a: TextPoint, b: TextPoint): boolean {
  return comparePoints(a, b) === 0;
}

function ordered(a: TextPoint, b: TextPoint): [TextPoint, TextPoint] {
  return comparePoints(a, b) <= 0 ? [a, b] : [b, a];
}

/** The rectangle between two opposite corners, given as [x1, y1, x2, y2]. */
function rectOfCorners(points: number[]): Rect {
  const [x1, y1, x2, y2] = points as [number, number, number, number];
  return { x: Math.min(x1, x2), y: Math.min(y1, y2), w: Math.abs(x2 - x1), h: Math.abs(y2 - y1) };
}

function describeError(error: unknown): string {
  if (error && typeof error === "object") {
    const e = error as { kind?: unknown; message?: unknown };
    return `${String(e.kind ?? "error")}: ${String(e.message ?? JSON.stringify(error))}`;
  }
  return String(error);
}
