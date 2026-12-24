// End-to-end test for Save: it asks where the changes should go, and when the file
// cannot be written it says why and offers Save as.
// Run with: npm run e2e
import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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

const work = mkdtempSync(join(tmpdir(), "pdf-reader-e2e-"));
const file = join(work, "save.pdf");
copyFileSync(join(root, "tests", "fixtures", "basic.pdf"), file);
const shot = async (app, name) => writeFileSync(join(shots, `${name}.png`), await app.screenshot());

before(startDriver);
after(stopDriver);

describe("saving", () => {
  let app;
  const dirty = () => app.run(`return document.querySelectorAll('.tab-dirty').length`);
  const dialog = () => app.run(`return document.querySelector('.save-dialog')?.textContent ?? null`);
  /** Blacks out a small area, which leaves something to save. */
  const change = async () => {
    await app.click(".redact-button");
    const at = (x, y) =>
      app.run(`const r = document.querySelector('.page[data-page="0"]').getBoundingClientRect(); const s = r.width / 595.2756; return { x: r.left + arguments[0] * s, y: r.top + arguments[1] * s };`, x, y);
    await app.drag(await at(300, 400), await at(360, 430));
    await app.waitFor(`return document.querySelectorAll('.redact-mark:not(.drafting)').length === 1`, { what: "a mark" });
    await app.click(".redact-apply");
    await app.click(".redact-confirm");
    await app.waitFor(`return !document.querySelector('.redact-bar') && document.querySelectorAll('.tab-dirty').length === 1`, { what: "a change to save", timeout: 20000 });
  };

  before(async () => {
    app = await App.launch(exe, [file]);
    await app.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0 && !!window.__annotations`, { what: "the document on screen" });
    await app.run(`window.__viewer.setFit('page')`);
    await app.waitFor(`const p = document.querySelector('.page[data-page="0"]'); return !!p && !p.querySelector('.page-tiles.stale') && p.querySelectorAll('canvas.tile').length > 0`, { what: "page redrawn to fit" });
  });
  after(() => app?.quit());

  it("asks whether to overwrite the original or save a new file", async () => {
    await change();
    const original = readFileSync(file);
    await app.click(".save-button");
    assert.match(await dialog(), /Overwrite the original file with your changes, or keep the original and save a new file/);
    assert.equal(await app.run(`return document.querySelector('.save-overwrite').textContent`), "Overwrite the original");
    assert.equal(await app.run(`return document.querySelector('.save-as').textContent`), "Save as…");
    await shot(app, "save-asking");
    // Cancel changes nothing.
    await app.click(".save-cancel");
    assert.equal(await dialog(), null);
    assert.equal(await dirty(), 1);
    assert.deepEqual(readFileSync(file), original);
    // Ctrl+S asks the same question; Overwrite saves over the file.
    await app.keys("s", { ctrl: true });
    await app.click(".save-overwrite");
    await app.waitFor(`return document.querySelectorAll('.tab-dirty').length === 0 && !document.querySelector('.save-dialog')`, { what: "saved", timeout: 20000 });
    assert.notDeepEqual(readFileSync(file), original);
  });

  it("says why when the file cannot be written, and offers Save as", async () => {
    await change();
    // The folder the file came from goes away, as with a file opened from a download.
    rmSync(work, { recursive: true, force: true });
    await app.click(".save-button");
    await app.click(".save-overwrite");
    await app.waitFor(`return /Could not save/.test(document.querySelector('.save-dialog')?.textContent ?? '')`, { what: "the reason", timeout: 20000 });
    assert.match(await dialog(), /the folder this file was opened from is no longer there\. Use Save as to keep your changes in a new file/);
    assert.equal(await app.run(`return document.querySelector('.save-as').textContent`), "Save as…");
    assert.equal(await app.run(`return document.querySelector('.save-overwrite').textContent`), "Try again");
    assert.equal(await dirty(), 1, "the changes are still there to be saved");
    await shot(app, "save-problem");
    await app.click(".save-cancel");
    assert.equal(await dialog(), null);
  });
});
