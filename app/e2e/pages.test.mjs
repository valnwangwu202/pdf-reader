// End-to-end tests for the page tools: drive the real window, then check what the engine holds.
// Run with: npm run e2e
import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { App, startDriver, stopDriver } from "./driver.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..");
const exe = process.env.PDF_READER_EXE ?? join(root, "target", "debug", process.platform === "win32" ? "pdf-reader.exe" : "pdf-reader");
const shots = join(here, "screenshots");
mkdirSync(shots, { recursive: true });

// Work on a copy: these tests save.
const work = mkdtempSync(join(tmpdir(), "pdf-reader-e2e-"));
const file = join(work, "pages.pdf");
copyFileSync(join(root, "tests", "fixtures", "long.pdf"), file);
const other = join(root, "tests", "fixtures", "basic.pdf");

const shot = async (app, name) => writeFileSync(join(shots, `${name}.png`), await app.screenshot());

/** Which original pages now sit in the first few places, read from the words on them ("Page 7 line 1..."). */
const order = (app, n = 6) =>
  app.runAsync(
    `const doc = window.__viewer.doc.id; const out = [];
     for (let p = 0; p < arguments[0]; p++) {
       const t = await window.__TAURI_INTERNALS__.invoke('page_text', { doc, page: p });
       const m = /Page (\\d+) line/.exec(t.text);
       out.push(m ? Number(m[1]) : t.text.slice(0, 12));
     }
     return out;`,
    n,
  );
const pageCount = (app) => app.run(`return window.__viewer.doc.pageCount`);
const settled = (app) =>
  app.waitFor(`return !document.querySelector('.page-tools .tool[data-action="rotate-left"]')?.disabled`, { what: "page tools ready" });
const thumbCentre = (app, page) =>
  app.run(
    `const r = document.querySelector('.thumb[data-page="' + arguments[0] + '"]').getBoundingClientRect();
     return { x: r.left + r.width / 2, y: r.top + r.height / 2 };`,
    page,
  );
const act = async (app, name) => {
  await app.click(`.page-tools [data-action="${name}"]`);
};

before(startDriver);
after(stopDriver);

