import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { DocInfo } from "../backend";
import type { PreviewCache } from "../viewer/previews";

const THUMB_WIDTH = 128;
const LABEL_HEIGHT = 22;
const GAP = 12;

interface Props {
  doc: DocInfo;
  previews: PreviewCache;
  currentPage: number;
  onSelect(page: number): void;
}

/** A scrolling strip of page miniatures. Only those near the viewport exist in the DOM. */
export function Thumbnails({ doc, previews, currentPage, onSelect }: Props) {
  const scroller = useRef<HTMLDivElement>(null);
  const [range, setRange] = useState<[number, number]>([0, 12]);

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

  const items = [];
  for (let page = range[0]; page <= range[1] && page < doc.pageCount; page++) {
    items.push(
      <button
        key={page}
        className={page === currentPage ? "thumb current" : "thumb"}
        style={{ top: tops[page], height: heights[page]! + LABEL_HEIGHT }}
        onClick={() => onSelect(page)}
        title={`Page ${page + 1}`}
      >
        <Thumb page={page} previews={previews} width={THUMB_WIDTH} height={heights[page]!} />
        <span className="thumb-label">{page + 1}</span>
      </button>,
    );
  }

  return (
    <div className="thumbs" ref={scroller} onScroll={measure}>
      <div style={{ height: total, position: "relative" }}>{items}</div>
    </div>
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
