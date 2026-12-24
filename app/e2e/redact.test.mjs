// End-to-end test for Black out: mark areas, confirm, and check that what was under
// them has left the document and the saved file.
// Run with: npm run e2e
import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, describe, it } from "node:test";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { inflateSync } from "node:zlib";
import { App, startDriver, stopDriver } from "./driver.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..");
const exe = process.env.PDF_READER_EXE ?? join(root, "target", "debug", process.platform === "win32" ? "pdf-reader.exe" : "pdf-reader");
const shots = join(here, "screenshots");
mkdirSync(shots, { recursive: true });

const work = mkdtempSync(join(tmpdir(), "pdf-reader-e2e-"));
const file = join(work, "redact.pdf");
copyFileSync(join(root, "tests", "fixtures", "basic.pdf"), file);
const shot = async (app, name) => writeFileSync(join(shots, `${name}.png`), await app.screenshot());

const A4_WIDTH = 595.2756;

/** Viewport coordinates of a point given in points on a page. */
function pagePoint(app, page, xPt, yPt) {
  return app.run(
    `const r = document.querySelector('.page[data-page="' + arguments[0] + '"]').getBoundingClientRect();
     const s = r.width / ${A4_WIDTH};
     return { x: r.left + arguments[1] * s, y: r.top + arguments[2] * s };`,
    page,
    xPt,
    yPt,
  );
}

/** The colour drawn at a point on a page, read from the sharp tiles; null while they are loading. */
function colorAt(app, page, xPt, yPt) {
  return app.run(
    `const el = document.querySelector('.page[data-page="' + arguments[0] + '"]');
     if (!el || el.querySelector('.page-tiles.stale')) return null;
     const r = el.getBoundingClientRect();
     const s = r.width / ${A4_WIDTH};
     const cx = r.left + arguments[1] * s, cy = r.top + arguments[2] * s;
     for (const c of el.querySelectorAll('.page-tiles canvas.tile')) {
       const b = c.getBoundingClientRect();
       if (cx >= b.left && cx < b.right && cy >= b.top && cy < b.bottom) {
         const d = c.getContext('2d').getImageData(Math.floor((cx - b.left) * c.width / b.width), Math.floor((cy - b.top) * c.height / b.height), 1, 1).data;
         return [d[0], d[1], d[2]];
       }
     }
     return null;`,
    page,
    xPt,
    yPt,
  );
}

/** Everything written in a PDF file: the file itself and each of its packed parts, unpacked. */
function everythingIn(path) {
  const bytes = readFileSync(path);
  const parts = [bytes.toString("latin1")];
  let at = 0;
  for (;;) {
    const start = bytes.indexOf("stream", at);
    if (start < 0) break;
    let body = start + 6;
    while (bytes[body] === 13 || bytes[body] === 10) body++;
    const end = bytes.indexOf("endstream", body);
    if (end < 0) break;
    try {
      parts.push(inflateSync(bytes.subarray(body, end)).toString("latin1"));
    } catch {
      // Not packed this way; the plain bytes are already in the list.
    }
    at = end + 9;
  }
  return parts;
}
/** Whether a word is written in there, plainly or in the two-digit codes PDFium writes text in. */
const holds = (parts, word) => {
  const coded = [...word].map((c) => c.charCodeAt(0).toString(16).padStart(2, "0")).join("");
  return parts.some((p) => p.includes(word) || p.toLowerCase().includes(coded));
};

before(startDriver);
after(stopDriver);

