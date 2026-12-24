import { useEffect, useRef, useState, type ReactNode } from "react";
import type { FitMode } from "../lib/layout";
import {
  IconDown,
  IconBlackOut,
  IconLock,
  IconEdit,
  IconMinus,
  IconPlus,
  IconPrint,
  IconReadText,
  IconWord,
  IconSearch,
  IconSidebar,
  IconBookmark,
  IconMore,
  IconUp,
} from "./icons";

interface Props {
  /** True while the page's own words can be changed. */
  editing: boolean;
  /** Turn "Edit PDF" on or off. */
  onEdit(): void;
  redacting: boolean;
  /** True when the file is protected with a password. */
  locked: boolean;
  /** Set, change or remove the password. */
  onLock(): void;
  onRedact(): void;
  /** Set for a scanned document: reads its words so they can be searched and copied. */
  onReadText?: () => void;
  /** Progress while reading, such as "3 of 12"; null when idle. */
  reading?: string | null;
  /** Save the document as a Word file. */
  onWord(): void;
  /** Folded away to leave more room for the page. */
  collapsed?: boolean;
  page: number;
  pageCount: number;
  zoom: number;
  fit: FitMode;
  sidebarOpen: boolean;
  /** True while the side panel shows the bookmarks. */
  bookmarksOpen: boolean;
  /** Show the document's bookmarks in the side panel, or put them away. */
  onBookmarks(): void;
  onToggleSidebar(): void;
  onPage(page: number): void;
  onZoomStep(direction: 1 | -1): void;
  onZoom(zoom: number): void;
  onFit(fit: FitMode): void;
  onFind(): void;
  onPrint(): void;
  /** Extra tools shown after the zoom controls. */
  children?: ReactNode;
}

const PRESETS = [0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4];

