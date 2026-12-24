// End-to-end test for the Home screen and for moving tabs.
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
const shot = async (app, name) => writeFileSync(join(shots, `${name}.png`), await app.screenshot());

const work = mkdtempSync(join(tmpdir(), "pdf-reader-e2e-"));
const files = ["basic.pdf", "embedded-fonts.pdf", "aligned.pdf"].map((name) => {
  const to = join(work, name);
  copyFileSync(join(root, "tests", "fixtures", name), to);
  return to;
});

before(startDriver);
after(stopDriver);

describe("home and tabs", () => {
  let app;
  const tabs = () => app.run(`return [...document.querySelectorAll('.tab .tab-title')].map((t) => t.textContent)`);
  const tiles = () => app.run(`return [...document.querySelectorAll('.home .recent:not(.suggested) .tile .recent-name')].map((t) => t.textContent)`);
  const middle = (selector) => app.run(`const r = document.querySelector(arguments[0]).getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 };`, selector);

  before(async () => {
    app = await App.launch(exe, files);
    await app.waitFor(`return document.querySelectorAll('.tab').length === 3`, { what: "three tabs" });
    await app.waitFor(`return document.querySelectorAll('.doc:not([hidden]) .page-tiles:not(.stale) canvas.tile').length > 0`, { what: "a page on screen" });
  });
  after(() => app?.quit());

  it("shows recent files as tiles with a picture of the first page", async () => {
    assert.equal(await app.run(`return !!document.querySelector('.home')`), false);
    await app.click(".home-button");
    await app.waitFor(`return !!document.querySelector('.home')`, { what: "the Home screen" });
    // Newest first; the documents stay open in their tabs.
    assert.deepEqual((await tiles()).slice(0, 3), ["aligned.pdf", "embedded-fonts.pdf", "basic.pdf"]);
    assert.equal((await tabs()).length, 3);
    await app.waitFor(`return document.querySelectorAll('.home .recent:not(.suggested) .tile:nth-child(-n+3) .tile-picture img').length === 3`, { what: "a picture on every tile", timeout: 20000 });
    assert.match(await app.run(`return document.querySelector('.home .tile-picture img').src.slice(0, 22)`), /^data:image\/jpeg;base64/);
    await shot(app, "home");
  });

  it("opens a file from its tile, and takes a file out of the history", async () => {
    await app.click(".home .tile:nth-child(3) .tile-open");
    await app.waitFor(`return !document.querySelector('.home') && document.querySelector('.tab.active .tab-title').textContent === 'basic.pdf'`, { what: "back in the document" });
    await app.click(".home-button");
    await app.click(".home .tile:nth-child(2) .tile-remove");
    assert.deepEqual((await tiles()).slice(0, 2), ["aligned.pdf", "basic.pdf"]);
    assert.equal((await tiles()).includes("embedded-fonts.pdf"), false);
    // Only the history changed: the tab is still open and the file is still there.
    assert.equal((await tabs()).includes("embedded-fonts.pdf"), true);
  });

  it("moves a tab along the row by dragging it", async () => {
    assert.deepEqual(await tabs(), ["basic.pdf", "embedded-fonts.pdf", "aligned.pdf"]);
    await app.drag(await middle(".tab:nth-of-type(1)"), await middle(".tab:nth-of-type(3)"), 10);
    assert.deepEqual(await tabs(), ["embedded-fonts.pdf", "aligned.pdf", "basic.pdf"]);
    assert.equal(await app.run(`return document.querySelector('.tab.active .tab-title').textContent`), "basic.pdf");
    assert.equal(await app.run(`return !!document.querySelector('.tab.dragging')`), false);
    // A plain click still just chooses the tab.
    await app.click(".tab:nth-of-type(1)");
    assert.equal(await app.run(`return document.querySelector('.tab.active .tab-title').textContent`), "embedded-fonts.pdf");
    assert.deepEqual(await tabs(), ["embedded-fonts.pdf", "aligned.pdf", "basic.pdf"]);
  });

  it("gives a tab a window of its own when it is dragged away from the row", async () => {
    const from = await middle(".tab:nth-of-type(2)");
    await app.drag(from, { x: from.x + 60, y: from.y + 300 }, 10);
    await app.waitFor(`return document.querySelectorAll('.tab').length === 2`, { what: "the tab has left this window" });
    assert.deepEqual(await tabs(), ["embedded-fonts.pdf", "basic.pdf"]);
    const handles = await app.windows();
    assert.equal(handles.length, 2, "a second window is open");
    // The new window shows the document that was pulled out.
    const first = await app.run(`return document.querySelectorAll('.tab').length`);
    assert.equal(first, 2);
    for (const handle of handles) {
      await app.switchTo(handle);
      if ((await app.run(`return document.querySelectorAll('.tab').length`)) === 2) continue;
      await app.waitFor(`return document.querySelectorAll('.tab').length === 1`, { what: "the new window's tab", timeout: 20000 });
      assert.deepEqual(await app.run(`return [...document.querySelectorAll('.tab .tab-title')].map((t) => t.textContent)`), ["aligned.pdf"]);
      await app.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0`, { what: "its page drawn", timeout: 20000 });
      return;
    }
    assert.fail("no window shows only the pulled-out document");
  });
});
