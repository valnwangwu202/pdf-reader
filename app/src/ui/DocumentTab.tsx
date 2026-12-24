import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { groupOf, loadStyles, saveStyles } from "../annotations/palette";
import { AnnotationStore } from "../annotations/store";
import { describeError, isEngineError, type Backend, type DocInfo, type PageEdit, type Security, type WordLayout } from "../backend";
import { LockDialog } from "./LockDialog";
import { savedPosition, savePosition } from "../lib/storage";
import { PreviewCache } from "../viewer/previews";
import { Viewer, type MarkupTool, type Tool, type ToolStyle, type ViewState } from "../viewer/Viewer";
import { AnnotationPopup } from "./AnnotationPopup";
import { AnnotationTools } from "./AnnotationTools";
import { Comments } from "./Comments";
import { PrintDialog } from "./PrintDialog";
import { SignatureDialog } from "./SignatureDialog";
import { loadSignature, saveSignature, type Signature } from "../annotations/signature";
import { FindBar } from "./FindBar";
import { Outline } from "./Outline";
import { Thumbnails } from "./Thumbnails";
import { Toolbar } from "./Toolbar";
import { useFind } from "./useFind";

interface Props {
  doc: DocInfo;
  backend: Backend;
  active: boolean;
  /** False when the row of tools is folded away. */
  toolbarOpen: boolean;
  /** Where the document is saved now; changes after "Save As". */
  path: string;
  onOpenUrl(url: string): void;
  onNotice(message: string): void;
  /** Tells the app whether this document has unsaved changes. */
  onDirtyChange(dirty: boolean): void;
  /** The document was written to disk (possibly under a new name). */
  onSaved(info: DocInfo): void;
  /** The pages were changed (rotated, deleted, moved, added): the document has a new shape. */
  onPagesChanged(info: DocInfo): void;
  /** Hands the app a way to save this document, e.g. when closing it. Resolves to false if it was not saved. */
  registerSave(save: (() => Promise<boolean>) | null): void;
}

type Panel = "pages" | "bookmarks" | "comments";

