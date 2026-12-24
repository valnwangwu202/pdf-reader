// Typed access to the engine running in the Rust side of the app.
import { Channel, invoke } from "@tauri-apps/api/core";

export interface PageSize {
  /** Displayed width in points (1/72 inch). */
  w: number;
  h: number;
}

export interface DocInfo {
  id: number;
  path: string;
  pageCount: number;
  pages: PageSize[];
  title: string | null;
  author: string | null;
  subject: string | null;
  creator: string | null;
  producer: string | null;
  canCopy: boolean;
  canPrint: boolean;
  hasOutline: boolean;
}

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface OutlineItem {
  title: string;
  page: number | null;
  /** Raw PDF coordinate; convert with `viewY` before scrolling to it. */
  y: number | null;
  uri: string | null;
  children: OutlineItem[];
}

export interface PageText {
  text: string;
  /** Flat [x, y, w, h] per character, in points from the page's top-left corner. */
  boxes: number[];
}

export interface SearchHit {
  page: number;
  rects: Rect[];
  snippet: string;
  snippetMatch: [number, number];
}

export interface SearchOptions {
  matchCase: boolean;
  wholeWord: boolean;
}

export interface LinkInfo {
  rect: Rect;
  page: number | null;
  y: number | null;
  uri: string | null;
}

export interface TileRequest {
  doc: number;
  page: number;
  /** Device pixels per point. */
  scale: number;
  x: number;
  y: number;
  w: number;
  h: number;
}

export type EngineErrorKind =
  | "engineUnavailable"
  | "io"
  | "passwordRequired"
  | "invalidPdf"
  | "unsupportedSecurity"
  | "unknownDocument"
  | "pageOutOfRange"
  | "badRequest"
  | "cancelled"
  | "engine";

export interface EngineError {
  kind: EngineErrorKind;
  message?: string;
}

export function isEngineError(e: unknown): e is EngineError {
  return typeof e === "object" && e !== null && typeof (e as EngineError).kind === "string";
}

export function describeError(e: unknown): string {
  if (isEngineError(e)) {
    switch (e.kind) {
      case "io":
        return "The file could not be found or read.";
      case "passwordRequired":
        return "This file needs a password.";
      case "invalidPdf":
        return "This file is not a valid PDF, or it is too damaged to open.";
      case "unsupportedSecurity":
        return "This file is protected in a way that is not supported.";
      case "cancelled":
        return "Cancelled.";
      default:
        return e.message ?? "Something went wrong in the PDF engine.";
    }
  }
  return e instanceof Error ? e.message : String(e);
}

let nextTicket = 1;
/** A fresh number identifying one cancellable request. */
export function newTicket(): number {
  return nextTicket++;
}

type SearchEvent = { event: "hits"; hits: SearchHit[] } | { event: "progress"; pagesDone: number };

export interface Backend {
  takePendingFiles(): Promise<string[]>;
  openDocument(path: string, password?: string): Promise<DocInfo>;
  closeDocument(doc: number): Promise<void>;
  renderTile(request: TileRequest, background: boolean, ticket: number): Promise<ArrayBuffer>;
  cancel(tickets: number[]): void;
  pageText(doc: number, page: number): Promise<PageText>;
  pageLinks(doc: number, page: number): Promise<LinkInfo[]>;
  outline(doc: number): Promise<OutlineItem[]>;
  viewY(doc: number, page: number, userY: number): Promise<number>;
  pageLabel(doc: number, page: number): Promise<string | null>;
  search(
    doc: number,
    pageCount: number,
    startPage: number,
    query: string,
    options: SearchOptions,
    ticket: number,
    onHits: (hits: SearchHit[]) => void,
    onProgress: (pagesDone: number) => void,
  ): Promise<boolean>;
}

export const backend: Backend = {
  takePendingFiles: () => invoke("take_pending_files"),
  openDocument: (path, password) => invoke("open_document", { path, password: password ?? null }),
  closeDocument: (doc) => invoke("close_document", { doc }),
  renderTile: (request, background, ticket) => invoke("render_tile", { request, background, ticket }),
  cancel: (tickets) => {
    if (tickets.length > 0) void invoke("cancel", { tickets });
  },
  pageText: (doc, page) => invoke("page_text", { doc, page }),
  pageLinks: (doc, page) => invoke("page_links", { doc, page }),
  outline: (doc) => invoke("outline", { doc }),
  viewY: (doc, page, userY) => invoke("view_y", { doc, page, userY }),
  pageLabel: (doc, page) => invoke("page_label", { doc, page }),
  search: (doc, pageCount, startPage, query, options, ticket, onHits, onProgress) => {
    const onEvent = new Channel<SearchEvent>();
    onEvent.onmessage = (message) => {
      if (message.event === "hits") onHits(message.hits);
      else onProgress(message.pagesDone);
    };
    return invoke("search", { doc, pageCount, startPage, query, options, ticket, onEvent });
  },
};
