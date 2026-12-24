// End-to-end tests for touch and pen: fingers move and zoom the page, a pen draws.
// The window is real; the fingers and the pen are imitated by sending the same events a
// touchscreen sends. Run with: npm run e2e
import assert from "node:assert/strict";
import { copyFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { App, sleep, startDriver, stopDriver } from "./driver.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..");
const exe = process.env.PDF_READER_EXE ?? join(root, "target", "debug", process.platform === "win32" ? "pdf-reader.exe" : "pdf-reader");

const work = mkdtempSync(join(tmpdir(), "pdf-reader-e2e-"));
const file = join(work, "touch.pdf");
copyFileSync(join(root, "tests", "fixtures", "basic.pdf"), file);

/**
 * Plays a list of pointer steps: [kind, id, x, y] with kind "down" | "move" | "up",
 * as a finger ("touch") or a "pen". A short pause between steps lets time pass as it would.
 */
const play = (app, type, steps) =>
  app.runAsync(
    `const [type, steps] = arguments;
     const names = { down: 'pointerdown', move: 'pointermove', up: 'pointerup' };
     for (const [kind, id, x, y] of steps) {
       const target = document.elementFromPoint(x, y) ?? document.querySelector('.viewer');
       target.dispatchEvent(new PointerEvent(names[kind], {
         pointerType: type, pointerId: id, clientX: x, clientY: y, button: 0, buttons: kind === 'up' ? 0 : 1,
         bubbles: true, cancelable: true, isPrimary: true,
       }));
       await new Promise((r) => setTimeout(r, 12));
     }`,
    type,
    steps,
  );

/** A straight stroke from one point to another. */
const stroke = (id, from, to, steps = 8) => {
  const out = [["down", id, from.x, from.y]];
  for (let i = 1; i <= steps; i++) out.push(["move", id, from.x + ((to.x - from.x) * i) / steps, from.y + ((to.y - from.y) * i) / steps]);
  out.push(["up", id, to.x, to.y]);
  return out;
};

const centre = (app) =>
  app.run(`const r = document.querySelector('.viewer').getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }`);
const scrollTop = (app) => app.run(`return document.querySelector('.viewer').scrollTop`);
const zoom = (app) => app.run(`return window.__viewer.getState().zoom`);
const inkCount = (app) => app.run(`return (window.__annotations.peek(0) ?? []).filter((a) => a.kind === 'ink').length`);

before(startDriver);
after(stopDriver);