/** One open document: its toolbar, side panel, page view and find bar. */
export function DocumentTab({ doc, backend, active, toolbarOpen, path, onOpenUrl, onNotice, onDirtyChange, onSaved, onPagesChanged, registerSave }: Props) {
  const host = useRef<HTMLDivElement>(null);
  const viewer = useRef<Viewer | null>(null);
  const previews = useMemo(() => new PreviewCache(doc, backend), [doc, backend]);
  // True from a change to the pages until the next save. Annotations keep their own count.
  const pagesDirty = useRef(false);
  const store = useMemo(() => new AnnotationStore(doc.id, doc.pageCount, backend, pagesDirty.current), [doc, backend]);
  const edits = useSyncExternalStore(store.subscribe, store.getSnapshot);
  const [tool, setToolState] = useState<Tool>("select");
  const [styles, setStyles] = useState(loadStyles);
  const [picked, setPicked] = useState<{ id: string; anchor: HTMLElement } | null>(null);
  const [view, setView] = useState<ViewState>({ page: 0, zoom: 1, fit: "width" });
  const [sidebarOpen, setSidebarOpen] = useState(() => localStorage.getItem("sidebar") !== "closed");
  const [panel, setPanel] = useState<Panel>(doc.hasOutline ? "bookmarks" : "pages");
  const [findOpen, setFindOpen] = useState(false);
  const [findFocus, setFindFocus] = useState(0);
  const [printOpen, setPrintOpen] = useState(false);
  const [signOpen, setSignOpen] = useState(false);
  /** Set while Save is asking where the changes should go; `problem` after a save that failed. */
  const [saveAsk, setSaveAsk] = useState<{ problem?: string } | null>(null);
  const [lockOpen, setLockOpen] = useState(false);
  const [lockBusy, setLockBusy] = useState(false);
  const [locked, setLocked] = useState(doc.locked);
  useEffect(() => setLocked(doc.locked), [doc]);
  const [signature, setSignature] = useState<Signature | null>(loadSignature);

  const callbacks = useRef({ onOpenUrl, onNotice, onDirtyChange, onSaved, onPagesChanged, registerSave });
  callbacks.current = { onOpenUrl, onNotice, onDirtyChange, onSaved, onPagesChanged, registerSave };
  const fail = useCallback((e: unknown) => callbacks.current.onNotice(describeError(e)), []);

  useEffect(() => {
    const saved = savedPosition(doc.path);
    const instance = new Viewer(
      host.current!,
      doc,
      backend,
      previews,
      {
        onViewChange: setView,
        onSelectionChange: () => undefined,
        onOpenUrl: (url) => callbacks.current.onOpenUrl(url),
        onAnnotationSelect: (id, anchor) => setPicked(id && anchor ? { id, anchor } : null),
        onToolChange: setToolState,
        onRedactMarks: (count) => {
          setRedactCount(count);
          setRedactAsking(false);
        },
        onNotice: (message) => callbacks.current.onNotice(message),
        onError: fail,
      },
      saved ? { zoom: saved.zoom, fit: saved.fit, page: saved.page, offset: saved.offset } : { fit: "width" },
    );
    viewer.current = instance;
    instance.attachAnnotations(store);
    setView(instance.getState());

    const remember = () => {
      // A tab in the background has no scroll position to read; keep what was saved.
      if (host.current && host.current.clientHeight === 0) return;
      const state = instance.getState();
      savePosition(doc.path, { ...instance.getPosition(), zoom: state.zoom, fit: state.fit });
    };
    const timer = window.setInterval(remember, 3000);
    window.addEventListener("beforeunload", remember);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("beforeunload", remember);
      remember();
      instance.destroy();
      previews.clear();
      viewer.current = null;
    };
  }, [doc, backend, previews, store, fail]);

  // ---- annotations ----------------------------------------------------------------

  const group = groupOf(tool);
  const style: ToolStyle | null = group ? styles[group] : null;

  const chooseTool = useCallback(
    (next: Tool) => {
      const instance = viewer.current;
      if (!instance) return;
      const nextGroup = groupOf(next);
      if (nextGroup) instance.setStyle(styles[nextGroup]);
      // With text already selected, a markup button marks it straight away.
      if ((next === "highlight" || next === "underline" || next === "strikeout") && instance.hasSelection()) {
        void instance.markSelection(next as MarkupTool).catch(fail);
        return;
      }
      const toggled = next === instance.getTool() ? "select" : next;
      instance.setTool(toggled);
      setToolState(toggled);
    },
    [styles, fail],
  );

  const chooseStyle = useCallback(
    (next: ToolStyle) => {
      if (!group) return;
      const all = { ...styles, [group]: next };
      setStyles(all);
      saveStyles(all);
      viewer.current?.setStyle(next);
    },
    [group, styles],
  );

  const pickedAnnotation = picked ? (store.find(picked.id)?.annotation ?? null) : null;

  const save = useCallback(
    async (saveAs: boolean): Promise<boolean> => {
      let target: string | undefined;
      if (saveAs) {
        const chosen = await saveDialog({ defaultPath: path, filters: [{ name: "PDF documents", extensions: ["pdf"] }] });
        if (!chosen) return false;
        target = chosen;
      }
      try {
        await viewer.current?.flushForms();
        await store.settled();
        const info = await backend.saveDocument(doc.id, target);
        pagesDirty.current = false;
        store.markSaved();
        setSaveAsk(null);
        callbacks.current.onSaved(info);
        callbacks.current.onNotice(saveAs ? "Saved a copy and switched to it." : "Saved.");
        return true;
      } catch (e) {
        // The reason stays on screen beside the way out: saving under another name.
        setSaveAsk({ problem: isEngineError(e) && e.kind === "io" ? "This file could not be saved here. Use Save as to keep your changes in a new file." : describeError(e) });
        return false;
      }
    },
    [backend, doc, path, store],
  );

  /** Saves the file with its password set, changed or taken off. */
  const secure = useCallback(
    async (security: Security) => {
      setLockBusy(true);
      try {
        await viewer.current?.flushForms();
        await store.settled();
        const info = await backend.saveDocument(doc.id, undefined, security);
        pagesDirty.current = false;
        store.markSaved();
        setLocked(info.locked);
        setLockOpen(false);
        callbacks.current.onSaved(info);
        callbacks.current.onNotice(security.kind === "remove" ? "Saved without a password. Anyone can open the file now." : "Saved. The file now asks for the password when it is opened.");
      } catch (e) {
        callbacks.current.onNotice(`Could not save: ${describeError(e)}`);
      } finally {
        setLockBusy(false);
      }
    },
    [backend, doc, store],
  );

  // ---- pages ----------------------------------------------------------------------

  const editPages = useCallback(
    async (edit: PageEdit): Promise<boolean> => {
      try {
        // Let changes that are on their way finish first: they name pages by number.
        await viewer.current?.flushForms();
        await store.settled();
        const info = await backend.editPages(doc.id, edit);
        pagesDirty.current = true;
        // The view is rebuilt around the new pages; this keeps the reader's place.
        const instance = viewer.current;
        if (instance) {
          const state = instance.getState();
          savePosition(doc.path, { ...instance.getPosition(), zoom: state.zoom, fit: state.fit });
        }
        callbacks.current.onPagesChanged(info);
        return true;
      } catch (e) {
        const locked = isEngineError(e) && e.kind === "passwordRequired";
        callbacks.current.onNotice(
          locked ? "That file is locked with a password, so its pages cannot be added yet." : `Could not change the pages: ${describeError(e)}`,
        );
        return false;
      }
    },
    [backend, doc, store],
  );

  const extractPages = useCallback(
    async (pages: number[]) => {
      const base = path.replace(/\.pdf$/i, "");
      const label = pages.length === 1 ? `page ${pages[0]! + 1}` : "pages";
      const chosen = await saveDialog({ defaultPath: `${base} - ${label}.pdf`, filters: [{ name: "PDF documents", extensions: ["pdf"] }] });
      if (!chosen) return;
      try {
        await store.settled();
        await backend.extractPages(doc.id, pages, chosen);
        callbacks.current.onNotice(pages.length === 1 ? "Saved the page as a new PDF." : `Saved ${pages.length} pages as a new PDF.`);
      } catch (e) {
        callbacks.current.onNotice(`Could not save the pages: ${describeError(e)}`);
      }
    },
    [backend, doc, path, store],
  );

  // ---- blacking out ---------------------------------------------------------------

  const [redactCount, setRedactCount] = useState(0);
  const [redactAsking, setRedactAsking] = useState(false);
  const [redactBusy, setRedactBusy] = useState(false);
  useEffect(() => {
    setRedactCount(0);
    setRedactAsking(false);
  }, [doc]);

  /** Blacks out every marked area for good. */
  const blackOut = useCallback(async () => {
    const instance = viewer.current;
    if (!instance || redactBusy) return;
    const marked = instance.redactMarks();
    if (marked.length === 0) return;
    setRedactBusy(true);
    let done = 0;
    let pictures = 0;
    try {
      await instance.flushForms();
      await store.settled();
      for (const { page, areas } of marked) {
        const result = await backend.redact(doc.id, page, areas);
        done += areas.length;
        if (result.asPicture) pictures++;
        instance.refreshPage(page);
      }
      instance.clearRedactMarks();
      instance.setTool("select");
      setToolState("select");
      const parts = [done === 1 ? "Blacked out 1 area." : `Blacked out ${done} areas.`];
      if (pictures > 0) {
        parts.push(
          pictures === 1
            ? "One page had to be turned into a picture to do it safely, so its words can no longer be selected; Read text brings that back."
            : `${pictures} pages had to be turned into pictures to do it safely, so their words can no longer be selected; Read text brings that back.`,
        );
      }
      parts.push("Save to keep it. Bookmarks and the document's title are not changed, so check they do not mention what you removed.");
      callbacks.current.onNotice(parts.join(" "));
    } catch (e) {
      callbacks.current.onNotice(`Could not black that out: ${describeError(e)}`);
    } finally {
      if (done > 0) {
        // Earlier text edits cannot be taken back across this.
        store.forgetUntilSave();
        instance.textChanged();
        if (pictures > 0) void backend.looksScanned(doc.id).then(setScanned).catch(() => undefined);
      }
      setRedactAsking(false);
      setRedactBusy(false);
    }
  }, [backend, doc, redactBusy, store]);

  const [wordAsk, setWordAsk] = useState(false);
  const [converting, setConverting] = useState(false);
  // ---- scanned documents ----------------------------------------------------------

  const [scanned, setScanned] = useState(false);
  const [reading, setReading] = useState<string | null>(null);
  useEffect(() => {
    let current = true;
    setScanned(false);
    void backend
      .looksScanned(doc.id)
      .then((yes) => {
        if (!current) return;
        setScanned(yes);
        if (yes) callbacks.current.onNotice("This PDF is a scan. Press Read text in the toolbar to make it searchable.");
      })
      .catch(() => undefined);
    return () => {
      current = false;
    };
  }, [backend, doc]);

  /** Reads the words off the scanned pages. Returns false if that could not be done. */
  const readText = useCallback(async (): Promise<boolean> => {
    if (reading) return false;
    setReading(`1 of ${doc.pageCount}`);
    try {
      await viewer.current?.flushForms();
      await store.settled();
      const result = await backend.readScans(doc, (done) => setReading(`${Math.min(done + 1, doc.pageCount)} of ${doc.pageCount}`));
      viewer.current?.textChanged();
      setScanned(false);
      if (result.pagesRead > 0) {
        store.markChanged();
        const pages = result.pagesRead === 1 ? "1 page" : `${result.pagesRead} pages`;
        callbacks.current.onNotice(`Read ${pages}. The text can now be searched and copied. Save to keep it.`);
      } else {
        callbacks.current.onNotice("No words were found on the scanned pages.");
      }
      return true;
    } catch (e) {
      callbacks.current.onNotice(`Could not read the text: ${describeError(e)}`);
      return false;
    } finally {
      setReading(null);
    }
  }, [backend, doc, reading, store]);

  const saveAsWord = useCallback(async (layout: WordLayout) => {
    setWordAsk(false);
    if (converting) return;
    const chosen = await saveDialog({ defaultPath: path.replace(/\.pdf$/i, "") + ".docx", filters: [{ name: "Word documents", extensions: ["docx"] }] });
    if (!chosen) return;
    setConverting(true);
    callbacks.current.onNotice("Converting to Word...");
    try {
      await viewer.current?.flushForms();
      await store.settled();
      // A scan has no words to convert until they have been read off its pages.
      if (scanned && !(await readText())) return;
      callbacks.current.onNotice("Converting to Word...");
      await backend.exportWord(doc, chosen, layout);
      callbacks.current.onNotice("Saved as a Word document.");
    } catch (e) {
      callbacks.current.onNotice(`Could not convert: ${describeError(e)}`);
    } finally {
      setConverting(false);
    }
  }, [backend, converting, doc, path, store, scanned, readText]);

  const insertPages = useCallback(
    async (at: number) => {
      const chosen = await openDialog({ multiple: false, filters: [{ name: "PDF documents", extensions: ["pdf"] }] });
      if (typeof chosen !== "string") return;
      if (await editPages({ op: "insert", path: chosen, at })) callbacks.current.onNotice("Added the pages. Save to keep them.");
    },
    [editPages],
  );

  useEffect(() => callbacks.current.onDirtyChange(edits.dirty), [edits.dirty]);
  useEffect(() => {
    callbacks.current.registerSave(() => save(false));
    return () => callbacks.current.registerSave(null);
  }, [save]);

  useEffect(() => {
    const instance = viewer.current;
    if (!instance) return;
    if (active) {
      instance.resume();
      instance.focus();
      // A handle for automated tests and for poking at the viewer from the dev tools.
      const hooks = window as unknown as { __viewer?: Viewer; __annotations?: AnnotationStore };
      hooks.__viewer = instance;
      hooks.__annotations = store;
      (window as unknown as { __editPages?: typeof editPages }).__editPages = editPages;
      Object.assign(window, { __backend: backend, __doc: doc });
      (window as unknown as { __exportWord?: (to: string, layout?: WordLayout) => Promise<void> }).__exportWord = (to, layout) => backend.exportWord(doc, to, layout);
    } else {
      instance.suspend();
    }
  }, [active, store, editPages, backend, doc]);

  const find = useFind(
    doc,
    backend,
    useCallback(() => viewer.current?.getState().page ?? 0, []),
  );

  useEffect(() => {
    viewer.current?.setSearchHits(findOpen ? find.hitsByPage : new Map(), findOpen ? find.currentHit : null);
    // hitsByPage is rebuilt on every render; total and currentHit say when it really changed.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [find.state.total, find.currentHit, findOpen]);

  useEffect(() => {
    const hit = find.currentHit;
    if (findOpen && hit && hit.rects[0]) viewer.current?.revealRect(hit.page, hit.rects[0]);
  }, [find.currentHit, findOpen]);

  const closeFind = useCallback(() => {
    setFindOpen(false);
    viewer.current?.focus();
  }, []);

  const toggleSidebar = useCallback(() => {
    setSidebarOpen((open) => {
      localStorage.setItem("sidebar", open ? "closed" : "open");
      return !open;
    });
  }, []);

  const copySelection = useCallback(async () => {
    const instance = viewer.current;
    if (!instance || !instance.hasSelection()) return;
    if (!doc.canCopy) {
      callbacks.current.onNotice("The author of this document has not allowed copying.");
      return;
    }
    const text = await instance.selectedText();
    if (text) await navigator.clipboard.writeText(text);
  }, [doc]);

  const openPrint = useCallback(() => {
    if (!doc.canPrint) {
      callbacks.current.onNotice("The author of this document has not allowed printing.");
      return;
    }
    setPrintOpen(true);
  }, [doc]);

  // Keyboard shortcuts for the document that is in front.
  useEffect(() => {
    if (!active) return;
    const onKey = (event: KeyboardEvent) => {
      const instance = viewer.current;
      if (!instance) return;
      const mod = event.ctrlKey || event.metaKey;
      const typing =
        event.target instanceof HTMLInputElement || event.target instanceof HTMLSelectElement || event.target instanceof HTMLTextAreaElement;
      const key = event.key.toLowerCase();

      if (printOpen || signOpen || lockOpen || saveAsk) return; // a dialog has the keyboard
      if (mod && key === "s") {
        event.preventDefault();
        if (event.shiftKey) void save(true);
        else if (edits.dirty) setSaveAsk({});
      } else if (mod && key === "p") {
        event.preventDefault();
        openPrint();
      } else if (mod && key === "f") {
        event.preventDefault();
        setFindOpen(true);
        setFindFocus((n) => n + 1);
      } else if (key === "f3" || (mod && key === "g")) {
        event.preventDefault();
        if (findOpen) find.step(event.shiftKey ? -1 : 1);
        else {
          setFindOpen(true);
          setFindFocus((n) => n + 1);
        }
      } else if (key === "f4") {
        event.preventDefault();
        toggleSidebar();
      } else if (mod && (key === "=" || key === "+")) {
        event.preventDefault();
        instance.zoomStep(1);
      } else if (mod && key === "-") {
        event.preventDefault();
        instance.zoomStep(-1);
      } else if (mod && key === "0") {
        event.preventDefault();
        instance.setFit("page");
      } else if (mod && key === "1") {
        event.preventDefault();
        instance.setZoom(1);
      } else if (mod && key === "2") {
        event.preventDefault();
        instance.setFit("width");
      } else if (typing) {
        return;
      } else if (mod && (key === "z" || key === "y")) {
        event.preventDefault();
        const redo = key === "y" || event.shiftKey;
        void (redo ? store.redo() : store.undo()).catch(fail);
      } else if ((key === "delete" || key === "backspace") && instance.selectedAnnotation()) {
        event.preventDefault();
        void store.remove(instance.selectedAnnotation()!).catch(fail);
      } else if (mod && key === "c") {
        event.preventDefault();
        void copySelection();
      } else if (mod && key === "a") {
        event.preventDefault();
        instance.selectAll();
      } else if (key === "escape") {
        if (findOpen) closeFind();
        else if (instance.getTool() !== "select") {
          instance.setTool("select");
          setToolState("select");
        } else if (instance.selectedAnnotation()) instance.selectAnnotation(null);
        else instance.clearSelection();
      } else if (!mod && (key === "arrowleft" || key === "arrowright") && instance.root.scrollWidth <= instance.root.clientWidth) {
        // With nothing to scroll sideways, left and right turn pages.
        event.preventDefault();
        instance.goToPage(instance.getState().page + (key === "arrowright" ? 1 : -1));
      } else if (!mod && key === "home") {
        event.preventDefault();
        instance.goToPage(0);
      } else if (!mod && key === "end") {
        event.preventDefault();
        instance.goToPage(doc.pageCount - 1);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, findOpen, find, toggleSidebar, copySelection, closeFind, doc, printOpen, signOpen, lockOpen, saveAsk, openPrint, edits.dirty, save, store, fail]);

  return (
    <div className="doc" hidden={!active}>
      <Toolbar
        collapsed={!toolbarOpen}
        page={view.page}
        pageCount={doc.pageCount}
        zoom={view.zoom}
        fit={view.fit}
        sidebarOpen={sidebarOpen}
        bookmarksOpen={sidebarOpen && panel === "bookmarks"}
        onBookmarks={() => {
          if (sidebarOpen && panel === "bookmarks") toggleSidebar();
          else {
            setPanel("bookmarks");
            if (!sidebarOpen) toggleSidebar();
          }
        }}
        onToggleSidebar={toggleSidebar}
        onPage={(page) => viewer.current?.goToPage(page)}
        onZoomStep={(direction) => viewer.current?.zoomStep(direction)}
        onZoom={(zoom) => viewer.current?.setZoom(zoom)}
        onFit={(fit) => viewer.current?.setFit(fit)}
        onFind={() => {
          setFindOpen(true);
          setFindFocus((n) => n + 1);
        }}
        onPrint={openPrint}
        onWord={() => setWordAsk(true)}
        onReadText={scanned ? () => void readText() : undefined}
        reading={reading}
        locked={locked}
        onLock={() => setLockOpen(true)}
        redacting={tool === "redact"}
        onRedact={() => {
          const starting = viewer.current?.getTool() !== "redact";
          chooseTool("redact");
          if (starting && redactCount === 0) callbacks.current.onNotice("Drag a box over anything you want removed. Nothing is changed until you press Black out.");
          viewer.current?.focus();
        }}
        editing={tool === "edit"}
        onEdit={() => {
          const starting = viewer.current?.getTool() !== "edit";
          chooseTool("edit");
          if (starting) callbacks.current.onNotice("Click any words to change them, or an empty spot to add words. Press Enter when done.");
          viewer.current?.focus();
        }}
      >
        <AnnotationTools
          tool={tool}
          style={style}
          hasWidth={group === "draw"}
          canUndo={edits.canUndo}
          canRedo={edits.canRedo}
          dirty={edits.dirty}
          onTool={chooseTool}
          onStyle={chooseStyle}
          onUndo={() => void store.undo().catch(fail)}
          onRedo={() => void store.redo().catch(fail)}
          onSave={() => setSaveAsk({})}
          onSign={() => setSignOpen(true)}
        />
      </Toolbar>
      {picked && pickedAnnotation && (
        <AnnotationPopup
          annotation={pickedAnnotation}
          anchor={picked.anchor}
          onColor={(color) => void store.restyle(picked.id, { color }).catch(fail)}
          onWidth={(width) => void store.restyle(picked.id, { width }).catch(fail)}
          onFontSize={(fontSize) => void store.restyle(picked.id, { fontSize }).catch(fail)}
          onComment={(text) => {
            // A text box's words are part of how it is drawn; an empty one is removed.
            if (pickedAnnotation.kind !== "text") void store.setContents(picked.id, text).catch(fail);
            else if (text.trim() === "") void store.remove(picked.id).catch(fail);
            else void store.restyle(picked.id, { contents: text }).catch(fail);
          }}
          onDelete={() => void store.remove(picked.id).catch(fail)}
        />
      )}
      {saveAsk && (
        <div className="modal-backdrop">
          <div className="modal save-dialog" role="alertdialog" aria-label="Save" onKeyDown={(e) => e.key === "Escape" && setSaveAsk(null)}>
            <h2>{saveAsk.problem ? "Could not save" : "Save your changes"}</h2>
            <p className={saveAsk.problem ? "save-problem" : undefined}>
              {saveAsk.problem ?? "Overwrite the original file with your changes, or keep the original and save a new file."}
            </p>
            <div className="modal-actions">
              <button type="button" className="save-cancel" onClick={() => setSaveAsk(null)}>
                Cancel
              </button>
              <button type="button" className={saveAsk.problem ? "save-overwrite" : "save-as"} onClick={() => void save(!saveAsk.problem ? true : false)}>
                {saveAsk.problem ? "Try again" : "Save as…"}
              </button>
              <button type="button" autoFocus className={saveAsk.problem ? "primary save-as" : "primary save-overwrite"} onClick={() => void save(!!saveAsk.problem)}>
                {saveAsk.problem ? "Save as…" : "Overwrite the original"}
              </button>
            </div>
          </div>
        </div>
      )}
      {wordAsk && (
        <div className="modal-backdrop">
          <div className="modal word-dialog" role="dialog" aria-label="Save as Word" onKeyDown={(e) => e.key === "Escape" && setWordAsk(false)}>
            <h2>Save as Word</h2>
            <p>Choose how the Word document should be laid out.</p>
            <div className="word-choices">
              <button type="button" autoFocus className="word-choice word-exact" onClick={() => void saveAsWord("exact")}>
                <strong>Keep the page layout</strong>
                <span>Every page looks as it does here. Best for manuals, forms, tables and columns.</span>
              </button>
              <button type="button" className="word-choice word-flowing" onClick={() => void saveAsWord("flowing")}>
                <strong>Flowing text</strong>
                <span>One run of text, as if typed in Word. Best for letters and reports you will rewrite.</span>
              </button>
            </div>
            <div className="modal-actions">
              <button type="button" className="word-cancel" onClick={() => setWordAsk(false)}>
                Cancel
              </button>
            </div>
          </div>
        </div>
      )}
      {lockOpen && <LockDialog locked={locked} busy={lockBusy} onApply={(security) => void secure(security)} onClose={() => setLockOpen(false)} />}
      {signOpen && (
        <SignatureDialog
          saved={signature}
          onForget={() => {
            saveSignature(null);
            setSignature(null);
          }}
          onUse={(made) => {
            saveSignature(made);
            setSignature(made);
            setSignOpen(false);
            const instance = viewer.current;
            if (!instance) return;
            instance.setSignature(made);
            instance.setTool("sign");
            setToolState("sign");
            instance.focus();
            callbacks.current.onNotice("Click where the signature should go.");
          }}
          onClose={() => {
            setSignOpen(false);
            viewer.current?.focus();
          }}
        />
      )}
      {printOpen && (
        <PrintDialog
          doc={doc}
          backend={backend}
          currentPage={view.page}
          onClose={() => {
            setPrintOpen(false);
            viewer.current?.focus();
          }}
        />
      )}
      <div className="doc-body">
        {sidebarOpen && (
          <aside className="sidebar">
            <div className="sidebar-tabs" role="tablist">
              <button role="tab" aria-selected={panel === "pages"} className={panel === "pages" ? "active" : ""} onClick={() => setPanel("pages")}>
                Pages
              </button>
              <button role="tab" aria-selected={panel === "bookmarks"} className={panel === "bookmarks" ? "active" : ""} onClick={() => setPanel("bookmarks")}>
                Bookmarks
              </button>
              <button role="tab" aria-selected={panel === "comments"} className={panel === "comments" ? "active" : ""} onClick={() => setPanel("comments")}>
                Comments
              </button>
            </div>
            {panel === "pages" ? (
              <Thumbnails doc={doc} previews={previews} currentPage={view.page} onSelect={(page) => viewer.current?.goToPage(page)}
                onEdit={editPages}
                onExtract={(pages) => void extractPages(pages)}
                onInsert={(at) => void insertPages(at)}
              />
            ) : panel === "bookmarks" ? (
              <Outline doc={doc} backend={backend} onNavigate={(item) => void viewer.current?.followLink(item)} />
            ) : (
              <Comments store={store} selectedId={picked?.id ?? null} onSelect={(id) => viewer.current?.selectAnnotation(id, true)} />
            )}
          </aside>
        )}
        <div className="viewer-area">
          <div className="viewer-host" ref={host} />
          {(tool === "redact" || redactCount > 0) && (
            <div className="redact-bar" role="group" aria-label="Black out">
              {redactBusy ? (
                <span>Blacking out…</span>
              ) : redactAsking ? (
                <>
                  <span>
                    Remove what is under {redactCount === 1 ? "this area" : `these ${redactCount} areas`} for good? It cannot be brought back, not even with Undo.
                  </span>
                  <button className="danger redact-confirm" onClick={() => void blackOut()}>
                    Black out for good
                  </button>
                  <button className="redact-cancel" onClick={() => setRedactAsking(false)}>
                    Cancel
                  </button>
                </>
              ) : (
                <>
                  <span className="redact-count">{redactCount === 0 ? "Drag a box over what should go" : redactCount === 1 ? "1 area marked" : `${redactCount} areas marked`}</span>
                  <button className="danger redact-apply" disabled={redactCount === 0} onClick={() => setRedactAsking(true)}>
                    Black out…
                  </button>
                  <button className="redact-clear" disabled={redactCount === 0} onClick={() => viewer.current?.clearRedactMarks()}>
                    Clear
                  </button>
                </>
              )}
            </div>
          )}
          {findOpen && (
            <FindBar
              state={find.state}
              focusSignal={findFocus}
              onQuery={find.setQuery}
              onOptions={find.setOptions}
              onStep={find.step}
              onClose={closeFind}
            />
          )}
        </div>
      </div>
    </div>
  );
}
