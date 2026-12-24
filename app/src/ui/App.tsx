import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { ask, open as openDialog } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { backend, describeError, isEngineError, type DocInfo } from "../backend";
import { addRecentFile, fileName, recentFiles, removeRecentFile } from "../lib/storage";
import { DocumentTab } from "./DocumentTab";
import { ErrorBoundary } from "./ErrorBoundary";
import { Home } from "./Home";
import { forgetThumb, makeThumb } from "../lib/thumbs";
import { IconClose, IconDown, IconHome, IconPlus, IconUp } from "./icons";

interface Tab {
  key: number;
  doc: DocInfo;
  /** Where the document lives on disk now (it moves after "Save As"). */
  path: string;
  dirty: boolean;
}

/** A question put to the reader before closing something with unsaved changes. */
interface CloseRequest {
  key: number;
  name: string;
  resolve(answer: "save" | "discard" | "cancel"): void;
}

interface PasswordRequest {
  path: string;
  wrong: boolean;
}

let nextKey = 1;

export function App() {
  const [tabs, setTabs] = useState<Tab[]>([]);
  const [activeKey, setActiveKey] = useState<number | null>(null);
  const [recent, setRecent] = useState<string[]>(recentFiles);
  // The row of tools can be folded away to leave more room for the page.
  const [toolbarOpen, setToolbarOpen] = useState(() => localStorage.getItem("toolbar") !== "closed");
  const toggleToolbar = useCallback(() => {
    setToolbarOpen((open) => {
      localStorage.setItem("toolbar", open ? "closed" : "open");
      return !open;
    });
  }, []);
  const [notice, setNotice] = useState<string | null>(null);
  const [password, setPassword] = useState<PasswordRequest | null>(null);
  const [dropping, setDropping] = useState(false);
  const tabsRef = useRef<Tab[]>([]);
  tabsRef.current = tabs;
  const [closing, setClosing] = useState<CloseRequest | null>(null);
  const savers = useRef(new Map<number, () => Promise<boolean>>());

  const showNotice = useCallback((message: string) => {
    setNotice(message);
  }, []);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), 6000);
    return () => window.clearTimeout(timer);
  }, [notice]);

  const openPath = useCallback(
    async (path: string, withPassword?: string) => {
      const existing = tabsRef.current.find((t) => t.path === path);
      if (existing) {
        setActiveKey(existing.key);
        return;
      }
      try {
        const doc = await backend.openDocument(path, withPassword);
        // The engine reports the path it actually opened; use that for de-duplication.
        const already = tabsRef.current.find((t) => t.path === doc.path);
        if (already) {
          void backend.closeDocument(doc.id);
          setActiveKey(already.key);
          return;
        }
        const tab: Tab = { key: nextKey++, doc, path: doc.path, dirty: false };
        setTabs((old) => [...old, tab]);
        setActiveKey(tab.key);
        setRecent(addRecentFile(doc.path));
        setPassword(null);
        // A picture of the first page, for this file's tile on the Home screen.
        window.setTimeout(() => void makeThumb(backend, doc), 1500);
      } catch (e) {
        if (isEngineError(e) && e.kind === "passwordRequired") {
          setPassword({ path, wrong: withPassword !== undefined });
          return;
        }
        if (isEngineError(e) && e.kind === "io") setRecent(removeRecentFile(path));
        setPassword(null);
        showNotice(`${fileName(path)}: ${describeError(e)}`);
      }
    },
    [showNotice],
  );

  const chooseFiles = useCallback(async () => {
    const picked = await openDialog({ multiple: true, filters: [{ name: "PDF documents", extensions: ["pdf"] }] });
    const paths = picked === null ? [] : Array.isArray(picked) ? picked : [picked];
    for (const path of paths) await openPath(path);
  }, [openPath]);

  const removeTab = useCallback((key: number) => {
    const list = tabsRef.current;
    const index = list.findIndex((t) => t.key === key);
    if (index < 0) return;
    const tab = list[index]!;
    const rest = list.filter((t) => t.key !== key);
    tabsRef.current = rest;
    setTabs(rest);
    setActiveKey((current) => (current === key ? (rest[Math.min(index, rest.length - 1)]?.key ?? null) : current));
    // Give the tab a moment to unmount and cancel its work before the document goes away.
    window.setTimeout(() => void backend.closeDocument(tab.doc.id).catch(() => undefined), 200);
  }, []);

  /** Checks for unsaved changes first. Resolves to false if the reader chose to keep the tab open. */
  const settleTab = useCallback(async (key: number): Promise<boolean> => {
    const tab = tabsRef.current.find((t) => t.key === key);
    if (!tab) return true;
    if (!tab.dirty) return true;
    setActiveKey(key);
    const answer = await new Promise<"save" | "discard" | "cancel">((resolve) => setClosing({ key, name: fileName(tab.path), resolve }));
    setClosing(null);
    if (answer === "cancel") return false;
    if (answer === "save") return (await savers.current.get(key)?.()) ?? false;
    return true;
  }, []);

  const closeTab = useCallback(
    async (key: number) => {
      if (await settleTab(key)) removeTab(key);
    },
    [settleTab, removeTab],
  );

  // Closing the window asks about each document with unsaved changes.
  useEffect(() => {
    const appWindow = getCurrentWindow();
    let busy = false;
    const unlisten = appWindow.onCloseRequested(async (event) => {
      if (!tabsRef.current.some((t) => t.dirty)) return;
      event.preventDefault();
      if (busy) return;
      busy = true;
      try {
        for (const tab of [...tabsRef.current]) {
          if (!(await settleTab(tab.key))) return;
          // Saved or discarded: it no longer holds the window open.
          tabsRef.current = tabsRef.current.map((t) => (t.key === tab.key ? { ...t, dirty: false } : t));
        }
        await appWindow.destroy();
      } finally {
        busy = false;
      }
    });
    return () => {
      void unlisten.then((off) => off());
    };
  }, [settleTab]);

  const confirmOpenUrl = useCallback(
    async (url: string) => {
      let parsed: URL;
      try {
        parsed = new URL(url);
      } catch {
        showNotice("This link is not a valid web address.");
        return;
      }
      if (!["http:", "https:", "mailto:"].includes(parsed.protocol)) {
        showNotice(`Links of type "${parsed.protocol}" are not opened, for safety.`);
        return;
      }
      const ok = await ask(`This document wants to open:\n\n${url}\n\nOpen it in your browser?`, {
        title: "Open link",
        kind: "warning",
        okLabel: "Open",
        cancelLabel: "Cancel",
      });
      if (ok) await openUrl(url);
    },
    [showNotice],
  );

  // Files passed at launch, opened from Explorer while running, or dropped on the window.
  useEffect(() => {
    // A window made by pulling a tab out is told its file in its address; the first
    // window takes the files the app was started with.
    const asked = new URLSearchParams(window.location.search).get("open");
    if (asked) void openPath(asked);
    else if (getCurrentWindow().label === "main") {
      void backend.takePendingFiles().then(async (paths) => {
        for (const path of paths) await openPath(path);
      });
    }
    const unlistenOpen = getCurrentWebviewWindow().listen<string[]>("open-files", async (event) => {
      for (const path of event.payload) await openPath(path);
    });
    const unlistenDrop = getCurrentWebview().onDragDropEvent(async (event) => {
      if (event.payload.type === "enter" || event.payload.type === "over") {
        setDropping(true);
      } else if (event.payload.type === "leave") {
        setDropping(false);
      } else if (event.payload.type === "drop") {
        setDropping(false);
        const pdfs = event.payload.paths.filter((p) => p.toLowerCase().endsWith(".pdf"));
        if (pdfs.length === 0 && event.payload.paths.length > 0) showNotice("Only PDF files can be opened.");
        for (const path of pdfs) await openPath(path);
      }
    });
    return () => {
      void unlistenOpen.then((off) => off());
      void unlistenDrop.then((off) => off());
    };
  }, [openPath, showNotice]);

  // ---- moving tabs --------------------------------------------------------------

  const [dragKey, setDragKey] = useState<number | null>(null);
  /** Pulls a tab out into a window of its own, after its changes are settled. */
  const tearOff = useCallback(
    async (key: number, at?: { x: number; y: number }): Promise<boolean> => {
      const tab = tabsRef.current.find((t) => t.key === key);
      if (!tab) return false;
      if (!(await settleTab(key))) return false;
      try {
        // The new window's row of tabs comes up under the pointer.
        await backend.newWindow(tab.path, at ? { x: at.x - 140, y: at.y - 24 } : undefined);
        removeTab(key);
        return true;
      } catch (e) {
        showNotice(`Could not open a new window: ${describeError(e)}`);
        return false;
      }
    },
    [removeTab, settleTab, showNotice],
  );
  /** Where the pointer holds the tab being dragged, so it can float under the cursor. */
  const drag = useRef<{ key: number; grabX: number; grabY: number; x: number; y: number; away: boolean } | null>(null);
  const tabbar = useRef<HTMLDivElement>(null);
  /** Where each tab stood before the row was last drawn, to slide tabs to new places. */
  const tabLefts = useRef(new Map<number, number>());
  /** Sets the dragged tab under the pointer, whatever its place in the row. */
  const floatTab = useCallback(() => {
    const d = drag.current;
    const bar = tabbar.current;
    if (!d || !bar) return;
    const el = bar.querySelector<HTMLElement>(`.tab[data-key="${d.key}"]`);
    if (!el) return;
    const rect = bar.getBoundingClientRect();
    const dx = d.x - d.grabX - (rect.left + el.offsetLeft - bar.scrollLeft);
    // Along the row it only slides sideways; pulled away, it follows the pointer.
    const dy = d.away ? d.y - d.grabY - (rect.top + el.offsetTop) : 0;
    el.style.transition = "none";
    el.style.transform = `translate(${dx}px, ${dy}px)${d.away ? " scale(1.04)" : ""}`;
  }, []);
  // When the order changes, the other tabs slide to their new places and the dragged
  // one stays under the pointer.
  useLayoutEffect(() => {
    const bar = tabbar.current;
    if (!bar) return;
    const before = tabLefts.current;
    const now = new Map<number, number>();
    for (const el of bar.querySelectorAll<HTMLElement>(".tab")) {
      const key = Number(el.dataset.key);
      now.set(key, el.offsetLeft);
      const was = before.get(key);
      if (key === drag.current?.key || was === undefined || was === el.offsetLeft) continue;
      el.style.transition = "none";
      el.style.transform = `translateX(${was - el.offsetLeft}px)`;
      void el.offsetWidth; // start the slide from the old place
      el.style.transition = "transform 160ms ease";
      el.style.transform = "";
    }
    tabLefts.current = now;
    floatTab();
  }, [tabs, floatTab]);

  /** Press and hold a tab, then slide it along the row to move it, or away from the
   *  row to give it a window of its own. */
  const beginTabDrag = useCallback(
    (down: React.PointerEvent<HTMLDivElement>, key: number) => {
      if (down.button !== 0) return;
      const tabEl = down.currentTarget;
      const bar = tabEl.parentElement!;
      const startX = down.clientX;
      const startY = down.clientY;
      const grab = tabEl.getBoundingClientRect();
      let dragging = false;
      let away = false;
      let screen = { x: 0, y: 0 };
      const onMove = (event: PointerEvent) => {
        if (!dragging && Math.hypot(event.clientX - startX, event.clientY - startY) < 6) return;
        if (!dragging) {
          dragging = true;
          drag.current = { key, grabX: startX - grab.left, grabY: startY - grab.top, x: startX, y: startY, away: false };
          setDragKey(key);
          setActiveKey(key);
        }
        const rect = bar.getBoundingClientRect();
        away = event.clientY > rect.bottom + 40 || event.clientY < rect.top - 20 || event.clientX < -20 || event.clientX > window.innerWidth + 20;
        bar.classList.toggle("tearing", away);
        screen = { x: event.screenX, y: event.screenY };
        const d = drag.current!;
        d.x = event.clientX;
        d.y = event.clientY;
        d.away = away;
        floatTab();
        if (away) return;
        // The tab changes places with a neighbour once its middle has passed the
        // neighbour's middle. Places are read from the row itself, not from the
        // tabs in mid-slide.
        const list = tabsRef.current;
        const from = list.findIndex((t) => t.key === key);
        if (from < 0) return;
        const els = [...bar.querySelectorAll<HTMLElement>(".tab")];
        const me = els[from];
        if (!me) return;
        const centre = event.clientX - d.grabX - rect.left + bar.scrollLeft + me.offsetWidth / 2;
        let to = from;
        while (to + 1 < els.length && centre >= els[to + 1]!.offsetLeft + els[to + 1]!.offsetWidth / 2) to++;
        if (to === from) while (to > 0 && centre <= els[to - 1]!.offsetLeft + els[to - 1]!.offsetWidth / 2) to--;
        if (to === from) return;
        const next = [...list];
        next.splice(to, 0, next.splice(from, 1)[0]!);
        tabsRef.current = next;
        setTabs(next);
      };
      const onUp = () => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onUp);
        bar.classList.remove("tearing");
        drag.current = null;
        setDragKey(null);
        const el = bar.querySelector<HTMLElement>(`.tab[data-key="${key}"]`);
        if (dragging && away) {
          // The tab lifts off where it was let go, and its window opens under the pointer.
          if (el) {
            el.style.transition = "opacity 140ms ease, transform 140ms ease";
            el.style.opacity = "0";
          }
          void tearOff(key, screen).then((left) => {
            if (!left && el) {
              el.style.transition = "transform 160ms ease, opacity 160ms ease";
              el.style.transform = "";
              el.style.opacity = "";
            }
          });
        } else if (el) {
          // Settle into its place in the row.
          el.style.transition = "transform 160ms ease";
          el.style.transform = "";
        }
      };
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onUp);
    },
    [tearOff, floatTab],
  );

  const active = tabs.find((t) => t.key === activeKey) ?? null;

  useEffect(() => {
    const title = active ? `${active.doc.title || fileName(active.path)} - PDF Reader` : "PDF Reader";
    document.title = title;
    void getCurrentWindow().setTitle(title).catch(() => undefined);
  }, [active]);

  // Shortcuts that work whatever is open.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const mod = event.ctrlKey || event.metaKey;
      const key = event.key.toLowerCase();
      if (mod && key === "o") {
        event.preventDefault();
        void chooseFiles();
      } else if (key === "f8") {
        event.preventDefault();
        toggleToolbar();
      } else if (mod && key === "w") {
        event.preventDefault();
        if (activeKey !== null) void closeTab(activeKey);
      } else if (mod && key === "tab") {
        event.preventDefault();
        const list = tabsRef.current;
        if (list.length < 2) return;
        const index = list.findIndex((t) => t.key === activeKey);
        const next = list[(index + (event.shiftKey ? -1 : 1) + list.length) % list.length]!;
        setActiveKey(next.key);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [activeKey, chooseFiles, closeTab, toggleToolbar]);

  return (
    <div className="app" onContextMenu={(e) => e.preventDefault()}>
      <div className="tabbar" role="tablist" ref={tabbar}>
        <button className={activeKey === null ? "tab-new home-button active" : "tab-new home-button"} onClick={() => setActiveKey(null)} title="Home: recent and suggested files">
          <IconHome />
        </button>
        {tabs.map((tab) => (
          <div
            key={tab.key}
            role="tab"
            data-key={tab.key}
            aria-selected={tab.key === activeKey}
            className={`tab${tab.key === activeKey ? " active" : ""}${dragKey === tab.key ? " dragging" : ""}`}
            title={tab.dirty ? `${tab.path} (unsaved changes)` : tab.path}
            onClick={() => setActiveKey(tab.key)}
            onAuxClick={(e) => e.button === 1 && void closeTab(tab.key)}
            onPointerDown={(e) => beginTabDrag(e, tab.key)}
          >
            {tab.dirty && <span className="tab-dirty" aria-label="Unsaved changes" />}
            <span className="tab-title">{fileName(tab.path)}</span>
            <button
              className="tab-close"
              aria-label={`Close ${fileName(tab.path)}`}
              onPointerDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation();
                void closeTab(tab.key);
              }}
            >
              <IconClose />
            </button>
          </div>
        ))}
        <button className="tab-new" onClick={() => void chooseFiles()} title="Open a PDF (Ctrl+O)">
          <IconPlus />
        </button>
        <div className="tool-spacer" />
        {tabs.length > 0 && (
          <button
            className="tab-new toolbar-toggle"
            onClick={toggleToolbar}
            aria-expanded={toolbarOpen}
            title={toolbarOpen ? "Hide the toolbar (F8)" : "Show the toolbar (F8)"}
          >
            {toolbarOpen ? <IconUp /> : <IconDown />}
          </button>
        )}
      </div>

      <div className="stage">
        {tabs.map((tab) => (
          <ErrorBoundary key={tab.key}>
            <DocumentTab
              doc={tab.doc}
              backend={backend}
              active={tab.key === activeKey}
              toolbarOpen={toolbarOpen}
              path={tab.path}
              onOpenUrl={(url) => void confirmOpenUrl(url)}
              onNotice={showNotice}
              onDirtyChange={(dirty) => setTabs((old) => old.map((t) => (t.key === tab.key && t.dirty !== dirty ? { ...t, dirty } : t)))}
              onSaved={(info) => {
                setTabs((old) => old.map((t) => (t.key === tab.key ? { ...t, path: info.path } : t)));
                setRecent(addRecentFile(info.path));
              }}
              onPagesChanged={(info) => setTabs((old) => old.map((t) => (t.key === tab.key ? { ...t, doc: { ...info, path: t.doc.path } } : t)))}
              registerSave={(save) => {
                if (save) savers.current.set(tab.key, save);
                else savers.current.delete(tab.key);
              }}
            />
          </ErrorBoundary>
        ))}
        {activeKey === null && (
          <Home
            backend={backend}
            recent={recent}
            open={tabs.map((t) => t.path)}
            onOpen={(path) => void openPath(path)}
            onChoose={() => void chooseFiles()}
            onRemove={(path) => {
              forgetThumb(path);
              setRecent(removeRecentFile(path));
            }}
          />
        )}
      </div>

      {dropping && <div className="drop-hint">Drop to open</div>}
      {notice && (
        <div className="notice" role="status" onClick={() => setNotice(null)}>
          {notice}
        </div>
      )}
      {closing && (
        <div className="modal-backdrop" onKeyDown={(e) => e.key === "Escape" && closing.resolve("cancel")}>
          <div className="modal unsaved-dialog" role="alertdialog" aria-label="Unsaved changes">
            <h2>Save your changes?</h2>
            <p>
              <strong>{closing.name}</strong> has changes that have not been saved.
            </p>
            <div className="modal-actions">
              <button type="button" className="discard" onClick={() => closing.resolve("discard")}>
                Don't save
              </button>
              <button type="button" onClick={() => closing.resolve("cancel")}>
                Cancel
              </button>
              <button type="button" className="primary" autoFocus onClick={() => closing.resolve("save")}>
                Save
              </button>
            </div>
          </div>
        </div>
      )}
      {password && (
        <PasswordDialog
          request={password}
          onSubmit={(value) => void openPath(password.path, value)}
          onCancel={() => setPassword(null)}
        />
      )}
    </div>
  );
}

function PasswordDialog({ request, onSubmit, onCancel }: { request: PasswordRequest; onSubmit(value: string): void; onCancel(): void }) {
  const [value, setValue] = useState("");
  return (
    <div className="modal-backdrop">
      <form
        className="modal"
        onSubmit={(e) => {
          e.preventDefault();
          onSubmit(value);
        }}
      >
        <h2>Password needed</h2>
        <p>
          <strong>{fileName(request.path)}</strong> is protected. Enter its password to open it.
        </p>
        <input
          type="password"
          autoFocus
          value={value}
          aria-label="Password"
          onChange={(e) => setValue(e.target.value)}
          onKeyDown={(e) => e.key === "Escape" && onCancel()}
        />
        {request.wrong && <p className="modal-error">That password did not work. Try again.</p>}
        <div className="modal-actions">
          <button type="button" onClick={onCancel}>
            Cancel
          </button>
          <button type="submit" className="primary" disabled={value.length === 0}>
            Open
          </button>
        </div>
      </form>
    </div>
  );
}
