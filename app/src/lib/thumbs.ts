// Small pictures of a document's first page, for the tiles on the Home screen.
// They are kept on this computer only, beside the list of recent files.
import { newTicket, type Backend, type DocInfo } from "../backend";

const KEY = "thumbs";
const MAX = 40;
const WIDTH = 200;

type Saved = Record<string, string>;

function read(): Saved {
  try {
    const raw = localStorage.getItem(KEY);
    const value = raw ? (JSON.parse(raw) as unknown) : {};
    return typeof value === "object" && value !== null ? (value as Saved) : {};
  } catch {
    return {};
  }
}

function write(all: Saved): void {
  // Oldest out first; if there is still no room, start again rather than fail.
  const keys = Object.keys(all);
  for (const key of keys.slice(0, Math.max(0, keys.length - MAX))) delete all[key];
  try {
    localStorage.setItem(KEY, JSON.stringify(all));
  } catch {
    try {
      localStorage.removeItem(KEY);
    } catch {
      // Pictures are a nicety.
    }
  }
}

export function savedThumb(path: string): string | null {
  return read()[path] ?? null;
}

export function forgetThumb(path: string): void {
  const all = read();
  if (path in all) {
    delete all[path];
    write(all);
  }
}

/** Draws the first page of an open document and keeps the picture for its tile. */
export async function makeThumb(backend: Backend, doc: DocInfo): Promise<string | null> {
  // A protected file's contents are not left lying about in a picture.
  if (doc.locked) {
    forgetThumb(doc.path);
    return null;
  }
  const size = doc.pages[0];
  if (!size) return null;
  const scale = WIDTH / size.w;
  const w = WIDTH;
  const h = Math.max(1, Math.min(400, Math.round(size.h * scale)));
  try {
    const buffer = await backend.renderTile({ doc: doc.id, page: 0, scale, x: 0, y: 0, w, h }, true, newTicket());
    const canvas = document.createElement("canvas");
    canvas.width = w;
    canvas.height = h;
    canvas.getContext("2d")!.putImageData(new ImageData(new Uint8ClampedArray(buffer), w, h), 0, 0);
    const url = canvas.toDataURL("image/jpeg", 0.72);
    canvas.width = 0;
    const all = read();
    delete all[doc.path];
    all[doc.path] = url;
    write(all);
    return url;
  } catch {
    return null;
  }
}

let queue: Promise<unknown> = Promise.resolve();
let wanted = false;

/** Pictures for files that are not open are only made while the Home screen is
 *  showing, so that work never competes with drawing a document being read. */
export function wantThumbs(on: boolean): void {
  wanted = on;
}

/** The picture for a file that is not open: the saved one, or one made by opening the
 *  file for a moment. One file at a time, so the Home screen never slows the app. */
export function thumbOf(backend: Backend, path: string): Promise<string | null> {
  const saved = savedThumb(path);
  if (saved) return Promise.resolve(saved);
  const next = queue.then(async () => {
    const again = savedThumb(path);
    if (again) return again;
    if (!wanted) return null;
    try {
      const doc = await backend.openDocument(path);
      try {
        return await makeThumb(backend, { ...doc, path });
      } finally {
        void backend.closeDocument(doc.id).catch(() => undefined);
      }
    } catch {
      return null; // Needs a password, has gone, or is not a PDF after all.
    }
  });
  queue = next.catch(() => undefined);
  return next;
}