describe("touch and pen", () => {
  let app;
  before(async () => {
    app = await App.launch(exe, [file]);
    await app.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0`, { what: "first tiles" });
    await app.waitFor(`return !!window.__annotations`);
    await app.runAsync(`await window.__annotations.load(0)`);
  });
  after(() => app?.quit());

  it("moves the page with one finger", async () => {
    const c = await centre(app);
    assert.equal(await scrollTop(app), 0);
    await play(app, "touch", stroke(1, { x: c.x, y: c.y + 150 }, { x: c.x, y: c.y - 150 }));
    const moved = await scrollTop(app);
    assert.ok(moved >= 290, `the page should follow the finger, moved ${moved}`);
    // It glides on a little and then comes to rest.
    await sleep(1500);
    const rested = await scrollTop(app);
    assert.ok(rested >= moved);
    await sleep(300);
    assert.equal(await scrollTop(app), rested);
    assert.equal(await app.run(`return window.__viewer.hasSelection()`), false, "moving the page selects nothing");
    await app.run(`window.__viewer.goToPage(0)`);
  });

  it("zooms with two fingers, about the point between them", async () => {
    const c = await centre(app);
    const before = await zoom(app);
    const steps = [
      ["down", 1, c.x - 50, c.y],
      ["down", 2, c.x + 50, c.y],
    ];
    for (let i = 1; i <= 10; i++) steps.push(["move", 1, c.x - 50 - i * 5, c.y], ["move", 2, c.x + 50 + i * 5, c.y]);
    steps.push(["up", 1, c.x - 100, c.y], ["up", 2, c.x + 100, c.y]);
    await play(app, "touch", steps);
    const after = await zoom(app);
    assert.ok(Math.abs(after / before - 2) < 0.05, `fingers twice as far apart should double the zoom: ${before} to ${after}`);

    // Pinching back in returns to where it started.
    const back = [
      ["down", 1, c.x - 100, c.y],
      ["down", 2, c.x + 100, c.y],
    ];
    for (let i = 1; i <= 10; i++) back.push(["move", 1, c.x - 100 + i * 5, c.y], ["move", 2, c.x + 100 - i * 5, c.y]);
    back.push(["up", 1, c.x - 50, c.y], ["up", 2, c.x + 50, c.y]);
    await play(app, "touch", back);
    assert.ok(Math.abs((await zoom(app)) / before - 1) < 0.05);
  });

  it("picks a word on a double tap", async () => {
    await app.run(`window.__viewer.setFit('page')`);
    await app.waitFor(`const p = document.querySelector('.page[data-page="0"]'); return !!p && !p.querySelector('.page-tiles.stale') && p.querySelectorAll('canvas.tile').length > 0`, { what: "page redrawn" });
    const word = await app.run(
      `const r = document.querySelector('.page[data-page="0"]').getBoundingClientRect(); const s = r.width / 595.2756;
       return { x: r.left + 80 * s, y: r.top + 152 * s };`,
    );
    const tap = [
      ["down", 1, word.x, word.y],
      ["up", 1, word.x, word.y],
    ];
    await play(app, "touch", tap);
    assert.equal(await app.run(`return window.__viewer.hasSelection()`), false, "one tap selects nothing");
    await sleep(120);
    await play(app, "touch", tap);
    await app.waitFor(`return window.__viewer.hasSelection()`, { what: "a word picked by double tap" });
    const text = await app.runAsync(`return await window.__viewer.selectedText()`);
    assert.match(text, /^\w+$/);
    await app.run(`window.__viewer.clearSelection()`);
  });

  it("draws with a finger when the pen tool is chosen and no pen has been used", async () => {
    await app.click(`[data-tool="pen"]`);
    const c = await centre(app);
    await play(app, "touch", stroke(1, { x: c.x - 80, y: c.y }, { x: c.x + 80, y: c.y + 40 }));
    await app.waitFor(`return (window.__annotations.peek(0) ?? []).filter((a) => a.kind === 'ink').length === 1`, { what: "finger drawing" });
  });

  it("gives up a finger drawing when a second finger starts a pinch", async () => {
    const c = await centre(app);
    const before = await zoom(app);
    await play(app, "touch", [
      ["down", 1, c.x - 50, c.y - 100],
      ["move", 1, c.x - 40, c.y - 100],
      ["down", 2, c.x + 50, c.y - 100],
      ["move", 2, c.x + 70, c.y - 100],
      ["up", 1, c.x - 40, c.y - 100],
      ["up", 2, c.x + 70, c.y - 100],
    ]);
    await sleep(300);
    assert.equal(await inkCount(app), 1, "no stray mark from the first finger");
    assert.ok((await zoom(app)) > before);
  });

  it("draws with the pen, and from then on fingers only move the page", async () => {
    await app.run(`window.__viewer.setFit('width'); window.__viewer.goToPage(0)`);
    await sleep(300);
    const c = await centre(app);
    await play(app, "pen", stroke(7, { x: c.x - 60, y: c.y + 60 }, { x: c.x + 60, y: c.y + 90 }));
    await app.waitFor(`return (window.__annotations.peek(0) ?? []).filter((a) => a.kind === 'ink').length === 2`, { what: "pen drawing" });

    // The pen tool is still chosen. A resting hand or a finger now moves the page instead of drawing.
    const top = await scrollTop(app);
    await play(app, "touch", stroke(1, { x: c.x, y: c.y + 120 }, { x: c.x, y: c.y - 120 }));
    await sleep(400);
    assert.ok((await scrollTop(app)) > top + 200, "the finger moved the page");
    assert.equal(await inkCount(app), 2, "the finger drew nothing");

    // And the pen still draws.
    await play(app, "pen", stroke(7, { x: c.x - 60, y: c.y - 60 }, { x: c.x + 60, y: c.y - 30 }));
    await app.waitFor(`return (window.__annotations.peek(0) ?? []).filter((a) => a.kind === 'ink').length === 3`, { what: "second pen drawing" });
  });
});
