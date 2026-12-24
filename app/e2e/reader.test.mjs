// End-to-end tests: drive the real application window through WebDriver.
// Run with: npm run e2e   (Linux needs xvfb-run, tauri-driver and WebKitWebDriver)
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { after, before, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { App, sleep, startDriver, stopDriver } from "./driver.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..");
const exe = process.env.PDF_READER_EXE ?? join(root, "target", "debug", process.platform === "win32" ? "pdf-reader.exe" : "pdf-reader");
const fixture = (name) => join(root, "tests", "fixtures", name);
const shots = join(here, "screenshots");
mkdirSync(shots, { recursive: true });

const A4_WIDTH = 595.2756;

/** Viewport coordinates of a point given in points on a page. */
async function pagePoint(app, page, xPt, yPt, widthPt = A4_WIDTH) {
  return app.run(
    `const el = document.querySelector('.page[data-page="' + arguments[0] + '"]');
     if (!el) return null;
     const r = el.getBoundingClientRect();
     const s = r.width / arguments[3];
     return { x: r.left + arguments[1] * s, y: r.top + arguments[2] * s };`,
    page,
    xPt,
    yPt,
    widthPt,
  );
}

const SHARP_TILES = `return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length`;
/** Page 1 shows freshly rendered tiles and no stretched leftovers from the previous zoom. */
const PAGE_ONE_SHARP = `const p = document.querySelector('.page[data-page="0"]'); return !!p && !p.querySelector('.page-tiles.stale') && p.querySelectorAll('canvas.tile').length > 0`;
const PAGE_INPUT = `return document.querySelector('.doc:not([hidden]) .page-input')?.value`;
const selectedText = (app) => app.runAsync(`return await window.__viewer.selectedText();`);

async function save(app, name) {
  writeFileSync(join(shots, `${name}.png`), await app.screenshot());
}

before(startDriver);
after(stopDriver);

