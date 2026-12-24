// Runs a document search and tracks which match is current.
import { useCallback, useEffect, useRef, useState } from "react";
import { newTicket, type Backend, type DocInfo, type SearchHit, type SearchOptions } from "../backend";
import type { FindState } from "./FindBar";

export interface Find {
  state: FindState;
  /** Matches grouped by page, for highlighting. */
  hitsByPage: Map<number, SearchHit[]>;
  currentHit: SearchHit | null;
  setQuery(query: string): void;
  setOptions(options: SearchOptions): void;
  step(direction: 1 | -1): void;
  clear(): void;
}

function compareHits(a: SearchHit, b: SearchHit): number {
  if (a.page !== b.page) return a.page - b.page;
  const ra = a.rects[0];
  const rb = b.rects[0];
  if (!ra || !rb) return 0;
  return ra.y !== rb.y ? ra.y - rb.y : ra.x - rb.x;
}

export function useFind(doc: DocInfo, backend: Backend, getCurrentPage: () => number): Find {
  const [query, setQueryState] = useState("");
  const [options, setOptionsState] = useState<SearchOptions>({ matchCase: false, wholeWord: false });
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [current, setCurrent] = useState<SearchHit | null>(null);
  const [searching, setSearching] = useState(false);
  const ticket = useRef<number | null>(null);
  const currentRef = useRef<SearchHit | null>(null);
  currentRef.current = current;

  const stop = useCallback(() => {
    if (ticket.current !== null) {
      backend.cancel([ticket.current]);
      ticket.current = null;
    }
  }, [backend]);

  // Restart the search shortly after the query or options settle.
  useEffect(() => {
    stop();
    setHits([]);
    setCurrent(null);
    const text = query.trim();
    if (!text) {
      setSearching(false);
      return;
    }
    setSearching(true);
    const timer = window.setTimeout(() => {
      const mine = newTicket();
      ticket.current = mine;
      const startPage = getCurrentPage();
      backend
        .search(
          doc.id,
          doc.pageCount,
          startPage,
          text,
          options,
          mine,
          (found) => {
            if (ticket.current !== mine) return;
            setHits((old) => [...old, ...found].sort(compareHits));
            // The first results to arrive are the nearest ones after where the reader is.
            if (!currentRef.current) {
              currentRef.current = found[0] ?? null;
              setCurrent(currentRef.current);
            }
          },
          () => undefined,
        )
        .catch(() => undefined)
        .finally(() => {
          if (ticket.current === mine) {
            ticket.current = null;
            setSearching(false);
          }
        });
    }, 180);
    return () => window.clearTimeout(timer);
    // getCurrentPage is read when the search starts; it must not restart the search.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [query, options, doc, backend, stop]);

  useEffect(() => stop, [stop]);

  const step = useCallback(
    (direction: 1 | -1) => {
      if (hits.length === 0) return;
      const index = current ? hits.indexOf(current) : -1;
      const next = hits[(index + direction + hits.length) % hits.length]!;
      setCurrent(next);
    },
    [hits, current],
  );

  const hitsByPage = new Map<number, SearchHit[]>();
  for (const hit of hits) {
    const list = hitsByPage.get(hit.page);
    if (list) list.push(hit);
    else hitsByPage.set(hit.page, [hit]);
  }

  return {
    state: { query, options, total: hits.length, current: current ? hits.indexOf(current) + 1 : 0, searching },
    hitsByPage,
    currentHit: current,
    setQuery: setQueryState,
    setOptions: setOptionsState,
    step,
    clear: () => setQueryState(""),
  };
}
