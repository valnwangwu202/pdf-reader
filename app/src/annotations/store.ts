// Everything the app knows about one document's annotations: what is on each page,
// the changes made this session (for undo and redo) and whether there is unsaved work.
import { draftOf, type Annotation, type AnnotationDraft, type Backend } from "../backend";

type Change =
  | { type: "add"; page: number; after: Annotation }
  | { type: "remove"; page: number; before: Annotation }
  | { type: "replace"; page: number; before: Annotation; after: Annotation }
  | { type: "contents"; page: number; id: string; before: string; after: string }
  /** A change made elsewhere (the page's own text) that knows how to take itself back. */
  | { type: "outside"; undo: () => Promise<void>; redo: () => Promise<void>; untilSave: boolean };

export interface StoreSnapshot {
  /** Bumps on every change, so interfaces know when to redraw. */
  revision: number;
  dirty: boolean;
  canUndo: boolean;
  canRedo: boolean;
  /** True once every page has been read, so the comments list is complete. */
  complete: boolean;
}

const MAX_UNDO = 200;

export class AnnotationStore {
  private readonly pages = new Map<number, Annotation[]>();
  private readonly loading = new Map<number, Promise<Annotation[]>>();
  private undoStack: Change[] = [];
  private redoStack: Change[] = [];
  /** Counts changes since opening; compared with the count at the last save. */
  private edits = 0;
  private savedAt = 0;
  private otherChanges = false;
  private revision = 0;
  private complete = false;
  private loadingAll: Promise<void> | null = null;
  private queue: Promise<unknown> = Promise.resolve();
  private snapshot: StoreSnapshot;
  private readonly listeners = new Set<() => void>();
  private readonly pageListeners = new Set<(page: number) => void>();
  private disposed = false;

  constructor(
    private readonly doc: number,
    private readonly pageCount: number,
    private readonly backend: Backend,
    /** True when the document already has unsaved changes of another kind (its pages were changed). */
    startDirty = false,
  ) {
    if (startDirty) this.savedAt = -1;
    this.snapshot = this.makeSnapshot();
  }

  dispose(): void {
    this.disposed = true;
    this.listeners.clear();
    this.pageListeners.clear();
  }

  // ---- reading ------------------------------------------------------------------

  /** For React's useSyncExternalStore. */
  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  readonly getSnapshot = (): StoreSnapshot => this.snapshot;

  /** Called with the page number whenever what is drawn on a page has changed. */
  onPageChanged(listener: (page: number) => void): () => void {
    this.pageListeners.add(listener);
    return () => this.pageListeners.delete(listener);
  }

  /** The annotations of a page if they have been read already. */
  peek(page: number): Annotation[] | undefined {
    return this.pages.get(page);
  }

  load(page: number): Promise<Annotation[]> {
    const have = this.pages.get(page);
    if (have) return Promise.resolve(have);
    let pending = this.loading.get(page);
    if (!pending) {
      pending = this.backend
        .annotations(this.doc, page)
        .then((list) => {
          // A change made while this was in flight has already filled the page in.
          if (!this.pages.has(page)) {
            this.pages.set(page, list);
            this.bump();
          }
          return this.pages.get(page)!;
        })
        .finally(() => this.loading.delete(page));
      this.loading.set(page, pending);
    }
    return pending;
  }

  /** Reads every page, a few at a time, so the comments list can show the whole document. */
  loadAll(): Promise<void> {
    if (this.complete) return Promise.resolve();
    this.loadingAll ??= (async () => {
      for (let page = 0; page < this.pageCount && !this.disposed; page++) {
        await this.load(page).catch(() => undefined);
      }
      if (!this.disposed) {
        this.complete = true;
        this.bump();
      }
    })();
    return this.loadingAll;
  }

  /** Every annotation read so far, in page order. */
  all(): { page: number; annotation: Annotation }[] {
    const out: { page: number; annotation: Annotation }[] = [];
    for (const page of [...this.pages.keys()].sort((a, b) => a - b)) {
      const list = [...this.pages.get(page)!].sort((a, b) => a.bounds.y - b.bounds.y || a.bounds.x - b.bounds.x);
      for (const annotation of list) out.push({ page, annotation });
    }
    return out;
  }

  find(id: string): { page: number; annotation: Annotation } | null {
    for (const [page, list] of this.pages) {
      const annotation = list.find((a) => a.id === id);
      if (annotation) return { page, annotation };
    }
    return null;
  }

  // ---- changing -----------------------------------------------------------------

  add(page: number, draft: AnnotationDraft): Promise<Annotation> {
    return this.run(async () => {
      const after = await this.backend.addAnnotation(this.doc, page, draft);
      await this.put(page, after);
      this.record({ type: "add", page, after });
      return after;
    });
  }

  remove(id: string): Promise<void> {
    return this.run(async () => {
      const found = this.find(id);
      if (!found) return;
      await this.backend.removeAnnotation(this.doc, found.page, id);
      this.take(found.page, id);
      this.record({ type: "remove", page: found.page, before: found.annotation });
    });
  }

  /** Changes how an annotation looks or where it is, keeping its id and comment. */
  restyle(id: string, change: Partial<AnnotationDraft>): Promise<Annotation | null> {
    return this.run(async () => {
      const found = this.find(id);
      if (!found) return null;
      const { page, annotation: before } = found;
      const after = await this.swap(page, before, { ...draftOf(before), ...change });
      this.record({ type: "replace", page, before, after });
      return after;
    });
  }

  setContents(id: string, contents: string): Promise<void> {
    return this.run(async () => {
      const found = this.find(id);
      if (!found || found.annotation.contents === contents) return;
      const after = await this.backend.setAnnotationContents(this.doc, found.page, id, contents);
      await this.put(found.page, after, false);
      this.record({ type: "contents", page: found.page, id, before: found.annotation.contents, after: contents });
    });
  }