export function Toolbar(props: Props) {
  const { page, pageCount, zoom, fit } = props;
  const [pageText, setPageText] = useState(String(page + 1));
  useEffect(() => setPageText(String(page + 1)), [page]);

  const commitPage = () => {
    const n = Number.parseInt(pageText, 10);
    if (Number.isFinite(n) && n >= 1 && n <= pageCount) props.onPage(n - 1);
    else setPageText(String(page + 1));
  };

  /** Lock, Word and Print fold into one menu when the window is very narrow. */
  const [moreOpen, setMoreOpen] = useState(false);
  const more = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!moreOpen) return;
    const onDown = (event: PointerEvent) => {
      if (!more.current?.contains(event.target as Node)) setMoreOpen(false);
    };
    window.addEventListener("pointerdown", onDown, true);
    return () => window.removeEventListener("pointerdown", onDown, true);
  }, [moreOpen]);

  const percent = `${Math.round(zoom * 100)}%`;
  const selectValue =
    fit === "width" ? "fit-width" : fit === "page" ? "fit-page" : "custom";

  return (
    <div className={props.collapsed ? "toolbar collapsed" : "toolbar"}>
      <button
        className={props.sidebarOpen ? "tool active" : "tool"}
        onClick={props.onToggleSidebar}
        title="Show or hide the side panel (F4)"
      >
        <IconSidebar />
      </button>
      <button className={props.bookmarksOpen ? "tool bookmarks-button active" : "tool bookmarks-button"} onClick={props.onBookmarks} title="Bookmarks: the document's chapters">
        <IconBookmark />
      </button>
      <div className="tool-sep" />
      <button
        className="tool page-step"
        onClick={() => props.onPage(page - 1)}
        disabled={page <= 0}
        title="Previous page"
      >
        <IconUp />
      </button>
      <button
        className="tool page-step"
        onClick={() => props.onPage(page + 1)}
        disabled={page >= pageCount - 1}
        title="Next page"
      >
        <IconDown />
      </button>
      <input
        className="page-input"
        value={pageText}
        inputMode="numeric"
        aria-label="Page number"
        onChange={(e) => setPageText(e.target.value)}
        onFocus={(e) => e.target.select()}
        onBlur={commitPage}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            commitPage();
            (e.target as HTMLInputElement).blur();
          }
        }}
      />
      <span className="page-count">of {pageCount}</span>
      <div className="tool-sep" />
      <button
        className="tool zoom-step"
        onClick={() => props.onZoomStep(-1)}
        title="Zoom out (Ctrl+-)"
      >
        <IconMinus />
      </button>
      <select
        className="zoom-select"
        value={selectValue}
        aria-label="Zoom"
        onChange={(e) => {
          const v = e.target.value;
          if (v === "fit-width") props.onFit("width");
          else if (v === "fit-page") props.onFit("page");
          else if (v !== "custom") props.onZoom(Number(v));
        }}
      >
        <option value="custom" hidden>
          {percent}
        </option>
        <option value="fit-width">
          Fit width{fit === "width" ? ` (${percent})` : ""}
        </option>
        <option value="fit-page">
          Fit page{fit === "page" ? ` (${percent})` : ""}
        </option>
        {PRESETS.map((p) => (
          <option key={p} value={p}>
            {Math.round(p * 100)}%
          </option>
        ))}
      </select>
      <button
        className="tool zoom-step"
        onClick={() => props.onZoomStep(1)}
        title="Zoom in (Ctrl++)"
      >
        <IconPlus />
      </button>
      {props.children && <div className="tool-sep" />}
      {props.children}
      <div className="tool-sep" />
      <button
        className={props.editing ? "tool edit-button active" : "tool edit-button"}
        onClick={props.onEdit}
        aria-pressed={props.editing}
        title="Change, delete or add words in the PDF itself"
      >
        <IconEdit />
        <span>Edit PDF</span>
      </button>
      <button
        className={props.redacting ? "tool redact-button active" : "tool redact-button"}
        onClick={props.onRedact}
        aria-pressed={props.redacting}
        title="Black out words or pictures so they are removed from the PDF for good"
      >
        <IconBlackOut />
        <span>Black out</span>
      </button>
      <div className="tool-spacer" />
      {props.onReadText && (
        <button
          className={props.reading ? "tool read-button busy" : "tool read-button"}
          onClick={props.onReadText}
          disabled={!!props.reading}
          title="This is a scan. Read its text so it can be searched, copied and converted"
        >
          <IconReadText />
          <span>{props.reading ? `Reading ${props.reading}` : "Read text"}</span>
        </button>
      )}
      <div className="right-inline">
      <button className={props.locked ? "tool lock-button locked" : "tool lock-button"} onClick={props.onLock} title={props.locked ? "Protected with a password. Change or remove it" : "Protect with a password"}>
        <IconLock open={!props.locked} />
      </button>
      <button
        className="tool word-button"
        onClick={props.onWord}
        title="Save as a Word document"
      >
        <IconWord />
      </button>
      <button
        className="tool print-button"
        onClick={props.onPrint}
        title="Print (Ctrl+P)"
      >
        <IconPrint />
      </button>
      </div>
      <div className="more-menu" ref={more}>
        <button className={moreOpen ? "tool more-button active" : "tool more-button"} title="More" aria-expanded={moreOpen} onClick={() => setMoreOpen((o) => !o)}>
          <IconMore />
        </button>
        {moreOpen && (
          <div className="tools-popover right" role="menu" onClick={() => setMoreOpen(false)}>
            <button role="menuitem" className="menu-tool" onClick={props.onLock}>
              <IconLock open={!props.locked} />
              <span>{props.locked ? "Change or remove the password" : "Protect with a password"}</span>
            </button>
            <button role="menuitem" className="menu-tool" onClick={props.onWord}>
              <IconWord />
              <span>Save as a Word document</span>
            </button>
            <button role="menuitem" className="menu-tool" onClick={props.onPrint}>
              <IconPrint />
              <span>Print</span>
            </button>
          </div>
        )}
      </div>
      <button className="tool" onClick={props.onFind} title="Find (Ctrl+F)">
        <IconSearch />
      </button>
    </div>
  );
}
