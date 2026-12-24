import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Backend, DocInfo } from "../backend";
import { savedPosition, savePosition } from "../lib/storage";
import { PreviewCache } from "../viewer/previews";
import { Viewer, type ViewState } from "../viewer/Viewer";
import { PrintDialog } from "./PrintDialog";
import { FindBar } from "./FindBar";
import { Outline } from "./Outline";
import { Thumbnails } from "./Thumbnails";
import { Toolbar } from "./Toolbar";
import { useFind } from "./useFind";

interface Props {
  doc: DocInfo;
  backend: Backend;
  active: boolean;
  onOpenUrl(url: string): void;
  onNotice(message: string): void;
}

type Panel = "pages" | "bookmarks";

/** One open document: its toolbar, side panel, page view and find bar. */
export function DocumentTab({ doc, backend, active, onOpenUrl, onNotice }: Props) {
  const host = useRef<HTMLDivElement>(null);
  const viewer = useRef<Viewer | null>(null);
  const previews = useMemo(() => new PreviewCache(doc, backend), [doc, backend]);
  const [view, setView] = useState<ViewState>({ page: 0, zoom: 1, fit: "width" });
  const [sidebarOpen, setSidebarOpen] = useState(() => localStorage.getItem("sidebar") !== "closed");
  const [panel, setPanel] = useState<Panel>(doc.hasOutline ? "bookmarks" : "pages");
  const [findOpen, setFindOpen] = useState(false);
  const [findFocus, setFindFocus] = useState(0);
  const [printOpen, setPrintOpen] = useState(false);

  const callbacks = useRef({ onOpenUrl, onNotice });
  callbacks.current = { onOpenUrl, onNotice };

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
      },
      saved ? { zoom: saved.zoom, fit: saved.fit, page: saved.page, offset: saved.offset } : { fit: "width" },
    );
    viewer.current = instance;
    setView(instance.getState());

    const remember = () => {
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
  }, [doc, backend, previews]);

  useEffect(() => {
    const instance = viewer.current;
    if (!instance) return;
    if (active) {
      instance.resume();
      instance.focus();
      // A handle for automated tests and for poking at the viewer from the dev tools.
      (window as unknown as { __viewer?: Viewer }).__viewer = instance;
    } else {
      instance.suspend();
    }
  }, [active]);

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
      const typing = event.target instanceof HTMLInputElement || event.target instanceof HTMLSelectElement;
      const key = event.key.toLowerCase();

      if (printOpen) return; // the print dialog has the keyboard
      if (mod && key === "p") {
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
      } else if (mod && key === "c") {
        event.preventDefault();
        void copySelection();
      } else if (mod && key === "a") {
        event.preventDefault();
        instance.selectAll();
      } else if (key === "escape") {
        if (findOpen) closeFind();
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
  }, [active, findOpen, find, toggleSidebar, copySelection, closeFind, doc, printOpen, openPrint]);

  return (
    <div className="doc" hidden={!active}>
      <Toolbar
        page={view.page}
        pageCount={doc.pageCount}
        zoom={view.zoom}
        fit={view.fit}
        sidebarOpen={sidebarOpen}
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
      />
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
            </div>
            {panel === "pages" ? (
              <Thumbnails doc={doc} previews={previews} currentPage={view.page} onSelect={(page) => viewer.current?.goToPage(page)} />
            ) : (
              <Outline doc={doc} backend={backend} onNavigate={(item) => void viewer.current?.followLink(item)} />
            )}
          </aside>
        )}
        <div className="viewer-area">
          <div className="viewer-host" ref={host} />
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