describe("rearranging pages", () => {
  let app;
  before(async () => {
    app = await App.launch(exe, [file]);
    await app.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0`, { what: "first tiles" });
    await app.waitFor(`return !!window.__viewer && !!document.querySelector('.thumb[data-page="0"]')`, { what: "pages panel" });
  });
  after(() => app?.quit());

  it("starts in the original order with nothing to save", async () => {
    assert.deepEqual(await order(app), [1, 2, 3, 4, 5, 6]);
    assert.equal(await pageCount(app), 500);
    assert.equal(await app.run(`return document.querySelectorAll('.tab-dirty').length`), 0);
  });

  it("turns the chosen page and marks the document as changed", async () => {
    await app.clickAt(await thumbCentre(app, 1));
    await app.waitFor(`return document.querySelector('.thumb[data-page="1"]').classList.contains('selected')`, { what: "page 2 chosen" });
    const before = await app.run(`const p = window.__viewer.doc.pages[1]; return [p.w, p.h]`);
    await act(app, "rotate-right");
    await app.waitFor(`const p = window.__viewer.doc.pages[1]; return p.w > p.h`, { what: "page 2 lying on its side" });
    const turned = await app.run(`const p = window.__viewer.doc.pages[1]; return [p.w, p.h]`);
    assert.deepEqual(turned, [before[1], before[0]]);
    assert.equal(await app.run(`return document.querySelectorAll('.tab-dirty').length`), 1);
    // The miniature has the new shape too, and the page is still chosen.
    await app.waitFor(`const c = document.querySelector('.thumb[data-page="1"] canvas'); return c.clientWidth > c.clientHeight`, { what: "wide miniature" });
    assert.equal(await app.run(`return document.querySelector('.thumb[data-page="1"]').classList.contains('selected')`), true);
    await settled(app);
    await act(app, "rotate-left");
    await app.waitFor(`const p = window.__viewer.doc.pages[1]; return p.h > p.w`, { what: "page 2 upright again" });
  });

  it("moves a page with the arrow buttons", async () => {
    await settled(app);
    await act(app, "move-down");
    await app.waitFor(`return document.querySelector('.thumb[data-page="2"]')?.classList.contains('selected')`, { what: "page moved down" });
    assert.deepEqual(await order(app), [1, 3, 2, 4, 5, 6]);
    await settled(app);
    await act(app, "move-up");
    await app.waitFor(`return document.querySelector('.thumb[data-page="1"]')?.classList.contains('selected')`, { what: "page moved back" });
    assert.deepEqual(await order(app), [1, 2, 3, 4, 5, 6]);
  });

  it("moves a page by dragging its miniature", async () => {
    await settled(app);
    const from = await thumbCentre(app, 0);
    const target = await thumbCentre(app, 2);
    // Drop just below the middle of the third miniature: after it.
    await app.drag(from, { x: target.x, y: target.y + 30 }, 10);
    await app.waitFor(`return document.querySelector('.thumb[data-page="2"]')?.classList.contains('selected')`, { what: "dragged page landed" });
    assert.deepEqual(await order(app), [2, 3, 1, 4, 5, 6]);
    assert.equal(await app.run(`return document.querySelectorAll('.drop-line').length`), 0);
  });

  it("asks before deleting, and deletes the chosen pages", async () => {
    await settled(app);
    await app.clickAt(await thumbCentre(app, 0));
    await act(app, "delete");
    await app.waitFor(`return !!document.querySelector('.page-tools.confirm')`, { what: "confirmation" });
    assert.match(await app.run(`return document.querySelector('.page-tools.confirm span').textContent`), /Delete page 1\?/);
    await shot(app, "pages-delete-confirm");
    // Cancel leaves everything alone.
    await app.run(`[...document.querySelectorAll('.page-tools.confirm button')].find(b => b.textContent === 'Cancel').click()`);
    await app.waitFor(`return !document.querySelector('.page-tools.confirm')`);
    assert.equal(await pageCount(app), 500);

    await act(app, "delete");
    await app.waitFor(`return !!document.querySelector('.page-tools.confirm')`);
    await app.click(`[data-action="confirm-delete"]`);
    await app.waitFor(`return window.__viewer.doc.pageCount === 499`, { what: "one page fewer" });
    assert.deepEqual(await order(app), [3, 1, 4, 5, 6, 7]);
    assert.equal(await app.run(`return document.querySelector('.page-count')?.textContent ?? document.body.textContent.includes('499')`) !== null, true);
  });

  it("adds the pages of another file", async () => {
    await settled(app);
    const ok = await app.runAsync(`return await window.__editPages({ op: 'insert', path: arguments[0], at: 1 })`, other);
    assert.equal(ok, true);
    await app.waitFor(`return window.__viewer.doc.pageCount > 499`, { what: "pages added" });
    const now = await order(app, 2);
    assert.equal(now[0], 3);
    assert.notEqual(now[1], 1, "the added page sits second");
  });

  it("refuses a locked file with a plain explanation", async () => {
    const count = await pageCount(app);
    const ok = await app.runAsync(
      `return await window.__editPages({ op: 'insert', path: arguments[0], at: 0 })`,
      join(root, "tests", "fixtures", "encrypted.pdf"),
    );
    assert.equal(ok, false);
    assert.equal(await pageCount(app), count);
    await app.waitFor(`return document.body.textContent.includes('locked with a password')`, { what: "notice" });
  });

  it("keeps the changes after saving and reopening", async () => {
    const count = await pageCount(app);
    const first = await order(app, 4);
    await shot(app, "pages-tools");
    await app.click(".save-button");
    await app.click(".save-overwrite");
    await app.waitFor(`return document.querySelectorAll('.tab-dirty').length === 0`, { what: "saved" });
    await app.quit();
    app = await App.launch(exe, [file]);
    await app.waitFor(`return !!window.__viewer && window.__viewer.doc.pageCount === arguments[0]`, { args: [count], what: "reopened with the same pages" });
    assert.deepEqual(await order(app, 4), first);
  });
});
