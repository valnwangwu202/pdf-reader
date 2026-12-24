import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { DocInfo, PageEdit } from "../backend";
import { clickSelection, dropTarget, movedPages, nudgeGap } from "../lib/pageMoves";
import type { PreviewCache } from "../viewer/previews";
import { IconDown, IconExtract, IconInsert, IconRotateLeft, IconRotateRight, IconTrash, IconUp } from "./icons";

const THUMB_WIDTH = 128;
const LABEL_HEIGHT = 22;
const GAP = 12;
/** How far the pointer travels before a press becomes a drag. */
const DRAG_START = 6;

interface Props {
  doc: DocInfo;
  previews: PreviewCache;
  currentPage: number;
  onSelect(page: number): void;
  /** Changes the pages. Resolves to true when the change was made. */
  onEdit(edit: PageEdit): Promise<boolean>;
  /** Saves the given pages as a new file. */
  onExtract(pages: number[]): void;
  /** Adds the pages of another file before page `at`. */
  onInsert(at: number): void;
}

interface Drag {
  page: number;
  startY: number;
  active: boolean;
  gap: number;
}

/**
 * A scrolling strip of page miniatures, with the tools for rearranging pages.
 * Only the miniatures near the viewport exist in the DOM.
 */
export function Thumbnails({ doc, previews, currentPage, onSelect, onEdit, onExtract, onInsert }: Props) {
  const scroller = useRef<HTMLDivElement>(null);
  const [range, setRange] = useState<[number, number]>([0, 12]);
  const [selected, setSelected] = useState<ReadonlySet<number>>(new Set());
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [dropGap, setDropGap] = useState<number | null>(null);
  const anchor = useRef<number | null>(null);
  const drag = useRef<Drag | null>(null);

  const { tops, heights, total } = useMemo(() => {
    const heights = doc.pages.map((p) => Math.round((THUMB_WIDTH * p.h) / p.w));
    const tops: number[] = [];
    let y = GAP;
    for (const h of heights) {
      tops.push(y);
      y += h + LABEL_HEIGHT + GAP;
    }
    return { tops, heights, total: y };
  }, [doc]);

  const measure = () => {
    const el = scroller.current;
    if (!el) return;
    const top = el.scrollTop - 400;
    const bottom = el.scrollTop + el.clientHeight + 400;
    let first = 0;
    while (first < tops.length - 1 && tops[first + 1]! < top) first++;
    let last = first;
    while (last < tops.length - 1 && tops[last + 1]! < bottom) last++;
    setRange((old) => (old[0] === first && old[1] === last ? old : [first, last]));
  };

  useLayoutEffect(measure, [tops]);

  // Keep the current page's thumbnail in view as the reader moves through the document.
  useEffect(() => {
    const el = scroller.current;
    if (!el || el.clientHeight === 0) return;
    const top = tops[currentPage] ?? 0;
    const bottom = top + (heights[currentPage] ?? 0) + LABEL_HEIGHT;
    if (top < el.scrollTop || bottom > el.scrollTop + el.clientHeight) {
      el.scrollTop = Math.max(0, top - el.clientHeight / 3);
    }
  }, [currentPage, tops, heights]);

  // The tools act on the ticked pages, or on the page being read when none are ticked.
  const targets = useMemo(() => {
    const picked = [...selected].filter((p) => p < doc.pageCount).sort((a, b) => a - b);
    return picked.length > 0 ? picked : [Math.min(currentPage, doc.pageCount - 1)];
  }, [selected, currentPage, doc.pageCount]);

  const run = async (edit: PageEdit, after: number[]) => {
    if (busy) return;
    setBusy(true);
    setConfirming(false);
    try {
      if (await onEdit(edit)) {
        setSelected(new Set(after));
        anchor.current = after[0] ?? null;
      }
    } finally {
      setBusy(false);
    }
  };

  const moveTo = (pages: number[], gap: number | null) => {
    if (gap === null) return;
    const to = dropTarget(pages, gap);
    if (to === null) return;
    const sorted = [...pages].sort((a, b) => a - b);
    void run({ op: "move", pages: sorted, to }, movedPages(sorted, to));
  };

  /** The gap between miniatures nearest to a height in the strip. */
  const gapAt = (y: number): number => {
    for (let page = 0; page < tops.length; page++) {
      if (y < tops[page]! + (heights[page]! + LABEL_HEIGHT) / 2) return page;
    }
    return tops.length;
  };

  const onPointerDown = (event: React.PointerEvent, page: number) => {
    if (event.button !== 0 || busy) return;
    // A finger scrolls the strip instead; its taps still choose pages.
    if (event.pointerType !== "mouse") return void (drag.current = null);
    drag.current = { page, startY: event.clientY, active: false, gap: page };
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  };

  const onPointerMove = (event: React.PointerEvent) => {
    const state = drag.current;
    const el = scroller.current;
    if (!state || !el) return;
    if (!state.active && Math.abs(event.clientY - state.startY) < DRAG_START) return;
    if (!state.active) {
      state.active = true;
      // Dragging a page that is not ticked moves just that page.
      if (!selected.has(state.page)) {
        setSelected(new Set([state.page]));
        anchor.current = state.page;
      }
    }
    const box = el.getBoundingClientRect();
    // Near the top or bottom edge, scroll so far-away pages can be reached.
    if (event.clientY < box.top + 30) el.scrollTop -= 14;
    else if (event.clientY > box.bottom - 30) el.scrollTop += 14;
    state.gap = gapAt(event.clientY - box.top + el.scrollTop);
    setDropGap(state.gap);
  };

  const onPointerUp = (event: React.PointerEvent, page: number) => {
    const state = drag.current;
    drag.current = null;
    setDropGap(null);
    if (!state) return;
    if (state.active) {
      const pages = selected.has(state.page) ? [...selected] : [state.page];
      moveTo(pages, state.gap);
      return;
    }
    // A plain click: choose the page and show it.
    const next = clickSelection(selected, anchor.current, page, event.ctrlKey || event.metaKey, event.shiftKey);
    if (!event.shiftKey) anchor.current = page;
    setSelected(next);
    setConfirming(false);
    if (!event.ctrlKey && !event.metaKey && !event.shiftKey) onSelect(page);
  };

  const items = [];
  for (let page = range[0]; page <= range[1] && page < doc.pageCount; page++) {
    const classes = ["thumb"];
    if (page === currentPage) classes.push("current");
    if (selected.has(page)) classes.push("selected");
    items.push(
      <button
        key={page}
        className={classes.join(" ")}
        style={{ top: tops[page], height: heights[page]! + LABEL_HEIGHT }}
        data-page={page}
        aria-pressed={selected.has(page)}
        onPointerDown={(e) => onPointerDown(e, page)}
        onPointerMove={onPointerMove}
        onPointerUp={(e) => onPointerUp(e, page)}
        onPointerCancel={() => {
          drag.current = null;
          setDropGap(null);
        }}
        onClick={(e) => {
          // Pointer presses are handled above; this is for the keyboard and screen readers.
          if (e.detail !== 0) return;
          setSelected(clickSelection(selected, anchor.current, page, e.ctrlKey, e.shiftKey));
          anchor.current = page;
          onSelect(page);
        }}
        title={`Page ${page + 1}`}
      >
        <Thumb page={page} previews={previews} width={THUMB_WIDTH} height={heights[page]!} />
        <span className="thumb-label">{page + 1}</span>
      </button>,
    );
  }

  const lineTop = dropGap === null ? null : dropGap >= tops.length ? total - GAP / 2 : tops[dropGap]! - GAP / 2;
  const count = targets.length;
  const what = count === 1 ? `page ${targets[0]! + 1}` : `${count} pages`;
  const canDelete = count < doc.pageCount;
  const up = nudgeGap(targets, -1, doc.pageCount);
  const down = nudgeGap(targets, 1, doc.pageCount);

  return (
    <>
      {confirming ? (
        <div className="page-tools confirm" role="alertdialog" aria-label="Delete pages">
          <span>Delete {what}?</span>
          <button className="danger" data-action="confirm-delete" disabled={busy} onClick={() => void run({ op: "delete", pages: targets }, [])}>
            Delete
          </button>
          <button onClick={() => setConfirming(false)}>Cancel</button>
        </div>
      ) : (
        <div className="page-tools" role="toolbar" aria-label="Page tools">
          <button className="tool" disabled={busy} data-action="rotate-left" title={`Turn ${what} left`} onClick={() => void run({ op: "rotate", pages: targets, turns: -1 }, [...selected])}>
            <IconRotateLeft />
          </button>
          <button className="tool" disabled={busy} data-action="rotate-right" title={`Turn ${what} right`} onClick={() => void run({ op: "rotate", pages: targets, turns: 1 }, [...selected])}>
            <IconRotateRight />
          </button>
          <button className="tool" disabled={busy || up === null} data-action="move-up" title={`Move ${what} up`} onClick={() => moveTo(targets, up)}>
            <IconUp />
          </button>
          <button className="tool" disabled={busy || down === null} data-action="move-down" title={`Move ${what} down`} onClick={() => moveTo(targets, down)}>
            <IconDown />
          </button>
          <button
            className="tool"
            data-action="delete"
            disabled={busy || !canDelete}
            title={canDelete ? `Delete ${what}` : "A document needs at least one page"}
            onClick={() => setConfirming(true)}
          >
            <IconTrash />
          </button>
          <button className="tool" disabled={busy} data-action="extract" title={`Save ${what} as a new PDF`} onClick={() => onExtract(targets)}>
            <IconExtract />
          </button>
          <button
            className="tool"
            disabled={busy}
            title={`Add pages from another PDF after page ${targets[count - 1]! + 1}`}
            onClick={() => onInsert(targets[count - 1]! + 1)}
          >
            <IconInsert />
          </button>
        </div>
      )}
      <div className="thumbs" ref={scroller} onScroll={measure}>
        <div style={{ height: total, position: "relative" }}>
          {items}
          {lineTop !== null && <div className="drop-line" style={{ top: lineTop }} />}
        </div>
      </div>
    </>
  );
}

function Thumb({ page, previews, width, height }: { page: number; previews: PreviewCache; width: number; height: number }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  // Bumped when the page changes (an annotation was added), to fetch a fresh picture.
  const [version, setVersion] = useState(0);
  useEffect(() => previews.onInvalidate((changed) => changed === page && setVersion((v) => v + 1)), [page, previews]);
  useEffect(() => {
    let alive = true;
    void previews
      .get(page, true)
      .then((image) => {
        const target = canvas.current;
        if (!alive || !target) return;
        target.width = image.width;
        target.height = image.height;
        target.getContext("2d")!.drawImage(image, 0, 0);
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, [page, previews, version]);
  return <canvas ref={canvas} className="thumb-image" style={{ width, height }} />;
}
