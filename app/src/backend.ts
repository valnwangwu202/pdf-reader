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
  /** True when the document has a form that can be filled in. */
  hasForm: boolean;
  /** True when the file is protected, with or without a password to open it. */
  locked: boolean;
}

/** A change to a document's password, made as it is saved. */
export type Security = { kind: "remove" } | { kind: "set"; password: string };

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

export type AnnotationKind = "highlight" | "underline" | "strikeout" | "squiggly" | "note" | "ink" | "rectangle" | "ellipse" | "text";

/** What is needed to create an annotation. Geometry is in points from the page's top-left. */
export interface AnnotationDraft {
  kind: AnnotationKind;
  /** Text markup: one rectangle per line of text. */
  quads: Rect[];
  /** Ink: each stroke as a flat list of x, y pairs. */
  strokes: number[][];
  /** Notes, shapes and text boxes: where the annotation sits. For text, `w` is the wrapping width (0 for none). */
  rect: Rect | null;
  /** "#rrggbb" */
  color: string;
  fill: string | null;
  opacity: number;
  /** Line width in points. */
  width: number;
  /** Type size in points, for text boxes. */
  fontSize: number;
  /** The comment attached to it; for a text box, the text itself. */
  contents: string;
  author: string;
}

export interface Annotation extends AnnotationDraft {
  id: string;
  /** The box around everything the annotation draws. */
  bounds: Rect;
  modified: string;
}

/** The parts of an annotation that describe how to make it again. */
export function draftOf(a: Annotation): AnnotationDraft {
  return {
    kind: a.kind,
    quads: a.quads,
    strokes: a.strokes,
    rect: a.rect,
    color: a.color,
    fill: a.fill,
    opacity: a.opacity,
    width: a.width,
    fontSize: a.fontSize,
    contents: a.contents,
    author: a.author,
  };
}

export type EngineErrorKind =
  | "engineUnavailable"
  | "io"
  | "cannotSave"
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

/** A change to the pages of a document. Page numbers start at 0 and refer to the document before the change. */
export type PageEdit =
  | { op: "rotate"; pages: number[]; turns: number }
  | { op: "delete"; pages: number[] }
  /** The pages end up together, in the order given, starting at position `to` of the result. */
  | { op: "move"; pages: number[]; to: number }
  | { op: "insert"; path: string; password?: string | null; at: number };

export type FieldKind = "text" | "checkbox" | "radio" | "dropdown" | "list" | "button" | "signature";

/** One control of a fillable form. `rect` is in points from the page's top-left corner. */
export interface FormField {
  /** Identifies the control on its page. */
  index: number;
  kind: FieldKind;
  name: string;
  label: string;
  rect: Rect;
  value: string;
  checked: boolean;
  options: { label: string; selected: boolean }[];
  readOnly: boolean;
  multiline: boolean;
  password: boolean;
  editable: boolean;
  multiSelect: boolean;
}

/** A new answer for a form field. */
/** A stretch of the page's own text, as offered for editing. */
export interface TextLine {
  rect: Rect;
  /** Height of the line the letters stand on. */
  baseline: number;
  text: string;
  font: string;
  size: number;
  bold: boolean;
  italic: boolean;
  color: string;
  editable: boolean;
}

/** A change to one stretch; empty text deletes it. Unset choices keep the text's own look. */
export interface TextEdit {
  rect: Rect;
  text: string;
  font?: string | null;
  size?: number | null;
  color?: string | null;
  bold?: boolean | null;
  italic?: boolean | null;
}

export interface NewText {
  x: number;
  /** The baseline. */
  y: number;
  text: string;
  font: string;
  size: number;
  color: string;
  bold: boolean;
  italic: boolean;
}

export interface TextEditResult {
  lines: TextLine[];
  /** The font used instead, when the text's own font could not draw the new words. */
  substituted: string | null;
}

export type FieldChange = { type: "text"; value: string } | { type: "checked"; value: boolean } | { type: "select"; value: number[] };

/** What blacking out took away from a page. */
export interface Redacted {
  characters: number;
  pictures: number;
  annotations: number;
  /** The page had to be turned into a picture; its words are no longer text. */
  asPicture: boolean;
}

/** How a Word file is laid out: every page as it was ("exact"), one run of text
 * ("flowing"), or whichever suits the document ("auto"). */
export type WordLayout = "auto" | "flowing" | "exact";

