// Printing: each page is drawn to an image at print resolution, laid out one per
// sheet in a container that only shows when printing, and handed to the system
// print dialog. Nothing leaves the computer.
import { newTicket, type Backend, type DocInfo } from "./backend";

// What office printers put on paper; lower looks soft, above all in fine lines and notes.
const PRINT_DPI = 300;
const MAX_EDGE = 4096;

export interface PrintJob {
  /** Resolves once the print dialog has been shown; false if cancelled first. */
  done: Promise<boolean>;
  cancel(): void;
}

function toBlob(canvas: HTMLCanvasElement): Promise<Blob> {
  return new Promise((resolve, reject) => canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("could not encode the page"))), "image/png"));
}

export function printPages(doc: DocInfo, backend: Backend, pages: number[], onProgress: (done: number, total: number) => void): PrintJob {
  let cancelled = false;
  let ticket: number | null = null;
  const urls: string[] = [];
  const root = document.createElement("div");
  root.id = "print-root";

  const cleanUp = () => {
    root.remove();
    for (const url of urls) URL.revokeObjectURL(url);
    urls.length = 0;
  };

  const run = async (): Promise<boolean> => {
    const canvas = document.createElement("canvas");
    let firstWide = false;
    for (let i = 0; i < pages.length; i++) {
      if (cancelled) return false;
      onProgress(i, pages.length);
      const page = pages[i]!;
      const size = doc.pages[page]!;
      const scale = Math.min(PRINT_DPI / 72, MAX_EDGE / size.w, MAX_EDGE / size.h);
      const w = Math.max(1, Math.round(size.w * scale));
      const h = Math.max(1, Math.round(size.h * scale));
      ticket = newTicket();
      const buffer = await backend.renderTile({ doc: doc.id, page, scale, x: 0, y: 0, w, h }, true, ticket);
      ticket = null;
      if (cancelled) return false;
      canvas.width = w;
      canvas.height = h;
      canvas.getContext("2d")!.putImageData(new ImageData(new Uint8ClampedArray(buffer), w, h), 0, 0);
      const url = URL.createObjectURL(await toBlob(canvas));
      urls.push(url);

      const sheet = document.createElement("div");
      const wide = size.w > size.h;
      if (i === 0) firstWide = wide;
      sheet.className = `print-sheet${wide ? " wide" : ""}${wide !== firstWide ? " turned" : ""}`;
      const img = new Image();
      img.src = url;
      img.alt = `Page ${page + 1}`;
      sheet.appendChild(img);
      root.appendChild(sheet);
      await img.decode().catch(() => undefined);
    }
    canvas.width = 0;
    if (cancelled) return false;
    onProgress(pages.length, pages.length);
    document.body.appendChild(root);
    window.addEventListener("afterprint", cleanUp, { once: true });
    // Let the dialog close its progress message before the print dialog blocks the page.
    await new Promise((resolve) => setTimeout(resolve, 50));
    window.print();
    return true;
  };

  const done = run().catch((error) => {
    cleanUp();
    if (cancelled) return false;
    throw error;
  });
  void done.then((printed) => {
    if (!printed) cleanUp();
  });

  return {
    done,
    cancel() {
      cancelled = true;
      if (ticket !== null) backend.cancel([ticket]);
    },
  };
}