describe("blacking out parts of a PDF", () => {
  let app;
  const pageText = () => app.runAsync(`return (await window.__backend.pageText(window.__doc.id, 0)).text`);
  const marks = () => app.run(`return document.querySelectorAll('.redact-mark:not(.drafting)').length`);
  const barText = () => app.run(`return document.querySelector('.redact-bar')?.textContent ?? null`);
  /** Drags a box on page 1 between two points given in points. */
  const box = async (x1, y1, x2, y2) => app.drag(await pagePoint(app, 0, x1, y1), await pagePoint(app, 0, x2, y2));

  before(async () => {
    app = await App.launch(exe, [file]);
    await app.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0`, { what: "first tiles" });
    await app.waitFor(`return !!window.__annotations`);
    await app.run(`window.__viewer.setFit('page')`);
    await app.waitFor(`const p = document.querySelector('.page[data-page="0"]'); return !!p && !p.querySelector('.page-tiles.stale') && p.querySelectorAll('canvas.tile').length > 0`, { what: "page redrawn to fit" });
  });
  after(() => app?.quit());

  it("offers Black out in the toolbar and explains what to do", async () => {
    assert.equal(await barText(), null);
    assert.match(await app.run(`return document.querySelector('.redact-button').title`), /Black out words or pictures so they are removed from the PDF for good/);
    await app.click(".redact-button");
    assert.equal(await app.run(`return window.__viewer.getTool()`), "redact");
    assert.equal(await app.run(`return document.querySelector('.viewer').classList.contains('redacting')`), true);
    assert.match(await barText(), /Drag a box over what should go/);
    assert.equal(await app.run(`return document.querySelector('.redact-apply').disabled`), true);
  });

  it("marks areas by dragging, and lets a mark be taken away again", async () => {
    // "The annual" stands at the left margin, a little below the heading.
    await box(96, 128, 132, 145);
    await app.waitFor(`return document.querySelectorAll('.redact-mark:not(.drafting)').length === 1`, { what: "first mark" });
    assert.match(await barText(), /1 area marked/);
    await box(300, 400, 380, 440);
    await app.waitFor(`return document.querySelectorAll('.redact-mark:not(.drafting)').length === 2`, { what: "second mark" });
    assert.match(await barText(), /2 areas marked/);
    // Nothing has changed in the document yet.
    assert.match(await pageText(), /annual/);
    assert.equal(await app.run(`return document.querySelectorAll('.tab-dirty').length`), 0);
    await shot(app, "redact-marked");

    // The second mark's little cross takes it away.
    const cross = await app.run(`const r = document.querySelectorAll('.redact-remove')[1].getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 };`);
    await app.clickAt(cross);
    await app.waitFor(`return document.querySelectorAll('.redact-mark:not(.drafting)').length === 1`, { what: "one mark left" });
    assert.match(await barText(), /1 area marked/);
    // A slip of the hand, too small to see, marks nothing.
    await box(200, 600, 201, 601);
    await sleep(150);
    assert.equal(await marks(), 1);
  });

  it("asks before blacking out, and Cancel leaves everything as it was", async () => {
    await app.click(".redact-apply");
    assert.match(await barText(), /for good\? It cannot be brought back, not even with Undo/);
    await shot(app, "redact-asking");
    await app.click(".redact-cancel");
    assert.match(await barText(), /1 area marked/);
    assert.match(await pageText(), /annual/);
    assert.equal(await marks(), 1);
  });

  it("removes what was under the area from the page", async () => {
    await app.click(".redact-apply");
    await app.click(".redact-confirm");
    await app.waitFor(`return !document.querySelector('.redact-bar')`, { what: "the strip goes away when done", timeout: 20000 });
    const text = await pageText();
    assert.doesNotMatch(text, /annual/);
    assert.match(text, /report covers Example topics/);
    assert.equal(await marks(), 0);
    assert.equal(await app.run(`return window.__viewer.getTool()`), "select");
    assert.equal(await app.run(`return document.querySelectorAll('.tab-dirty').length`), 1, "there is something to save");
    assert.match(await app.run(`return document.querySelector('.notice')?.textContent ?? ''`), /Blacked out 1 area\..*Save to keep it/);
    // The area is drawn solid black; beside it the paper is still white.
    let colour = null;
    for (let i = 0; i < 80 && !(colour && colour.every((v) => v < 10)); i++) {
      colour = await colorAt(app, 0, 114, 137);
      await sleep(100);
    }
    assert.deepEqual(colour, [0, 0, 0]);
    assert.deepEqual(await colorAt(app, 0, 150, 137), [255, 255, 255]);
    await shot(app, "redact-done");
  });

  it("leaves nothing of it in the saved file", async () => {
    await app.keys("s", { ctrl: true });
    await app.click(".save-overwrite");
    await app.waitFor(`return document.querySelectorAll('.tab-dirty').length === 0`, { what: "saved", timeout: 20000 });
    const parts = everythingIn(file);
    assert.equal(holds(parts, "annual"), false, "the word is nowhere in the file");
    assert.equal(holds(parts, "report"), true, "the words beside it are");
    assert.doesNotMatch(await pageText(), /annual/);
  });
});

describe("blacking out on a page that cannot be changed piece by piece", () => {
  let app;
  const stamped = join(work, "stamped.pdf");
  copyFileSync(join(root, "tests", "fixtures", "spaced.pdf"), stamped);
  const pageText = () => app.runAsync(`return (await window.__backend.pageText(window.__doc.id, 0)).text`);

  before(async () => {
    app = await App.launch(exe, [stamped]);
    await app.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0`, { what: "first tiles" });
    await app.waitFor(`return !!window.__annotations`);
    await app.run(`window.__viewer.setFit('page')`);
    await app.waitFor(`const p = document.querySelector('.page[data-page="0"]'); return !!p && !p.querySelector('.page-tiles.stale') && p.querySelectorAll('canvas.tile').length > 0`, { what: "page redrawn to fit" });
  });
  after(() => app?.quit());

  it("turns the page into a picture, says so, and offers to read its text again", async () => {
    assert.match(await pageText(), /Received by the secretary/);
    assert.equal(await app.run(`return !!document.querySelector('.read-button')`), false);
    await app.click(".redact-button");
    // Half of the stamp, which the file keeps as one block.
    await app.drag(await pagePoint(app, 0, 70, 296), await pagePoint(app, 0, 200, 345));
    await app.waitFor(`return document.querySelectorAll('.redact-mark:not(.drafting)').length === 1`, { what: "the mark" });
    await app.click(".redact-apply");
    await app.click(".redact-confirm");
    await app.waitFor(`return !document.querySelector('.redact-bar')`, { what: "the strip goes away when done", timeout: 30000 });
    assert.match(await app.run(`return document.querySelector('.notice')?.textContent ?? ''`), /One page had to be turned into a picture.*Read text brings that back/);
    assert.equal((await pageText()).trim(), "");
    await app.waitFor(`return !!document.querySelector('.read-button')`, { what: "Read text is offered" });
    let colour = null;
    for (let i = 0; i < 80 && !(colour && colour.every((v) => v < 10)); i++) {
      colour = await colorAt(app, 0, 120, 320);
      await sleep(100);
    }
    assert.deepEqual(colour, [0, 0, 0]);
    await shot(app, "redact-picture");
  });
});
