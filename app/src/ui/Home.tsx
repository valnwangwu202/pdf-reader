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
          <p className="home-hello">{greeting()}</p>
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

function greeting(): string {
  const hour = new Date().getHours();
  return hour < 5 ? "Good evening" : hour < 12 ? "Good morning" : hour < 18 ? "Good afternoon" : "Good evening";
}

/** The fan of pages from the logo, as a faint ornament. */
function Fan() {
  const blades = [14, 36, 54, 72, 90, 108, 126, 144, 166];
  return (
    <svg className="home-fan" viewBox="0 0 100 100" aria-hidden="true">
      {blades.map((a) => {
        const r = (a * Math.PI) / 180;
        const len = 48;
        const [tx, ty] = [50 - len * Math.cos(r), 84 - len * Math.sin(r)];
        const bend = 0.3 * Math.abs(Math.cos(r)) + 0.06;
        const [nx, ny] = [-(ty - 84), tx - 50];
        const up = ny < 0 ? 1 : -1;
        const [cx, cy] = [(50 + tx) / 2 + up * nx * bend, (84 + ty) / 2 + up * ny * bend];
        return <path key={a} d={`M50 84Q${cx} ${cy} ${tx} ${ty}Q${cx} ${cy - 5} 50 78z`} fill="#fff" />;
      })}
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
