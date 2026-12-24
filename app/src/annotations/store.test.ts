import { describe, expect, it } from "vitest";
import type { Annotation, AnnotationDraft, Backend } from "../backend";
import { AnnotationStore } from "./store";

/** A stand-in engine that keeps annotations in memory and logs what it was asked. */
function fakeBackend() {
  const pages = new Map<number, Annotation[]>();
  const log: string[] = [];
  let n = 0;
  let failNextAdd = false;
  const backend = {
    annotations: async (_doc: number, page: number) => [...(pages.get(page) ?? [])],
    addAnnotation: async (_doc: number, page: number, draft: AnnotationDraft, id?: string) => {
      if (failNextAdd) {
        failNextAdd = false;
        throw new Error("engine said no");
      }
      const made: Annotation = { ...draft, id: id ?? `a${++n}`, bounds: draft.rect ?? { x: 0, y: 0, w: 1, h: 1 }, modified: "D:now" };
      pages.set(page, [...(pages.get(page) ?? []), made]);
      log.push(`add ${made.id}`);
      return made;
    },
    removeAnnotation: async (_doc: number, page: number, id: string) => {
      const list = pages.get(page) ?? [];
      if (!list.some((a) => a.id === id)) throw new Error("missing");
      pages.set(page, list.filter((a) => a.id !== id));
      log.push(`remove ${id}`);
    },
    setAnnotationContents: async (_doc: number, page: number, id: string, contents: string) => {
      const list = pages.get(page) ?? [];
      const next = { ...list.find((a) => a.id === id)!, contents };
      pages.set(page, list.map((a) => (a.id === id ? next : a)));
      log.push(`contents ${id}=${contents}`);
      return next;
    },
  } as unknown as Backend;
  return { backend, pages, log, failAdd: () => (failNextAdd = true) };
}

const draft = (over: Partial<AnnotationDraft> = {}): AnnotationDraft => ({
  kind: "rectangle",
  quads: [],
  strokes: [],
  rect: { x: 10, y: 10, w: 20, h: 20 },
  color: "#ff0000",
  fill: null,
  opacity: 1,
  width: 2,
  fontSize: 12,
  contents: "",
  author: "",
  ...over,
});

describe("AnnotationStore", () => {
  it("adds, undoes and redoes, keeping the same id", async () => {
    const { backend, pages } = fakeBackend();
    const store = new AnnotationStore(1, 3, backend);
    expect(store.getSnapshot()).toMatchObject({ dirty: false, canUndo: false, canRedo: false });

    const made = await store.add(0, draft());
    expect(store.peek(0)).toEqual([made]);
    expect(store.getSnapshot()).toMatchObject({ dirty: true, canUndo: true, canRedo: false });

    await store.undo();
    expect(store.peek(0)).toEqual([]);
    expect(pages.get(0)).toEqual([]);
    expect(store.getSnapshot()).toMatchObject({ dirty: false, canUndo: false, canRedo: true });

    await store.redo();
    expect(store.peek(0)!.map((a) => a.id)).toEqual([made.id]);
    expect(pages.get(0)!.map((a) => a.id)).toEqual([made.id]);
  });

  it("restyles by swapping under the same id, and undoes the swap", async () => {
    const { backend, pages } = fakeBackend();
    const store = new AnnotationStore(1, 3, backend);
    const made = await store.add(1, draft({ contents: "keep me" }));
    const blue = await store.restyle(made.id, { color: "#0000ff" });
    expect(blue).toMatchObject({ id: made.id, color: "#0000ff", contents: "keep me" });
    expect(pages.get(1)).toHaveLength(1);
    await store.undo();
    expect(store.find(made.id)!.annotation.color).toBe("#ff0000");
    await store.redo();
    expect(store.find(made.id)!.annotation.color).toBe("#0000ff");
  });

  it("keeps the original when a restyle fails half-way", async () => {
    const { backend, pages, failAdd } = fakeBackend();
    const store = new AnnotationStore(1, 3, backend);
    const made = await store.add(0, draft());
    failAdd();
    await expect(store.restyle(made.id, { color: "#00ff00" })).rejects.toThrow("engine said no");
    expect(pages.get(0)!.map((a) => [a.id, a.color])).toEqual([[made.id, "#ff0000"]]);
    expect(store.find(made.id)!.annotation.color).toBe("#ff0000");
  });

  it("edits comments and removes, with undo for both", async () => {
    const { backend } = fakeBackend();
    const store = new AnnotationStore(1, 3, backend);
    const made = await store.add(0, draft({ kind: "note" }));
    await store.setContents(made.id, "hello");
    expect(store.find(made.id)!.annotation.contents).toBe("hello");
    await store.remove(made.id);
    expect(store.find(made.id)).toBeNull();
    await store.undo();
    expect(store.find(made.id)!.annotation.contents).toBe("hello");
    await store.undo();
    expect(store.find(made.id)!.annotation.contents).toBe("");
  });

  it("tracks unsaved work across saves and undo", async () => {
    const { backend } = fakeBackend();
    const store = new AnnotationStore(1, 3, backend);
    await store.add(0, draft());
    store.markSaved();
    expect(store.getSnapshot().dirty).toBe(false);
    await store.undo();
    expect(store.getSnapshot().dirty).toBe(true); // the file still has it
    await store.redo();
    expect(store.getSnapshot().dirty).toBe(false);
    await store.undo();
    await store.add(0, draft()); // a different future: never equal to the file again
    expect(store.getSnapshot().dirty).toBe(true);
    await store.undo();
    expect(store.getSnapshot().dirty).toBe(true);
  });

  it("applies changes in the order they were made and tells pages to redraw", async () => {
    const { backend, log } = fakeBackend();
    const store = new AnnotationStore(1, 3, backend);
    const redrawn: number[] = [];
    store.onPageChanged((page) => redrawn.push(page));
    const first = store.add(2, draft());
    const second = store.add(2, draft());
    const [a, b] = await Promise.all([first, second]);
    void store.remove(a.id);
    void store.undo();
    await store.settled();
    expect(log).toEqual([`add ${a.id}`, `add ${b.id}`, `remove ${a.id}`, `add ${a.id}`]);
    expect(redrawn.every((p) => p === 2)).toBe(true);
    expect(redrawn.length).toBeGreaterThanOrEqual(4);
  });

  it("reads the whole document for the comments list", async () => {
    const { backend } = fakeBackend();
    const store = new AnnotationStore(1, 3, backend);
    await store.add(2, draft({ rect: { x: 0, y: 50, w: 5, h: 5 } }));
    await store.add(2, draft({ rect: { x: 0, y: 10, w: 5, h: 5 } }));
    await store.add(0, draft());
    await store.loadAll();
    expect(store.getSnapshot().complete).toBe(true);
    expect(store.all().map((e) => [e.page, e.annotation.bounds.y])).toEqual([
      [0, 10],
      [2, 10],
      [2, 50],
    ]);
  });
});
