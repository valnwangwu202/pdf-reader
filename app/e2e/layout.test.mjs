// End-to-end test for narrow windows: every tool stays within reach.
// Run with: npm run e2e
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { after, before, describe, it } from "node:test";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { App, startDriver, stopDriver } from "./driver.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..");
const exe = process.env.PDF_READER_EXE ?? join(root, "target", "debug", process.platform === "win32" ? "pdf-reader.exe" : "pdf-reader");
const shots = join(here, "screenshots");
mkdirSync(shots, { recursive: true });
const shot = async (app, name) => writeFileSync(join(shots, `${name}.png`), await app.screenshot());

before(startDriver);
after(stopDriver);

describe("a window of any size", () => {
  let app;
  /** The buttons of the toolbar that can be seen but reach past the window's edge. */
  const cutOff = () =>
    app.run(
      `const out = [];
       for (const b of document.querySelectorAll('.toolbar button, .toolbar select, .toolbar input')) {
         const r = b.getBoundingClientRect();
         if (r.width === 0) continue;
         if (r.right > window.innerWidth + 0.5 || r.left < -0.5) out.push(b.title || b.className);
       }
       return out;`,
    );
  const width = () => app.run(`return window.innerWidth`);
  const shown = (selector) => app.run(`const e = document.querySelector(arguments[0]); return !!e && e.getBoundingClientRect().width > 0`, selector);

  before(async () => {
    app = await App.launch(exe, [join(root, "tests", "fixtures", "basic.pdf")]);
    await app.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0 && !!window.__annotations`, { what: "the document on screen" });
  });
  after(() => app?.quit());

  for (const w of [1200, 1000, 800, 640, 480]) {
    it(`keeps the whole toolbar inside a window ${w} wide`, async () => {
      await app.resize(w, 700);
      await app.waitFor(`return Math.abs(window.innerWidth - arguments[0]) < 40`, { args: [w], what: `a window ${w} wide` });
      await sleep(150);
      assert.deepEqual(await cutOff(), [], `at ${await width()} wide`);
      await shot(app, `layout-${w}`);
    });
  }

  it("folds the marking tools into a drop-down that still works", async () => {
    await app.resize(900, 700);
    await app.waitFor(`return window.innerWidth < 1000`, { what: "a narrow window" });
    assert.equal(await shown('.tools-inline [data-tool="highlight"]'), false);
    assert.equal(await shown(".tools-menu-button"), true);
    await app.click(".tools-menu-button");
    // The tools come sorted under headings, with lines and shapes in groups of their own.
    assert.deepEqual(await app.run(`return [...document.querySelectorAll('.tools-popover .menu-heading')].map((h) => h.textContent)`), ["Pointer", "Mark text", "Write", "Draw", "Lines", "Shapes", "Sign"]);
    const inSection = (title) =>
      app.run(`const s = [...document.querySelectorAll('.tools-popover .menu-section')].find((x) => x.querySelector('.menu-heading').textContent === arguments[0]); return [...s.querySelectorAll('[data-menu-tool]')].map((b) => b.dataset.menuTool)`, title);
    assert.deepEqual(await inSection("Lines"), ["line", "arrow", "doubleArrow", "dashed"]);
    assert.deepEqual(await inSection("Shapes"), ["rectangle", "ellipse", "triangle", "diamond", "pentagon", "hexagon", "star"]);
    assert.deepEqual(await inSection("Mark text"), ["highlight", "underline", "strikeout"]);
    // The button keeps its own picture whatever tool is in use.
    const picture = () => app.run(`return document.querySelector('.tools-menu-button svg').innerHTML`);
    const before = await picture();
    await shot(app, "layout-tools-menu");
    await app.click('[data-menu-tool="highlight"]');
    assert.equal(await app.run(`return window.__viewer.getTool()`), "highlight");
    assert.equal(await app.run(`return !!document.querySelector('.tools-popover')`), false);
    await app.click(".tools-menu-button");
    await app.click('[data-menu-tool="star"]');
    assert.equal(await app.run(`return window.__viewer.getTool()`), "star");
    assert.equal(await picture(), before);
    await app.keys("\uE00C");
  });

  it("folds password, Word and print into a More menu when very narrow", async () => {
    await app.resize(600, 700);
    await app.waitFor(`return window.innerWidth < 700`, { what: "a very narrow window" });
    assert.equal(await shown(".lock-button"), false);
    await app.click(".more-button");
    assert.match(await app.run(`return document.querySelector('.tools-popover.right').textContent`), /Protect with a password.*Save as a Word document.*Print/);
    await app.click(".tools-popover.right .menu-tool");
    await app.waitFor(`return !!document.querySelector('.lock-dialog')`, { what: "the password window" });
    await app.click(".lock-cancel");
  });

  it("opens the bookmarks from the toolbar", async () => {
    await app.resize(1200, 850);
    await app.waitFor(`return window.innerWidth > 1100`, { what: "a wide window" });
    const open = () => app.run(`return document.querySelector('.sidebar-tabs button.active')?.textContent.trim() ?? null`);
    if ((await open()) === "Bookmarks") await app.click(".bookmarks-button");
    await app.waitFor(`return !document.querySelector('.sidebar')`, { what: "side panel away" });
    await app.click(".bookmarks-button");
    assert.equal(await open(), "Bookmarks");
    assert.match(await app.run(`return document.querySelector('.sidebar').textContent`), /Chapter One/);
  });
});
