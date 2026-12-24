import { useRef, useState } from "react";
import type { Backend, DocInfo } from "../backend";
import { describeError } from "../backend";
import { parsePageRange } from "../lib/printRange";
import { printPages, type PrintJob } from "../print";

interface Props {
  doc: DocInfo;
  backend: Backend;
  currentPage: number;
  onClose(): void;
}

type Choice = "all" | "current" | "range";

export function PrintDialog({ doc, backend, currentPage, onClose }: Props) {
  const [choice, setChoice] = useState<Choice>("all");
  const [range, setRange] = useState("");
  const [progress, setProgress] = useState<{ done: number; total: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const job = useRef<PrintJob | null>(null);

  const pages =
    choice === "all" ? Array.from({ length: doc.pageCount }, (_, i) => i) : choice === "current" ? [currentPage] : parsePageRange(range, doc.pageCount);

  const start = () => {
    if (!pages) return;
    setError(null);
    setProgress({ done: 0, total: pages.length });
    const running = printPages(doc, backend, pages, (done, total) => setProgress({ done, total }));
    job.current = running;
    running.done.then(
      () => onClose(),
      (e) => {
        setProgress(null);
        setError(describeError(e));
      },
    );
  };

  const cancel = () => {
    job.current?.cancel();
    onClose();
  };

  return (
    <div className="modal-backdrop" onKeyDown={(e) => e.key === "Escape" && cancel()}>
      <form
        className="modal print-dialog"
        onSubmit={(e) => {
          e.preventDefault();
          if (!progress) start();
        }}
      >
        <h2>Print</h2>
        {progress ? (
          <>
            <p className="print-progress">
              Preparing page {Math.min(progress.done + 1, progress.total)} of {progress.total}…
            </p>
            <progress value={progress.done} max={progress.total} />
          </>
        ) : (
          <>
            <label className="print-choice">
              <input type="radio" name="pages" checked={choice === "all"} onChange={() => setChoice("all")} autoFocus />
              All {doc.pageCount} pages
            </label>
            <label className="print-choice">
              <input type="radio" name="pages" checked={choice === "current"} onChange={() => setChoice("current")} />
              Current page ({currentPage + 1})
            </label>
            <label className="print-choice">
              <input type="radio" name="pages" checked={choice === "range"} onChange={() => setChoice("range")} />
              Pages
              <input
                type="text"
                className="print-range"
                value={range}
                placeholder="for example 1-3, 7"
                aria-label="Pages to print"
                onFocus={() => setChoice("range")}
                onChange={(e) => setRange(e.target.value)}
              />
            </label>
            {choice === "range" && range.trim() !== "" && !pages && <p className="modal-error">Enter pages between 1 and {doc.pageCount}, like 1-3, 7.</p>}
            {error && <p className="modal-error">{error}</p>}
            <p className="print-note">Paper size, printer and copies are chosen in the next window.</p>
          </>
        )}
        <div className="modal-actions">
          <button type="button" onClick={cancel}>
            Cancel
          </button>
          {!progress && (
            <button type="submit" className="primary" disabled={!pages}>
              Print
            </button>
          )}
        </div>
      </form>
    </div>
  );
}