export interface Backend {
  takePendingFiles(): Promise<string[]>;
  /** Opens another window of the app, showing `path` if given. */
  /** `at` is where on the screen the window's top-left corner should be. */
  newWindow(path?: string, at?: { x: number; y: number }): Promise<void>;
  /** The newest PDFs in Downloads, Documents and the Desktop. */
  suggestedFiles(): Promise<{ path: string; modified: number }[]>;
  openDocument(path: string, password?: string): Promise<DocInfo>;
  closeDocument(doc: number): Promise<void>;
  renderTile(request: TileRequest, background: boolean, ticket: number): Promise<ArrayBuffer>;
  /** Adds a line to the diagnostics file kept on this computer, for tracking down faults. */
  note(text: string): void;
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
  annotations(doc: number, page: number): Promise<Annotation[]>;
  /** Adds an annotation; with `id`, brings back a removed one under its old id. */
  addAnnotation(doc: number, page: number, draft: AnnotationDraft, id?: string): Promise<Annotation>;
  removeAnnotation(doc: number, page: number, id: string): Promise<void>;
  setAnnotationContents(doc: number, page: number, id: string, contents: string): Promise<Annotation>;
  /** Saves over the document's own file, or to `path`. */
  /** Saves the document; with `security`, its password is set, changed or removed on the way. */
  saveDocument(doc: number, path?: string, security?: Security): Promise<DocInfo>;
  /** Writes the document as an editable Word file (.docx). */
  exportWord(doc: DocInfo, path: string, layout?: WordLayout): Promise<void>;
  /** Whether the document seems to be a scan with no text of its own. */
  looksScanned(doc: number): Promise<boolean>;
  /** Reads the words off scanned pages so they can be searched and copied. */
  readScans(doc: DocInfo, onProgress: (pagesDone: number) => void): Promise<{ pagesRead: number; words: number }>;
  formFields(doc: number, page: number): Promise<FormField[]>;
  textLines(doc: number, page: number): Promise<TextLine[]>;
  editText(doc: number, page: number, edit: TextEdit): Promise<TextEditResult>;
  addText(doc: number, page: number, text: NewText): Promise<TextEditResult>;
  fontFamilies(): Promise<string[]>;
  /** Blacks out areas of a page for good. This cannot be taken back. */
  redact(doc: number, page: number, areas: Rect[]): Promise<Redacted>;
  /** Takes back the latest text edit (or makes it again); null when there is none. */
  undoText(doc: number, redo: boolean): Promise<{ page: number; lines: TextLine[] } | null>;
  /** Fills in one control; returns the page's controls as they are afterwards. */
  setFormField(doc: number, page: number, index: number, change: FieldChange): Promise<FormField[]>;
  /** Changes the pages; returns the document's new shape. Nothing is written until it is saved. */
  editPages(doc: number, edit: PageEdit): Promise<DocInfo>;
  /** Writes the chosen pages, in the order given, to a new PDF. */
  extractPages(doc: number, pages: number[], path: string): Promise<void>;
}

export const backend: Backend = {
  takePendingFiles: () => invoke("take_pending_files"),
  newWindow: (path, at) => invoke("new_window", { path: path ?? null, x: at?.x ?? null, y: at?.y ?? null }),
  suggestedFiles: () => invoke("suggested_files"),
  openDocument: (path, password) => invoke("open_document", { path, password: password ?? null }),
  closeDocument: (doc) => invoke("close_document", { doc }),
  renderTile: (request, background, ticket) => invoke("render_tile", { request, background, ticket }),
  note: (text) => void invoke("note", { text }).catch(() => undefined),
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
  annotations: (doc, page) => invoke("annotations", { doc, page }),
  addAnnotation: (doc, page, draft, id) => invoke("add_annotation", { doc, page, draft, id: id ?? null }),
  removeAnnotation: (doc, page, id) => invoke("remove_annotation", { doc, page, id }),
  setAnnotationContents: (doc, page, id, contents) => invoke("set_annotation_contents", { doc, page, id, contents }),
  saveDocument: (doc, path, security) => invoke("save_document", { doc, path: path ?? null, security: security ?? null }),
  looksScanned: (doc) => invoke("looks_scanned", { doc }),
  readScans: (doc, onProgress) => {
    const channel = new Channel<number>();
    channel.onmessage = onProgress;
    return invoke("read_scans", { doc: doc.id, pageCount: doc.pageCount, onProgress: channel });
  },
  exportWord: (doc, path, layout) => invoke("export_word", { doc: doc.id, pageCount: doc.pageCount, title: doc.title ?? "", path, layout: layout ?? "auto" }),
  formFields: (doc, page) => invoke("form_fields", { doc, page }),
  textLines: (doc, page) => invoke("text_lines", { doc, page }),
  editText: (doc, page, edit) => invoke("edit_text", { doc, page, edit }),
  addText: (doc, page, text) => invoke("add_text", { doc, page, text }),
  fontFamilies: () => invoke("font_families"),
  redact: (doc, page, areas) => invoke("redact", { doc, page, areas }),
  undoText: (doc, redo) => invoke("undo_text", { doc, redo }),
  setFormField: (doc, page, index, change) => invoke("set_form_field", { doc, page, index, change }),
  editPages: (doc, edit) => invoke("edit_pages", { doc, edit }),
  extractPages: (doc, pages, path) => invoke("extract_pages", { doc, pages, path }),
};
