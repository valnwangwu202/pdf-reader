import { useEffect, useSyncExternalStore } from "react";
import { kindName } from "../annotations/palette";
import type { AnnotationStore } from "../annotations/store";

interface Props {
  store: AnnotationStore;
  selectedId: string | null;
  onSelect(id: string): void;
}

/** Every annotation in the document, in reading order. */
export function Comments({ store, selectedId, onSelect }: Props) {
  const snapshot = useSyncExternalStore(store.subscribe, store.getSnapshot);
  useEffect(() => {
    void store.loadAll();
  }, [store]);

  const entries = store.all();
  if (entries.length === 0) {
    return <div className="comments empty">{snapshot.complete ? "No annotations yet. Pick a tool in the toolbar to add one." : "Looking for annotations…"}</div>;
  }

  let lastPage = -1;
  return (
    <div className="comments">
      {entries.map(({ page, annotation }) => {
        const heading = page !== lastPage;
        lastPage = page;
        return (
          <div key={annotation.id}>
            {heading && <div className="comments-page">Page {page + 1}</div>}
            <button className={annotation.id === selectedId ? "comment current" : "comment"} data-id={annotation.id} onClick={() => onSelect(annotation.id)}>
              <span className="comment-dot" style={{ background: annotation.color }} />
              <span className="comment-body">
                <span className="comment-kind">
                  {kindName(annotation.kind)}
                  {annotation.author ? ` · ${annotation.author}` : ""}
                </span>
                {annotation.contents && <span className="comment-text">{annotation.contents}</span>}
              </span>
            </button>
          </div>
        );
      })}
      {!snapshot.complete && <div className="comments-loading">Reading the rest of the document…</div>}
    </div>
  );
}
