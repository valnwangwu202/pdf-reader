import { useEffect, useState } from "react";
import { describeError, type Backend, type DocInfo, type OutlineItem } from "../backend";
import { IconChevron } from "./icons";

interface Props {
  doc: DocInfo;
  backend: Backend;
  onNavigate(item: OutlineItem): void;
}

/** The document's bookmarks as a collapsible tree. */
export function Outline({ doc, backend, onNavigate }: Props) {
  const [items, setItems] = useState<OutlineItem[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    backend
      .outline(doc.id)
      .then((result) => alive && setItems(result))
      .catch((e) => alive && setError(describeError(e)));
    return () => {
      alive = false;
    };
  }, [doc, backend]);

  if (error) return <div className="panel-note">{error}</div>;
  if (!items) return <div className="panel-note">Loading…</div>;
  if (items.length === 0) return <div className="panel-note">This document has no bookmarks.</div>;
  return (
    <div className="outline" role="tree">
      {items.map((item, i) => (
        <Node key={i} item={item} depth={0} onNavigate={onNavigate} />
      ))}
    </div>
  );
}

function Node({ item, depth, onNavigate }: { item: OutlineItem; depth: number; onNavigate(item: OutlineItem): void }) {
  const [open, setOpen] = useState(depth === 0 && item.children.length <= 12);
  const hasChildren = item.children.length > 0;
  return (
    <div role="treeitem" aria-expanded={hasChildren ? open : undefined}>
      <div className="outline-row" style={{ paddingLeft: 6 + depth * 14 }}>
        {hasChildren ? (
          <button className="outline-toggle" onClick={() => setOpen(!open)} aria-label={open ? "Collapse" : "Expand"}>
            <IconChevron open={open} />
          </button>
        ) : (
          <span className="outline-toggle" />
        )}
        <button className="outline-title" onClick={() => onNavigate(item)} title={item.title}>
          {item.title || "(untitled)"}
        </button>
      </div>
      {open && item.children.map((child, i) => <Node key={i} item={child} depth={depth + 1} onNavigate={onNavigate} />)}
    </div>
  );
}