describe("opening a document", () => {
  let app;
  before(async () => {
    app = await App.launch(exe, [fixture("basic.pdf")]);
    await app.waitFor(SHARP_TILES, { what: "first tiles" });
  });
  after(() => app?.quit());

  it("shows the file in a tab with its page count", async () => {
    assert.equal(await app.run(`return document.querySelector('.tab.active .tab-title').textContent`), "basic.pdf");
    assert.equal(await app.run(`return document.querySelector('.page-count').textContent`), "of 3");
    assert.equal(await app.run(PAGE_INPUT), "1");
  });

  it("draws real pixels, not a blank page", async () => {
    const dark = await app.run(
      `let dark = 0;
       for (const c of document.querySelectorAll('.page[data-page="0"] canvas.tile')) {
         const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
         for (let i = 0; i < d.length; i += 4) if (d[i] < 80 && d[i + 1] < 80 && d[i + 2] < 80) dark++;
       }
       return dark;`,
    );
    assert.ok(dark > 500, `expected text pixels, found ${dark} dark pixels`);
  });

  it("only keeps pages near the viewport in the page", async () => {
    const mounted = await app.run(`return document.querySelectorAll('.page').length`);
    assert.ok(mounted >= 1 && mounted <= 3, `mounted ${mounted}`);
  });

  it("shows bookmarks and jumps to one when clicked", async () => {
    const titles = await app.waitFor(
      `const t = [...document.querySelectorAll('.outline-title')].map((e) => e.textContent); return t.length ? t : null;`,
    );
    assert.deepEqual(titles, ["Chapter One", "Chapter Two", "Section 2.1"]);
    await app.run(`[...document.querySelectorAll('.outline-title')].find((e) => e.textContent === 'Section 2.1').click()`);
    await app.waitFor(`return document.querySelector('.page-input').value === '2'`, { what: "page 2 after bookmark" });
    // The section heading sits 300pt down page 2 and should now be near the top of the view.
    const p = await pagePoint(app, 1, 72, 300);
    const viewTop = await app.run(`return document.querySelector('.viewer').getBoundingClientRect().top`);
    assert.ok(p.y - viewTop > 0 && p.y - viewTop < 120, `heading is ${p.y - viewTop}px below the top of the view`);
  });

  it("goes to a page typed into the page box", async () => {
    await app.run(
      `const i = document.querySelector('.page-input'); i.focus();
       Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(i, '3');
       i.dispatchEvent(new Event('input', { bubbles: true })); i.blur();`,
    );
    await app.waitFor(`return window.__viewer.getState().page === 2`, { what: "page 3" });
    await app.run(`window.__viewer.goToPage(0)`);
    await app.waitFor(`return window.__viewer.getState().page === 0`);
  });

  it("follows a link inside the document", async () => {
    await app.run(`window.__viewer.setFit('width'); window.__viewer.goToPage(0)`);
    await app.waitFor(`return document.querySelectorAll('.page[data-page="0"] .link').length === 2`, { what: "links on page 1" });
    await app.run(`document.querySelector('.page[data-page="0"] .link').click()`);
    await app.waitFor(`return window.__viewer.getState().page === 1`, { what: "page 2 after link" });
    await app.run(`window.__viewer.goToPage(0)`);
  });

  it("selects text by dragging and reports exactly that text", async () => {
    await app.waitFor(`return window.__viewer.getState().page === 0`);
    await app.waitFor(SHARP_TILES);
    await sleep(200);
    // "Chapter One" is 24pt type with its baseline 100pt down, starting 72pt in.
    const from = await pagePoint(app, 0, 70, 92);
    const to = await pagePoint(app, 0, 300, 92);
    await app.drag(from, to);
    await app.waitFor(`return window.__viewer.hasSelection()`, { what: "a selection" });
    assert.equal(await selectedText(app), "Chapter One");
    assert.ok((await app.run(`return document.querySelectorAll('.sel').length`)) >= 1);
    await save(app, "selection");
  });

  it("selects a word on a double-click that the system does not count, a few pixels apart", async () => {
    // WebView2 on Windows reports no click count with a press, and the two taps of
    // a trackpad never land on the same pixel.
    const word = await pagePoint(app, 0, 86, 152);
    await app.runAsync(
      `const [x, y] = arguments;
       const press = async (px, py) => {
         for (const type of ['pointerdown', 'pointerup']) {
           const target = document.elementFromPoint(px, py);
           target.dispatchEvent(new PointerEvent(type, { pointerType: 'mouse', pointerId: 1, clientX: px, clientY: py, button: 0, buttons: type === 'pointerup' ? 0 : 1, bubbles: true, cancelable: true, isPrimary: true, detail: 0 }));
           await new Promise((r) => setTimeout(r, 20));
         }
       };
       await press(x + 40, y + 200);
       await press(x, y);
       await new Promise((r) => setTimeout(r, 80));
       await press(x + 3, y - 2);`,
      word.x,
      word.y,
    );
    await app.waitFor(`return window.__viewer.hasSelection()`);
    assert.equal(await selectedText(app), "report");
  });

  it("selects a word on double-click and a line on triple-click", async () => {
    const word = await pagePoint(app, 0, 86, 152); // inside "report" on the second body line
    await app.clickAt(word, 2);
    await app.waitFor(`return window.__viewer.hasSelection()`);
    assert.equal(await selectedText(app), "report");
    await app.clickAt(word, 3);
    assert.equal(await selectedText(app), "report covers Example topics and example cases.");
  });

  it("selects across pages with select all", async () => {
    await app.run(`window.__viewer.selectAll()`);
    const text = await selectedText(app);
    assert.ok(text.startsWith("Chapter One"), text.slice(0, 40));
    assert.ok(text.includes("Section 2.1 has one example."));
    assert.ok(text.trimEnd().endsWith("Nothing to find here."));
    await app.run(`window.__viewer.clearSelection()`);
    assert.equal(await app.run(`return document.querySelectorAll('.sel').length`), 0);
  });

  it("zooms in and re-renders sharply at the new size", async () => {
    await app.run(`window.__viewer.setZoom(1)`);
    await app.waitFor(PAGE_ONE_SHARP, { what: "tiles at 100%" });
    const before = await app.run(`return document.querySelector('.page[data-page="0"]').getBoundingClientRect().width`);
    await app.click('button[title^="Zoom in"]');
    await app.waitFor(`return Math.abs(window.__viewer.getState().zoom - 1.1) < 0.001`, { what: "110%" });
    const after = await app.run(`return document.querySelector('.page[data-page="0"]').getBoundingClientRect().width`);
    assert.ok(Math.abs(after / before - 1.1) < 0.01, `page grew by ${after / before}`);
    await app.waitFor(PAGE_ONE_SHARP, { what: "sharp tiles after zoom" });
    await app.waitFor(`return !document.querySelector('.page-tiles.stale')`, { what: "no stretched leftovers on any page" });
    // Tiles must be drawn at one device pixel per screen pixel.
    const ratio = await app.run(
      `const c = document.querySelector('.page[data-page="0"] .page-tiles canvas.tile');
       return c.width / (c.getBoundingClientRect().width * devicePixelRatio);`,
    );
    assert.ok(Math.abs(ratio - 1) < 0.01, `tile pixel ratio ${ratio}`);
    assert.equal(await app.run(`return document.querySelector('.zoom-select').selectedOptions[0].textContent`), "110%");
  });

  it("keeps the point under the pointer still when zooming with the wheel", async () => {
    await app.run(`window.__viewer.setZoom(1); window.__viewer.goToPage(0)`);
    await sleep(150);
    // A point far enough right that the view can scroll to keep it in place.
    const target = await pagePoint(app, 0, 420, 300);
    await app.run(
      `document.querySelector('.viewer').dispatchEvent(new WheelEvent('wheel', { deltaY: -300, ctrlKey: true, clientX: arguments[0], clientY: arguments[1], bubbles: true, cancelable: true }))`,
      target.x,
      target.y,
    );
    await sleep(100);
    const moved = await pagePoint(app, 0, 420, 300);
    assert.ok(await app.run(`return window.__viewer.getState().zoom > 1.2`));
    assert.ok(Math.abs(moved.x - target.x) < 2 && Math.abs(moved.y - target.y) < 2, `moved to ${JSON.stringify(moved)} from ${JSON.stringify(target)}`);
    await app.run(`window.__viewer.setFit('width')`);
  });

  it("finds text, counts matches and steps through them", async () => {
    await app.run(`window.__viewer.goToPage(0)`);
    await app.keys("f", { ctrl: true });
    await app.waitFor(`return document.activeElement === document.querySelector('.findbar input[type=text]')`, { what: "find box focused" });
    await app.type(".findbar input[type=text]", "example");
    await app.waitFor(`return document.querySelector('.find-status').textContent === '1 of 3'`, { what: "1 of 3" });
    assert.equal(await app.run(`return document.querySelectorAll('.hit.current').length`), 1);
    await save(app, "find");
    await app.keys("\uE007"); // Enter
    await app.waitFor(`return document.querySelector('.find-status').textContent === '2 of 3'`);
    await app.keys("\uE007");
    await app.waitFor(`return document.querySelector('.find-status').textContent === '3 of 3'`);
    await app.waitFor(`return window.__viewer.getState().page === 1`, { what: "moved to the match on page 2" });
    await app.keys("\uE007");
    await app.waitFor(`return document.querySelector('.find-status').textContent === '1 of 3'`, { what: "wraps round" });

    await app.click(".find-option input");
    await app.waitFor(`return document.querySelector('.find-status').textContent === '1 of 2'`, { what: "match case leaves out the capitalised Example" });
    await app.click(".find-option input");

    await app.run(
      `const i = document.querySelector('.findbar input[type=text]');
       Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(i, 'zebra');
       i.dispatchEvent(new Event('input', { bubbles: true }));`,
    );
    await app.waitFor(`return document.querySelector('.find-status').textContent === 'No matches'`);
    await app.keys("\uE00C"); // Escape
    await app.waitFor(`return !document.querySelector('.findbar')`);
    assert.equal(await app.run(`return document.querySelectorAll('.hit').length`), 0);
  });

  it("prepares the chosen pages for the printer", async () => {
    // The system print dialog cannot be driven from here, so note that it was asked for.
    await app.run(`window.__printed = 0; window.print = () => { window.__printed++; }`);
    await app.click(".print-button");
    await app.waitFor(`return !!document.querySelector('.print-dialog')`, { what: "print dialog" });
    await app.click(".print-range");
    await app.type(".print-range", "9");
    assert.equal(await app.run(`return document.querySelector('.print-dialog .primary').disabled`), true, "page 9 of 3 is refused");
    await app.run(
      `const i = document.querySelector('.print-range');
       Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(i, '1, 3');
       i.dispatchEvent(new Event('input', { bubbles: true }));`,
    );
    await app.click(".print-dialog .primary");
    await app.waitFor(`return window.__printed === 1`, { what: "print dialog requested" });
    const sheets = await app.run(
      `return [...document.querySelectorAll('#print-root .print-sheet img')].map((i) => [i.alt, i.naturalWidth, i.naturalHeight])`,
    );
    // A4 at 300 dots per inch.
    assert.deepEqual(sheets, [
      ["Page 1", 2480, 3508],
      ["Page 3", 2480, 3508],
    ]);
    await app.waitFor(`return !document.querySelector('.print-dialog')`, { what: "dialog closes" });
    await app.run(`window.dispatchEvent(new Event('afterprint'))`);
    assert.equal(await app.run(`return document.querySelectorAll('#print-root').length`), 0);
  });

  it("switches the side panel to page thumbnails and navigates from them", async () => {
    await app.run(`[...document.querySelectorAll('.sidebar-tabs button')].find((b) => b.textContent === 'Pages').click()`);
    await app.waitFor(`return document.querySelectorAll('.thumb').length === 3`, { what: "three thumbnails" });
    await app.waitFor(`const c = document.querySelector('.thumb canvas'); return c && c.width > 50`, { what: "thumbnail pixels" });
    await app.run(`document.querySelectorAll('.thumb')[2].click()`);
    await app.waitFor(`return window.__viewer.getState().page === 2`);
    assert.ok(await app.run(`return document.querySelectorAll('.thumb')[2].classList.contains('current')`));
    await save(app, "thumbnails");
  });

  it("saves the document as a Word file", async () => {
    assert.equal(await app.run(`return !!document.querySelector('.word-button')`), true);
    const { mkdtempSync, statSync, readFileSync } = await import("node:fs");
    const { tmpdir } = await import("node:os");
    const target = join(mkdtempSync(join(tmpdir(), "pdf-reader-e2e-")), "basic.docx");
    await app.runAsync(`await window.__exportWord(arguments[0])`, target);
    assert.ok(statSync(target).size > 1500, "a Word file was written");
    // A .docx is a zip: it starts with "PK".
    assert.equal(readFileSync(target).subarray(0, 2).toString(), "PK");
    // Keeping the page layout writes the same words into boxes set on the page.
    const exact = target.replace("basic.docx", "basic-exact.docx");
    await app.runAsync(`await window.__exportWord(arguments[0], "exact")`, exact);
    assert.ok(readFileSync(exact).includes("word/document.xml"));
    assert.ok(statSync(exact).size > 1500);
  });

  it("asks how the Word document should be laid out", async () => {
    await app.click(".word-button");
    await app.waitFor(`return !!document.querySelector('.word-dialog')`, { what: "the Save as Word choice" });
    assert.deepEqual(await app.run(`return [...document.querySelectorAll('.word-choice strong')].map((b) => b.textContent)`), ["Keep the page layout", "Flowing text"]);
    await save(app, "word-choice");
    await app.click(".word-cancel");
    await app.waitFor(`return !document.querySelector('.word-dialog')`, { what: "the choice closed" });
  });

  it("folds the toolbar away and brings it back", async () => {
    const height = () => app.run(`return document.querySelector('.doc:not([hidden]) .viewer').clientHeight`);
    const shown = () => app.run(`return getComputedStyle(document.querySelector('.doc:not([hidden]) .toolbar')).display !== 'none'`);
    const before = await height();
    assert.equal(await shown(), true);
    await app.click(".toolbar-toggle");
    await app.waitFor(`return getComputedStyle(document.querySelector('.doc:not([hidden]) .toolbar')).display === 'none'`, { what: "toolbar hidden" });
    assert.equal(await height(), before + 40, "the page gets the room");
    await save(app, "toolbar-collapsed");
    // F8 does the same from the keyboard.
    await app.keys("\uE038");
    await app.waitFor(`return getComputedStyle(document.querySelector('.doc:not([hidden]) .toolbar')).display !== 'none'`, { what: "toolbar back" });
    assert.equal(await height(), before);
  });
});

