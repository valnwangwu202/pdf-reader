// End-to-end tests for annotating: drive the real window, then check what the engine holds.
// Run with: npm run e2e
import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { App, sleep, startDriver, stopDriver } from "./driver.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..");
const exe = process.env.PDF_READER_EXE ?? join(root, "target", "debug", process.platform === "win32" ? "pdf-reader.exe" : "pdf-reader");
const shots = join(here, "screenshots");
mkdirSync(shots, { recursive: true });

// Work on a copy: these tests save.
const work = mkdtempSync(join(tmpdir(), "pdf-reader-e2e-"));
const file = join(work, "notes.pdf");
copyFileSync(join(root, "tests", "fixtures", "basic.pdf"), file);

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

async function waitForColor(app, page, xPt, yPt, test, what) {
  let last = null;
  for (let i = 0; i < 80; i++) {
    last = await colorAt(app, page, xPt, yPt);
    if (last && test(last)) return last;
    await sleep(100);
  }
  assert.fail(`${what}: colour at (${xPt}, ${yPt}) stayed ${JSON.stringify(last)}`);
}

const near = (target, tolerance = 12) => (c) => c.every((v, i) => Math.abs(v - target[i]) <= tolerance);
const WHITE = [255, 255, 255];
const YELLOW = [255, 235, 60];
const RED = [229, 57, 53];
const BLUE = [30, 91, 216];

/** What the app believes is on a page (which mirrors the engine). */
const annotations = (app, page) => app.runAsync(`return await window.__annotations.load(arguments[0]);`, page);
const count = (app, page) => app.run(`return (window.__annotations.peek(arguments[0]) ?? []).length`, page);
// Lines and shapes each sit behind one button, which opens the list of its tools.
const GROUP = { line: "lines", arrow: "lines", doubleArrow: "lines", dashed: "lines", rectangle: "shapes", ellipse: "shapes", triangle: "shapes", diamond: "shapes", pentagon: "shapes", hexagon: "shapes", star: "shapes" };
const tool = async (app, name) => {
  if (!GROUP[name]) return app.click(`[data-tool="${name}"]`);
  if (!(await app.run(`return !!document.querySelector('[data-group-tool="' + arguments[0] + '"]')`, name))) await app.click(`[data-group="${GROUP[name]}"]`);
  await app.click(`[data-group-tool="${name}"]`);
};
const shot = async (app, name) => writeFileSync(join(shots, `${name}.png`), await app.screenshot());

before(startDriver);
after(stopDriver);