  undo(): Promise<void> {
    return this.run(async () => {
      const change = this.undoStack.pop();
      if (!change) return;
      try {
        await this.apply(change, true);
      } catch (e) {
        this.undoStack.push(change);
        throw e;
      }
      this.redoStack.push(change);
      this.edits--;
      this.bump();
    });
  }

  redo(): Promise<void> {
    return this.run(async () => {
      const change = this.redoStack.pop();
      if (!change) return;
      try {
        await this.apply(change, false);
      } catch (e) {
        this.redoStack.push(change);
        throw e;
      }
      this.undoStack.push(change);
      this.edits++;
      this.bump();
    });
  }

  /** Call after the document has been written to disk. */
  /** Notes a change to the document made outside the store (a form was filled in). */
  markChanged(): void {
    if (this.otherChanges) return;
    this.otherChanges = true;
    this.bump();
  }

  /**
   * Notes a change that was made outside the store, so Undo and Redo cover it in turn
   * with everything else. With `untilSave`, it can only be taken back until the next save.
   */
  noteOutside(undo: () => Promise<void>, redo: () => Promise<void>, untilSave = false): void {
    this.record({ type: "outside", undo, redo, untilSave });
  }

  /**
   * Forgets the changes that could only be taken back until the next save, without a
   * save: something was done to the document that they cannot be undone across.
   */
  forgetUntilSave(): void {
    this.undoStack = this.undoStack.filter((c) => !(c.type === "outside" && c.untilSave));
    this.redoStack = this.redoStack.filter((c) => !(c.type === "outside" && c.untilSave));
    this.edits = this.undoStack.length;
    // Whatever was saved before, the document now differs from it.
    this.savedAt = -1;
    this.otherChanges = true;
    this.bump();
  }

  markSaved(): void {
    // Some changes cannot be taken back once the file has been written.
    this.undoStack = this.undoStack.filter((c) => !(c.type === "outside" && c.untilSave));
    this.redoStack = this.redoStack.filter((c) => !(c.type === "outside" && c.untilSave));
    this.edits = this.undoStack.length;
    this.otherChanges = false;
    this.savedAt = this.edits;
    this.bump();
  }

  /** Waits for changes that are still being applied, e.g. before saving. */
  settled(): Promise<void> {
    return this.queue.then(
      () => undefined,
      () => undefined,
    );
  }

  // ---- internals ----------------------------------------------------------------

  /** Runs changes one at a time so they reach the engine in the order they were made. */
  private run<T>(work: () => Promise<T>): Promise<T> {
    const result = this.queue.then(work, work);
    this.queue = result.catch(() => undefined);
    return result;
  }

  private async apply(change: Change, backwards: boolean): Promise<void> {
    switch (change.type) {
      case "outside":
        await (backwards ? change.undo() : change.redo());
        return;
      case "add":
      case "remove": {
        const annotation = change.type === "add" ? change.after : change.before;
        const shouldExist = (change.type === "add") !== backwards;
        if (shouldExist) {
          const made = await this.backend.addAnnotation(this.doc, change.page, draftOf(annotation), annotation.id);
          await this.put(change.page, made);
        } else {
          await this.backend.removeAnnotation(this.doc, change.page, annotation.id);
          this.take(change.page, annotation.id);
        }
        return;
      }
      case "replace": {
        const [from, to] = backwards ? [change.after, change.before] : [change.before, change.after];
        await this.swap(change.page, from, draftOf(to));
        return;
      }
      case "contents": {
        const text = backwards ? change.before : change.after;
        const after = await this.backend.setAnnotationContents(this.doc, change.page, change.id, text);
        await this.put(change.page, after, false);
        return;
      }
    }
  }

  private async swap(page: number, current: Annotation, draft: AnnotationDraft): Promise<Annotation> {
    await this.backend.removeAnnotation(this.doc, page, current.id);
    try {
      const made = await this.backend.addAnnotation(this.doc, page, draft, current.id);
      await this.put(page, made);
      return made;
    } catch (e) {
      // Put the original back rather than lose it.
      const restored = await this.backend.addAnnotation(this.doc, page, draftOf(current), current.id).catch(() => null);
      if (restored) await this.put(page, restored);
      else this.take(page, current.id);
      throw e;
    }
  }

  private async put(page: number, annotation: Annotation, redraw = true): Promise<void> {
    const list = await this.load(page);
    const index = list.findIndex((a) => a.id === annotation.id);
    const next = [...list];
    if (index >= 0) next[index] = annotation;
    else next.push(annotation);
    this.pages.set(page, next);
    this.bump(redraw ? page : undefined);
  }

  private take(page: number, id: string): void {
    const list = this.pages.get(page);
    if (list) this.pages.set(page, list.filter((a) => a.id !== id));
    this.bump(page);
  }

  private record(change: Change): void {
    this.undoStack.push(change);
    if (this.undoStack.length > MAX_UNDO) this.undoStack.shift();
    this.redoStack = [];
    this.edits++;
    // Undoing back past a save and then making a new change can never match the file again.
    if (this.savedAt > this.edits - 1) this.savedAt = -1;
    this.bump();
  }

  private makeSnapshot(): StoreSnapshot {
    return {
      revision: this.revision,
      dirty: this.edits !== this.savedAt || this.otherChanges,
      canUndo: this.undoStack.length > 0,
      canRedo: this.redoStack.length > 0,
      complete: this.complete,
    };
  }

  private bump(page?: number): void {
    if (this.disposed) return;
    this.revision++;
    this.snapshot = this.makeSnapshot();
    if (page !== undefined) for (const listener of this.pageListeners) listener(page);
    for (const listener of this.listeners) listener();
  }
}