describe("a long document", () => {
  let app;
  before(async () => {
    app = await App.launch(exe, [fixture("long.pdf")]);
    await app.waitFor(SHARP_TILES, { what: "first tiles" });
  });
  after(() => app?.quit());

  it("jumps to the end and back without mounting every page", async () => {
    await app.run(`const v = document.querySelector('.viewer'); v.scrollTop = v.scrollHeight;`);
    await app.waitFor(`return document.querySelector('.page-input').value === '500'`, { what: "page 500" });
    await app.waitFor(`return document.querySelectorAll('.page[data-page="499"] canvas.tile').length > 0`, { what: "tiles on the last page" });
    assert.ok((await app.run(`return document.querySelectorAll('.page').length`)) <= 4);
    await app.run(`window.__viewer.goToPage(249)`);
    await app.waitFor(`return document.querySelectorAll('.page[data-page="249"] canvas.tile').length > 0`, { what: "tiles on page 250" });
  });

  it("sets every sharp piece of a page exactly where it belongs", async () => {
    // Zoomed in, a page is made of several pieces side by side and one under another.
    await app.run(`window.__viewer.setZoom(2.6)`);
    await app.waitFor(
      `const v = window.__viewer; const p = v.pages.get(v.getState().page);
       return !!p && !!p.layer && p.layer.tiles.size >= 4 && [...p.layer.tiles.values()].every((t) => t.loaded) && !p.stale`,
      { what: "a page drawn in several pieces" },
    );
    const wrong = await app.run(
      `const v = window.__viewer; const p = v.pages.get(v.getState().page); const out = [];
       const page = p.el.getBoundingClientRect();
       for (const t of p.layer.tiles.values()) {
         const r = t.canvas.getBoundingClientRect();
         const x = page.left + t.spec.x / devicePixelRatio, y = page.top + t.spec.y / devicePixelRatio;
         if (Math.abs(r.left - x) > 1 || Math.abs(r.top - y) > 1) out.push([t.spec.col, t.spec.row, Math.round(r.left - x), Math.round(r.top - y)]);
       }
       return out;`,
    );
    assert.deepEqual(wrong, [], "pieces out of place (column, row, x off, y off)");
    await app.run(`window.__viewer.setFit("width")`);
  });

  it("stays responsive while scrolling quickly through many pages", async () => {
    const result = await app.runAsync(
      `const v = document.querySelector('.viewer');
       v.scrollTop = 0;
       const step = v.scrollHeight / 120;
       let worst = 0, last = performance.now();
       for (let i = 0; i < 120; i++) {
         v.scrollTop += step;
         await new Promise(requestAnimationFrame);
         const now = performance.now();
         worst = Math.max(worst, now - last);
         last = now;
       }
       return { worst, pages: document.querySelectorAll('.page').length };`,
    );
    assert.ok(result.worst < 250, `slowest frame took ${result.worst}ms`);
    assert.ok(result.pages <= 4, `left ${result.pages} pages mounted`);
    // Once scrolling stops, what is on screen must finish drawing.
    await app.waitFor(
      `const p = window.__viewer.getState().page; return document.querySelectorAll('.page[data-page="' + p + '"] canvas.tile').length > 0`,
      { what: "tiles after the scroll settles" },
    );
  });

  it("searches all 500 pages and lands on the only match", async () => {
    await app.run(`window.__viewer.goToPage(0)`);
    await app.keys("f", { ctrl: true });
    await app.type(".findbar input[type=text]", "needle is hidden");
    await app.waitFor(`return document.querySelector('.find-status').textContent === '1 of 1'`, { timeout: 20000, what: "the one match" });
    await app.waitFor(`return window.__viewer.getState().page === 320`, { what: "page 321" });
    await app.waitFor(`return document.querySelectorAll('.hit.current').length === 1`);
  });
});