describe("annotating a document", () => {
  let app;
  before(async () => {
    app = await App.launch(exe, [file]);
    await app.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0`, { what: "first tiles" });
    await app.waitFor(`return !!window.__annotations`);
    // Show the whole page, so every point used below is on screen.
    await app.run(`window.__viewer.setFit('page')`);
    await app.waitFor(`const p = document.querySelector('.page[data-page="0"]'); return !!p && !p.querySelector('.page-tiles.stale') && p.querySelectorAll('canvas.tile').length > 0`, { what: "page redrawn to fit" });
  });
  after(() => app?.quit());

  it("starts with nothing to save or undo", async () => {
    assert.deepEqual(await annotations(app, 0), []);
    assert.equal(await app.run(`return document.querySelector('.save-button').disabled && document.querySelector('.undo-button').disabled`), true);
    assert.equal(await app.run(`return document.querySelectorAll('.tab-dirty').length`), 0);
  });

  it("highlights the text dragged over with the highlight tool", async () => {
    await tool(app, "highlight");
    const from = await pagePoint(app, 0, 73, 152); // start of "report covers..."
    const to = await pagePoint(app, 0, 140, 152);
    await app.drag(from, to);
    await app.waitFor(`return (window.__annotations.peek(0) ?? []).length === 1`, { what: "one highlight" });
    const [made] = await annotations(app, 0);
    assert.equal(made.kind, "highlight");
    assert.equal(made.color, "#ffeb3c");
    assert.equal(made.quads.length, 1);
    const q = made.quads[0];
    assert.ok(Math.abs(q.x - 72) < 2 && q.x + q.w > 130 && q.x + q.w < 150, JSON.stringify(q));
    // Just inside the top-left corner of the box is paper, now yellow.
    await waitForColor(app, 0, q.x + 0.8, q.y + 0.8, near(YELLOW), "highlight drawn");
    assert.deepEqual(await colorAt(app, 0, q.x + q.w + 6, q.y + 0.8), WHITE);
    assert.equal(await app.run(`return window.__viewer.hasSelection()`), false, "the text selection is cleared afterwards");
    assert.equal(await app.run(`return document.querySelectorAll('.tab-dirty').length`), 1);
    assert.equal(await app.run(`return document.querySelector('.save-button').disabled`), false);
    await shot(app, "highlight");
  });

  it("undoes and redoes with the toolbar buttons", async () => {
    const [made] = await annotations(app, 0);
    const q = made.quads[0];
    await app.click(".undo-button");
    await app.waitFor(`return window.__annotations.peek(0).length === 0`, { what: "undone" });
    await waitForColor(app, 0, q.x + 0.8, q.y + 0.8, near(WHITE, 0), "highlight gone");
    assert.equal(await app.run(`return document.querySelectorAll('.tab-dirty').length`), 0, "back to the saved state");
    await app.click(".redo-button");
    await app.waitFor(`return window.__annotations.peek(0).length === 1`, { what: "redone" });
    await waitForColor(app, 0, q.x + 0.8, q.y + 0.8, near(YELLOW), "highlight back");
    assert.equal((await annotations(app, 0))[0].id, made.id, "the same annotation comes back");
  });

  it("marks text that is already selected when a markup button is pressed", async () => {
    await app.keys("\uE00C"); // Escape: back to the select tool
    assert.equal(await app.run(`return window.__viewer.getTool()`), "select");
    const from = await pagePoint(app, 0, 73, 136); // "The annual"
    const to = await pagePoint(app, 0, 125, 136);
    await app.drag(from, to);
    assert.equal(await app.run(`return window.__viewer.hasSelection()`), true);
    await tool(app, "underline");
    await app.waitFor(`return window.__annotations.peek(0).length === 2`, { what: "underline added" });
    const kinds = (await annotations(app, 0)).map((a) => a.kind).sort();
    assert.deepEqual(kinds, ["highlight", "underline"]);
    assert.equal(await app.run(`return window.__viewer.getTool()`), "select", "stays on the select tool");
  });

  it("draws a rectangle by dragging", async () => {
    await tool(app, "rectangle");
    assert.equal(await app.run(`return document.querySelector('.viewer').classList.contains('drawing')`), true);
    await app.drag(await pagePoint(app, 0, 300, 400), await pagePoint(app, 0, 400, 460));
    await app.waitFor(`return window.__annotations.peek(0).length === 3`, { what: "rectangle added" });
    const rect = (await annotations(app, 0)).find((a) => a.kind === "rectangle");
    assert.ok(Math.abs(rect.bounds.x - 300) < 2 && Math.abs(rect.bounds.y - 400) < 2 && Math.abs(rect.bounds.w - 100) < 3 && Math.abs(rect.bounds.h - 60) < 3, JSON.stringify(rect.bounds));
    await waitForColor(app, 0, 300.5, 430, near(RED, 40), "rectangle border");
    assert.deepEqual(await colorAt(app, 0, 350, 430), WHITE, "hollow inside");
    await app.waitFor(`return document.querySelectorAll('.page-marks > *').length === 0`, { what: "the stand-in drawing is removed" });
  });

  it("picks an annotation with a click and recolours it from its popup", async () => {
    await app.keys("\uE00C");
    const rect = (await annotations(app, 0)).find((a) => a.kind === "rectangle");
    await app.clickAt(await pagePoint(app, 0, rect.bounds.x + 0.5, rect.bounds.y + 30));
    await app.waitFor(`return !!document.querySelector('.annot-popup')`, { what: "popup" });
    assert.equal(await app.run(`return document.querySelector('.annot-popup-kind').textContent`), "Rectangle");
    assert.equal(await app.run(`return document.querySelectorAll('.page-marks .annot-outline').length`), 1);
    await shot(app, "annotation-popup");
    await app.click(`.annot-popup .swatch-button[title="Blue"]`);
    await app.waitFor(`return window.__annotations.find(arguments[0])?.annotation.color === '#1e5bd8'`, { args: [rect.id], what: "recoloured" });
    await waitForColor(app, 0, rect.bounds.x + 0.5, rect.bounds.y + 30, near(BLUE, 40), "blue border");
    assert.equal(await app.run(`return window.__annotations.peek(0).length`), 3, "recolouring does not duplicate it");
    assert.equal(await app.run(`return !!document.querySelector('.annot-popup')`), true, "it stays picked");
  });

  it("moves a shape by dragging it", async () => {
    const before = (await annotations(app, 0)).find((a) => a.kind === "rectangle");
    const grab = await pagePoint(app, 0, before.bounds.x + 0.5, before.bounds.y + 30);
    const drop = await pagePoint(app, 0, before.bounds.x + 50.5, before.bounds.y + 60);
    await app.drag(grab, drop);
    await app.waitFor(`return Math.abs(window.__annotations.find(arguments[0]).annotation.bounds.x - arguments[1]) > 40`, { args: [before.id, before.bounds.x], what: "moved" });
    const moved = (await annotations(app, 0)).find((a) => a.id === before.id);
    assert.ok(Math.abs(moved.bounds.x - before.bounds.x - 50) < 2 && Math.abs(moved.bounds.y - before.bounds.y - 30) < 2, JSON.stringify(moved.bounds));
    assert.ok(Math.abs(moved.bounds.w - before.bounds.w) < 0.5, "same size");
    await waitForColor(app, 0, before.bounds.x + 0.5, before.bounds.y + 30, near(WHITE, 0), "old place is clear");
  });

  it("deletes the picked annotation with the Delete key, and undo brings it back", async () => {
    const rect = (await annotations(app, 0)).find((a) => a.kind === "rectangle");
    assert.equal(await app.run(`return window.__viewer.selectedAnnotation()`), rect.id);
    await app.run(`window.__viewer.focus()`);
    await app.keys("\uE017"); // Delete
    await app.waitFor(`return window.__annotations.peek(0).length === 2`, { what: "deleted" });
    assert.equal(await app.run(`return !!document.querySelector('.annot-popup')`), false);
    await app.keys("z", { ctrl: true });
    await app.waitFor(`return window.__annotations.peek(0).length === 3`, { what: "restored" });
    const back = (await annotations(app, 0)).find((a) => a.id === rect.id);
    assert.equal(back.color, "#1e5bd8");
  });

  it("draws freehand with the pen", async () => {
    await tool(app, "pen");
    const a = await pagePoint(app, 0, 120, 520);
    const b = await pagePoint(app, 0, 260, 560);
    await app.drag(a, b, 12);
    await app.waitFor(`return window.__annotations.peek(0).some((a) => a.kind === 'ink')`, { what: "ink added" });
    const ink = (await annotations(app, 0)).find((a) => a.kind === "ink");
    assert.equal(ink.strokes.length, 1);
    assert.ok(ink.strokes[0].length >= 4);
    await waitForColor(app, 0, 190, 540, near(RED, 60), "stroke drawn");
    await app.keys("\uE00C");
  });

  it("adds a note where clicked and saves what is typed into it", async () => {
    await tool(app, "note");
    await app.clickAt(await pagePoint(app, 0, 450, 300));
    await app.waitFor(`return document.activeElement === document.querySelector('.annot-comment')`, { what: "comment box focused" });
    assert.equal(await app.run(`return window.__viewer.getTool()`), "select", "back to the select tool after placing a note");
    await app.type(".annot-comment", "Remember to check the totals");
    await app.waitFor(`return window.__annotations.peek(0).some((a) => a.kind === 'note' && a.contents === 'Remember to check the totals')`, { what: "comment saved" });
    const note = (await annotations(app, 0)).find((a) => a.kind === "note");
    assert.ok(Math.abs(note.bounds.x - 450) < 2 && Math.abs(note.bounds.y - 300) < 2, JSON.stringify(note.bounds));
  });

  it("lists everything in the comments panel and jumps to what is clicked", async () => {
    await app.run(`[...document.querySelectorAll('.sidebar-tabs button')].find((b) => b.textContent.trim() === 'Comments').click()`);
    await app.waitFor(`return document.querySelectorAll('.comment').length === 5`, { what: "five annotations listed" });
    const texts = await app.run(`return [...document.querySelectorAll('.comment')].map((c) => c.textContent)`);
    assert.ok(texts.some((t) => t.includes("Note") && t.includes("Remember to check the totals")), JSON.stringify(texts));
    const highlight = (await annotations(app, 0)).find((a) => a.kind === "highlight");
    await app.click(`.comment[data-id="${highlight.id}"]`);
    await app.waitFor(`return window.__viewer.selectedAnnotation() === arguments[0]`, { args: [highlight.id] });
    assert.equal(await app.run(`return document.querySelector('.annot-popup-kind').textContent`), "Highlight");
    await shot(app, "comments");
  });

  it("saves with Ctrl+S and has nothing left to save", async () => {
    await app.run(`window.__viewer.focus()`);
    await app.keys("s", { ctrl: true });
    await app.click(".save-overwrite");
    await app.waitFor(`return document.querySelectorAll('.tab-dirty').length === 0`, { what: "saved" });
    assert.equal(await app.run(`return document.querySelector('.save-button').disabled`), true);
    // Still showing the same things after the save.
    assert.equal((await annotations(app, 0)).length, 5);
    const highlight = (await annotations(app, 0)).find((a) => a.kind === "highlight");
    await waitForColor(app, 0, highlight.quads[0].x + 0.8, highlight.quads[0].y + 0.8, near(YELLOW), "still highlighted");
  });

  it("types text onto the page, then changes its words and size", async () => {
    await tool(app, "text");
    await app.clickAt(await pagePoint(app, 0, 120, 700));
    await app.waitFor(`return document.activeElement === document.querySelector('.text-editor')`, { what: "typing box focused" });
    await app.type(".text-editor", "Typed here");
    await app.keys("\uE007", { ctrl: true }); // Ctrl+Enter finishes
    await app.waitFor(`return window.__annotations.peek(0).some((a) => a.kind === 'text' && a.contents === 'Typed here')`, { what: "text box added" });
    assert.equal(await app.run(`return document.querySelectorAll('.text-editor').length`), 0);
    const made = (await annotations(app, 0)).find((a) => a.kind === "text");
    assert.ok(Math.abs(made.bounds.x - 120) < 2 && made.bounds.y < 700 && made.bounds.y + made.bounds.h > 700, JSON.stringify(made.bounds));
    assert.equal(made.fontSize, 14);
    // The words are really on the page: some dark pixels inside the box.
    await app.waitFor(
      `const el = document.querySelector('.page[data-page="0"]');
       if (el.querySelector('.page-tiles.stale')) return false;
       const r = el.getBoundingClientRect(), s = r.width / ${A4_WIDTH}, b = arguments[0];
       let dark = 0;
       for (const c of el.querySelectorAll('.page-tiles canvas.tile')) {
         const cb = c.getBoundingClientRect(), k = c.width / cb.width;
         const x = (r.left + b.x * s - cb.left) * k, y = (r.top + b.y * s - cb.top) * k;
         if (x < 0 || y < 0 || x >= c.width || y >= c.height) continue;
         const d = c.getContext('2d').getImageData(x, y, Math.min(b.w * s * k, c.width - x), Math.min(b.h * s * k, c.height - y)).data;
         for (let i = 0; i < d.length; i += 4) if (d[i] < 90 && d[i + 1] < 90 && d[i + 2] < 90) dark++;
       }
       return dark > 30;`,
      { args: [made.bounds], what: "typed words drawn on the page" },
    );
    await shot(app, "text-box");

    // Double-click to change the words.
    await app.keys("\uE00C");
    await app.clickAt(await pagePoint(app, 0, made.bounds.x + 10, made.bounds.y + made.bounds.h / 2), 2);
    await app.waitFor(`return document.querySelector('.text-editor')?.value === 'Typed here'`, { what: "typing box reopened with the words" });
    await app.type(".text-editor", " again");
    await app.keys("\uE007", { ctrl: true });
    await app.waitFor(`return window.__annotations.find(arguments[0])?.annotation.contents === 'Typed here again'`, { args: [made.id], what: "words changed" });

    // Pick it and make it bigger from the popup.
    await app.clickAt(await pagePoint(app, 0, made.bounds.x + 10, made.bounds.y + made.bounds.h / 2));
    await app.waitFor(`return document.querySelector('.annot-popup-kind')?.textContent === 'Text'`, { what: "text popup" });
    await app.run(
      `const sel = document.querySelector('.font-size select');
       Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(sel, '24');
       sel.dispatchEvent(new Event('change', { bubbles: true }));`,
    );
    await app.waitFor(`return window.__annotations.find(arguments[0])?.annotation.fontSize === 24`, { args: [made.id], what: "bigger type" });
    const bigger = (await annotations(app, 0)).find((a) => a.id === made.id);
    assert.ok(bigger.bounds.h > made.bounds.h * 1.4, "the box grows with the type");
    assert.equal(bigger.contents, "Typed here again");
    await app.keys("\uE00C");
  });

  it("asks before closing a tab with unsaved changes", async () => {
    await tool(app, "line");
    await app.drag(await pagePoint(app, 0, 100, 650), await pagePoint(app, 0, 300, 650));
    await app.waitFor(`return document.querySelectorAll('.tab-dirty').length === 1`, { what: "unsaved again" });
    await app.click(".tab.active .tab-close");
    await app.waitFor(`return !!document.querySelector('.unsaved-dialog')`, { what: "asks about saving" });
    await app.run(`[...document.querySelectorAll('.unsaved-dialog button')].find((b) => b.textContent.trim() === 'Cancel').click()`);
    await app.waitFor(`return !document.querySelector('.unsaved-dialog')`);
    assert.equal(await app.run(`return document.querySelectorAll('.tab').length`), 1, "Cancel keeps the tab");
    await app.click(".tab.active .tab-close");
    await app.waitFor(`return !!document.querySelector('.unsaved-dialog')`);
    await app.click(".unsaved-dialog .discard");
    await app.waitFor(`return document.querySelectorAll('.tab').length === 0 && !!document.querySelector('.welcome')`, { what: "tab closed" });
  });
});

describe("opening the saved file again", () => {
  it("still has every annotation that was saved, and not the discarded one", async () => {
    const app = await App.launch(exe, [file]);
    try {
      await app.waitFor(`return !!window.__annotations`);
      const list = await annotations(app, 0);
      assert.deepEqual(list.map((a) => a.kind).sort(), ["highlight", "ink", "note", "rectangle", "underline"]);
      assert.equal(list.find((a) => a.kind === "note").contents, "Remember to check the totals");
      assert.equal(list.find((a) => a.kind === "rectangle").color, "#1e5bd8");
      const q = list.find((a) => a.kind === "highlight").quads[0];
      await waitForColor(app, 0, q.x + 0.8, q.y + 0.8, near(YELLOW), "highlight drawn from the file");
      assert.equal(await app.run(`return document.querySelectorAll('.tab-dirty').length`), 0);
      await shot(app, "reopened");
    } finally {
      await app.quit();
    }
  });
});

describe("the lists of lines and shapes", () => {
  let app;
  before(async () => {
    app = await App.launch(exe, [join(root, "tests", "fixtures", "basic.pdf")]);
    await app.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0 && !!window.__annotations`, { what: "first tiles" });
    await app.run(`window.__viewer.setFit('page')`);
    await app.waitFor(`const p = document.querySelector('.page[data-page="0"]'); return !!p && !p.querySelector('.page-tiles.stale') && p.querySelectorAll('canvas.tile').length > 0`, { what: "page redrawn to fit" });
  });
  after(() => app?.quit());

  it("opens from the one button, which then shows the tool that was picked", async () => {
    await app.click(`[data-group="shapes"]`);
    assert.equal(await app.run(`return document.querySelectorAll('.group-popover [data-group-tool]').length`), 7);
    await shot(app, "shape-list");
    await app.click(`[data-group-tool="star"]`);
    assert.equal(await app.run(`return window.__viewer.getTool()`), "star");
    assert.equal(await app.run(`return document.querySelector('[data-group="shapes"]').dataset.tool`), "star");
    assert.equal(await app.run(`return !!document.querySelector('.group-popover')`), false, "the list closes");
  });

  it("draws a star as one closed outline inside the box dragged for it", async () => {
    await app.drag(await pagePoint(app, 0, 300, 400), await pagePoint(app, 0, 400, 480));
    await app.waitFor(`return (window.__annotations.peek(0) ?? []).length === 1`, { what: "star added" });
    const [star] = await annotations(app, 0);
    assert.equal(star.kind, "ink");
    assert.equal(star.strokes.length, 1);
    assert.equal(star.strokes[0].length, 22, "ten corners and back to the first");
    assert.ok(Math.abs(star.bounds.w - 100) < 6 && Math.abs(star.bounds.h - 80) < 6, JSON.stringify(star.bounds));
  });

  it("draws a dashed line and a two-way arrow", async () => {
    await tool(app, "dashed");
    await app.drag(await pagePoint(app, 0, 100, 600), await pagePoint(app, 0, 300, 600));
    await app.waitFor(`return (window.__annotations.peek(0) ?? []).length === 2`, { what: "dashed line added" });
    await tool(app, "doubleArrow");
    await app.drag(await pagePoint(app, 0, 100, 650), await pagePoint(app, 0, 300, 650));
    await app.waitFor(`return (window.__annotations.peek(0) ?? []).length === 3`, { what: "arrow added" });
    const list = await annotations(app, 0);
    assert.ok(list[1].strokes.length > 5, "several dashes");
    assert.equal(list[2].strokes.length, 3, "a shaft and two heads");
    await shot(app, "more-shapes");
  });
});
