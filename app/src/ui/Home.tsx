import { useEffect, useState } from "react";
import type { Backend } from "../backend";
import { fileName, folderName } from "../lib/storage";
import { thumbOf, wantThumbs } from "../lib/thumbs";
import logo from "../assets/logo.svg";
import { IconClose, IconLock, IconOpen } from "./icons";

interface Props {
  backend: Backend;
  /** Files opened before, newest first. */
  recent: string[];
  /** Paths of the documents open in tabs right now. */
  open: string[];
  onOpen(path: string): void;
  onChoose(): void;
  /** Take a file out of the history. The file itself is not touched. */
  onRemove(path: string): void;
}

/** The first screen: open a file, carry on with a recent one, or pick up a new arrival. */
export function Home({ backend, recent, open, onOpen, onChoose, onRemove }: Props) {
  const [suggested, setSuggested] = useState<string[]>([]);
  useEffect(() => {
    wantThumbs(true);
    return () => wantThumbs(false);
  }, []);
  useEffect(() => {
    let live = true;
    void backend
      .suggestedFiles()
      .then((found) => live && setSuggested(found.map((f) => f.path)))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [backend]);

  const fresh = suggested.filter((path) => !recent.includes(path)).slice(0, 8);
  return (
    <div className="welcome home">
      <header className="home-hero">
        <Fan />
        <img className="home-logo" src={logo} alt="" width={76} height={76} />
        <div className="home-words">
          <h1>Inkwell</h1>
          <p>Open a PDF to get started, or drop one anywhere on this window.</p>
        </div>
        <button className="primary" onClick={onChoose}>
          <IconOpen /> Open a PDF
        </button>
      </header>
      {recent.length === 0 && fresh.length === 0 && <p className="home-empty">The files you open will be kept here, ready to pick up where you left off.</p>}
      {recent.length > 0 && (
        <section className="recent">
          <h2>Continue reading</h2>
          <div className="tiles">
            {recent.map((path) => (
              <Tile key={path} backend={backend} path={path} isOpen={open.includes(path)} onOpen={onOpen} onRemove={onRemove} />
            ))}
          </div>
        </section>
      )}
      {fresh.length > 0 && (
        <section className="recent suggested">
          <h2>New on this computer</h2>
          <p className="tiles-note">The newest PDFs in your Downloads, Documents and Desktop.</p>
          <div className="tiles">
            {fresh.map((path) => (
              <Tile key={path} backend={backend} path={path} isOpen={false} onOpen={onOpen} />
            ))}
          </div>
        </section>
      )}
    </div>
  );
}

/** A few loose sheets of paper, as a faint ornament in the corner of the panel. */
function Fan() {
  const sheet = (x: number, y: number, turn: number) => (
    <g transform={`translate(${x} ${y}) rotate(${turn})`} fill="none" stroke="#fff" strokeWidth="1.6" strokeLinejoin="round" strokeLinecap="round">
      <path d="M0 0h30l12 12v46H0z" fill="rgba(255,255,255,0.10)" />
      <path d="M30 0v12h12" />
      <path d="M8 22h26M8 30h26M8 38h26M8 46h16" strokeWidth="1.3" />
    </g>
  );
  return (
    <svg className="home-fan" viewBox="0 0 120 100" aria-hidden="true">
      {sheet(14, 30, -14)}
      {sheet(44, 16, 2)}
      {sheet(76, 26, 16)}
    </svg>
  );
}

function Tile({ backend, path, isOpen, onOpen, onRemove }: { backend: Backend; path: string; isOpen: boolean; onOpen(path: string): void; onRemove?(path: string): void }) {
  const [picture, setPicture] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    void thumbOf(backend, path).then((url) => live && setPicture(url));
    return () => {
      live = false;
    };
  }, [backend, path]);
  return (
    <div className="tile">
      <button className="recent-item tile-open" onClick={() => onOpen(path)} title={path}>
        <span className="tile-picture">{picture ? <img src={picture} alt="" draggable={false} /> : <IconLock />}</span>
        <span className="recent-name">{fileName(path)}</span>
        <span className="recent-folder">{isOpen ? "Open now" : folderName(path)}</span>
      </button>
      {onRemove && (
        <button className="tile-remove" title="Remove from history (the file is not deleted)" aria-label={`Remove ${fileName(path)} from history`} onClick={() => onRemove(path)}>
          <IconClose />
        </button>
      )}
    </div>
  );
}