describe("files that need care", () => {
  it("asks for a password, rejects a wrong one and opens with the right one", async () => {
    const app = await App.launch(exe, [fixture("encrypted.pdf")]);
    try {
      await app.waitFor(`return !!document.querySelector('.modal input[type=password]')`, { what: "password prompt" });
      await app.type(".modal input[type=password]", "wrong");
      await app.click(".modal button[type=submit]");
      await app.waitFor(`return !!document.querySelector('.modal-error')`, { what: "wrong password message" });
      await app.run(
        `const i = document.querySelector('.modal input[type=password]');
         Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(i, 'secret');
         i.dispatchEvent(new Event('input', { bubbles: true }));`,
      );
      await app.click(".modal button[type=submit]");
      await app.waitFor(`return document.querySelector('.page-count')?.textContent === 'of 3'`, { what: "document open" });
      assert.equal(await app.run(`return !!document.querySelector('.modal')`), false);
    } finally {
      await app.quit();
    }
  });

  it("explains when a file is not a PDF and stays on the welcome screen", async () => {
    const app = await App.launch(exe, [fixture("broken.pdf")]);
    try {
      const message = await app.waitFor(`return document.querySelector('.notice')?.textContent`, { what: "an error notice" });
      assert.match(message, /broken\.pdf: This file is not a valid PDF/);
      assert.ok(await app.run(`return !!document.querySelector('.welcome')`));
      assert.equal(await app.run(`return document.querySelectorAll('.tab').length`), 0);
    } finally {
      await app.quit();
    }
  });

  it("opens two files as two tabs and closes one", async () => {
    const app = await App.launch(exe, [fixture("basic.pdf"), fixture("rotated.pdf")]);
    try {
      await app.waitFor(`return document.querySelectorAll('.tab').length === 2`, { what: "two tabs" });
      assert.equal(await app.run(`return document.querySelector('.tab.active .tab-title').textContent`), "rotated.pdf");
      await app.waitFor(`return document.querySelectorAll('.doc:not([hidden]) canvas.tile').length > 0`, { what: "tiles in the front tab" });
      // The hidden tab holds no canvases.
      assert.equal(await app.run(`return document.querySelectorAll('.doc[hidden] canvas.tile').length`), 0);
      await app.run(`document.querySelector('.tab:not(.active)').click()`);
      await app.waitFor(`return document.querySelector('.tab.active .tab-title').textContent === 'basic.pdf'`);
      await app.waitFor(`return document.querySelectorAll('.doc:not([hidden]) canvas.tile').length > 0`, { what: "tiles after switching tab" });
      await app.run(`document.querySelector('.tab.active .tab-close').click()`);
      await app.waitFor(`return document.querySelectorAll('.tab').length === 1`);
      assert.equal(await app.run(`return document.querySelector('.tab.active .tab-title').textContent`), "rotated.pdf");
    } finally {
      await app.quit();
    }
  });
});
