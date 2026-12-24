import { useEffect, useRef } from "react";
import type { SearchOptions } from "../backend";
import { IconClose, IconDown, IconUp } from "./icons";

export interface FindState {
  query: string;
  options: SearchOptions;
  /** Number of matches found so far. */
  total: number;
  /** One-based position of the current match, or 0 when there is none. */
  current: number;
  searching: boolean;
}

interface Props {
  state: FindState;
  focusSignal: number;
  onQuery(query: string): void;
  onOptions(options: SearchOptions): void;
  onStep(direction: 1 | -1): void;
  onClose(): void;
}

export function FindBar({ state, focusSignal, onQuery, onOptions, onStep, onClose }: Props) {
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    input.current?.focus();
    input.current?.select();
  }, [focusSignal]);

  let status = "";
  if (state.query.trim()) {
    if (state.total > 0) status = `${state.current} of ${state.total}${state.searching ? "+" : ""}`;
    else status = state.searching ? "Searching…" : "No matches";
  }

  return (
    <div
      className="findbar"
      role="search"
      onKeyDown={(e) => {
        // Escape closes the bar wherever the focus is inside it (a tick box, a button).
        if (e.key === "Escape") {
          e.preventDefault();
          onClose();
        }
      }}
    >
      <input
        ref={input}
        type="text"
        value={state.query}
        placeholder="Find in document"
        spellCheck={false}
        onChange={(e) => onQuery(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            onStep(e.shiftKey ? -1 : 1);
          }
        }}
      />
      <span className={state.total === 0 && !state.searching && state.query.trim() ? "find-status none" : "find-status"}>{status}</span>
      <button className="tool" onClick={() => onStep(-1)} disabled={state.total === 0} title="Previous match (Shift+Enter)">
        <IconUp />
      </button>
      <button className="tool" onClick={() => onStep(1)} disabled={state.total === 0} title="Next match (Enter)">
        <IconDown />
      </button>
      <label className="find-option" title="Match upper and lower case exactly">
        <input type="checkbox" checked={state.options.matchCase} onChange={(e) => onOptions({ ...state.options, matchCase: e.target.checked })} />
        Match case
      </label>
      <label className="find-option" title="Only match whole words">
        <input type="checkbox" checked={state.options.wholeWord} onChange={(e) => onOptions({ ...state.options, wholeWord: e.target.checked })} />
        Whole words
      </label>
      <button className="tool" onClick={onClose} title="Close (Esc)">
        <IconClose />
      </button>
    </div>
  );
}
