// End-to-end test for signing: draw a signature on the pad, place it on the page.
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

const work = mkdtempSync(join(tmpdir(), "pdf-reader-e2e-"));
const file = join(work, "sign.pdf");
copyFileSync(join(root, "tests", "fixtures", "basic.pdf"), file);
const shot = async (app, name) => writeFileSync(join(shots, `${name}.png`), await app.screenshot());

before(startDriver);
after(stopDriver);

describe("signing a document", () => {
  let app;
  before(async () => {
    app = await App.launch(exe, [file]);
    await app.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0`, { what: "first tiles" });
    await app.waitFor(`return !!window.__annotations`);
    await app.run(`window.__viewer.setFit('page')`);
    await app.runAsync(`await window.__annotations.load(0)`);
  });
  after(() => app?.quit());

  it("draws a signature on the pad", async () => {
    await app.click(".sign-button");
    await app.waitFor(`return !!document.querySelector('.signature-dialog')`, { what: "signature window" });
    // A signature kept from an earlier run is replaced.
    if (await app.run(`return !!document.querySelector('.signature-redo')`)) await app.click(".signature-redo");
    await app.waitFor(`return !!document.querySelector('.signature-pad:not(.saved)')`);
    assert.equal(await app.run(`return document.querySelector('.signature-use').disabled`), true, "nothing to place yet");

    const pad = await app.run(`const r = document.querySelector('.signature-pad').getBoundingClientRect(); return { x: r.left, y: r.top, w: r.width, h: r.height }`);
    const at = (fx, fy) => ({ x: pad.x + pad.w * fx, y: pad.y + pad.h * fy });
    await app.drag(at(0.2, 0.7), at(0.4, 0.3));
    await app.drag(at(0.4, 0.3), at(0.5, 0.7));
    await app.drag(at(0.5, 0.7), at(0.8, 0.4));
    assert.equal(await app.run(`return document.querySelectorAll('.signature-pad path').length`), 3);
    assert.equal(await app.run(`return document.querySelector('.signature-use').disabled`), false);
    await shot(app, "signature-pad");
  });

  it("places it where the page is clicked", async () => {
    await app.click(".signature-use");
    await app.waitFor(`return !document.querySelector('.signature-dialog') && window.__viewer.getTool() === 'sign'`, { what: "ready to place" });
    const spot = await app.run(
      `const r = document.querySelector('.page[data-page="0"]').getBoundingClientRect(); const s = r.width / 595.2756;
       return { x: r.left + 400 * s, y: r.top + 700 * s };`,
    );
    await app.clickAt(spot);
    await app.waitFor(`return (window.__annotations.peek(0) ?? []).length === 1`, { what: "signature on the page" });
    const [made] = await app.run(`return window.__annotations.peek(0)`);
    assert.equal(made.kind, "ink");
    assert.equal(made.color, "#10206b");
    assert.equal(made.strokes.length, 3);
    // About 160 points wide, centred on the click.
    assert.ok(Math.abs(made.bounds.w - 160) < 8, `width ${made.bounds.w}`);
    assert.ok(Math.abs(made.bounds.x + made.bounds.w / 2 - 400) < 4 && Math.abs(made.bounds.y + made.bounds.h / 2 - 700) < 4, JSON.stringify(made.bounds));
    assert.equal(await app.run(`return window.__viewer.getTool()`), "select", "one click, one signature");
    await app.waitFor(`const p = document.querySelector('.page[data-page="0"]'); return !p.querySelector('.page-tiles.stale')`, { what: "page redrawn" });
    await shot(app, "signature-placed");
  });

  it("remembers the signature for next time", async () => {
    await app.keys("\uE00C");
    await app.click(".sign-button");
    await app.waitFor(`return !!document.querySelector('.signature-pad.saved')`, { what: "saved signature shown" });
    assert.equal(await app.run(`return document.querySelectorAll('.signature-pad.saved path').length`), 3);
    await app.click(".signature-use");
    await app.waitFor(`return window.__viewer.getTool() === 'sign'`);
    await app.keys("\uE00C");
    await app.waitFor(`return window.__viewer.getTool() === 'select'`, { what: "Esc puts the signature away" });
  });
});
