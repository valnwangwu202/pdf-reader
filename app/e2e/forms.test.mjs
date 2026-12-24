// End-to-end tests for filling in forms: type and click in the real window, then check
// what the engine holds and what is drawn. Run with: npm run e2e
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
const file = join(work, "form.pdf");
copyFileSync(join(root, "tests", "fixtures", "form.pdf"), file);

const shot = async (app, name) => writeFileSync(join(shots, `${name}.png`), await app.screenshot());
/** The form as the engine has it, by field name (option buttons share a name, so those come as a list). */
const engineFields = (app) =>
  app.runAsync(`return await window.__TAURI_INTERNALS__.invoke('form_fields', { doc: window.__viewer.doc.id, page: 0 })`);
const one = (fields, name) => fields.find((f) => f.name === name);
const centreOf = (app, selector) =>
  app.run(`const r = document.querySelector(arguments[0]).getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }`, selector);
const launch = async () => {
  const app = await App.launch(exe, [file]);
  await app.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0`, { what: "first tiles" });
  await app.waitFor(`return document.querySelectorAll('.page-fields .field').length > 0`, { what: "form controls" });
  return app;
};

before(startDriver);
after(stopDriver);

describe("filling in a form", () => {
  let app;
  before(async () => {
    app = await launch();
  });
  after(() => app?.quit());

  it("lays a control over every field that can be filled in", async () => {
    const names = await app.run(`return [...document.querySelectorAll('.page-fields .field')].map((e) => e.dataset.name)`);
    // Everything except the read-only reference number.
    assert.deepEqual(names.sort(), ["comments", "contact", "contact", "country", "email", "interests", "name", "subscribe"]);
    // Each sits on top of its box on the page: the name box is 250 points wide on a 595 point page.
    const fit = await app.run(
      `const p = document.querySelector('.page[data-page="0"]').getBoundingClientRect();
       const f = document.querySelector('.field[data-name="name"]').getBoundingClientRect();
       return [(f.left - p.left) / p.width, f.width / p.width];`,
    );
    assert.ok(Math.abs(fit[0] - 180 / 595.2756) < 0.005 && Math.abs(fit[1] - 250 / 595.2756) < 0.005, JSON.stringify(fit));
    assert.equal(await app.run(`return document.querySelectorAll('.tab-dirty').length`), 0);
  });

  it("types into a text box", async () => {
    await app.clickAt(await centreOf(app, '.field[data-name="name"]'));
    await app.type('.field[data-name="name"]', "Valentine Nwangwu");
    // Enter finishes the box.
    await app.keys("\uE007");
    await app.waitFor(`return document.querySelectorAll('.tab-dirty').length === 1`, { what: "unsaved mark" });
    assert.equal(one(await engineFields(app), "name").value, "Valentine Nwangwu");
  });

  it("replaces an answer that was already there, and keeps it when moving on with Tab", async () => {
    await app.clickAt(await centreOf(app, '.field[data-name="email"]'));
    await app.run(`const e = document.querySelector('.field[data-name="email"]'); e.select();`);
    await app.type('.field[data-name="email"]', "new@example.com");
    await app.keys("\uE004");
    await app.waitFor(`return document.activeElement?.dataset?.name === 'comments'`, { what: "focus on the next box" });
    await app.type('.field[data-name="comments"]', "Please call after six.");
    await app.run(`document.activeElement.blur()`);
    await app.waitFor(
      `const f = await window.__TAURI_INTERNALS__.invoke('form_fields', { doc: window.__viewer.doc.id, page: 0 });
       return f.find((x) => x.name === 'comments').value === 'Please call after six.'`,
      { what: "comments kept" },
    ).catch(async () => assert.equal(one(await engineFields(app), "comments").value, "Please call after six."));
    assert.equal(one(await engineFields(app), "email").value, "new@example.com");
  });

  it("ticks a box and chooses an option", async () => {
    await app.clickAt(await centreOf(app, '.field[data-name="subscribe"]'));
    const first = await centreOf(app, '.field-radio[data-name="contact"]');
    await app.clickAt(first);
    await app.waitFor(`return document.querySelector('.field-radio[data-name="contact"]').getAttribute('aria-checked') === 'true'`);
    await app.run(`return window.__viewer.flushForms()`);
    const fields = await engineFields(app);
    assert.equal(one(fields, "subscribe").checked, true);
    assert.deepEqual(fields.filter((f) => f.name === "contact").map((f) => f.checked), [true, false]);
    // The partner button's control follows.
    assert.deepEqual(
      await app.run(`return [...document.querySelectorAll('.field-radio[data-name="contact"]')].map((e) => e.getAttribute('aria-checked'))`),
      ["true", "false"],
    );
  });

  it("picks from a drop-down and a list", async () => {
    await app.run(
      `for (const [name, pick] of [['country', 2], ['interests', 0]]) {
         const el = document.querySelector('.field[data-name="' + name + '"]');
         [...el.options].forEach((o, i) => (o.selected = i === pick));
         el.dispatchEvent(new Event('change', { bubbles: true }));
       }`,
    );
    await app.runAsync(`await window.__viewer.flushForms()`);
    const fields = await engineFields(app);
    assert.equal(one(fields, "country").value, "France");
    assert.deepEqual(one(fields, "interests").options.map((o) => o.selected), [true, false, false, false]);
  });

  it("leaves the form alone while a drawing tool is chosen", async () => {
    await app.click(`[data-tool="rectangle"]`);
    assert.equal(await app.run(`return getComputedStyle(document.querySelector('.field[data-name="name"]')).pointerEvents`), "none");
    await app.click(`[data-tool="rectangle"]`);
    assert.equal(await app.run(`return getComputedStyle(document.querySelector('.field[data-name="name"]')).pointerEvents`), "auto");
  });

  it("saves while a box is still being typed in, and shows the answers after reopening", async () => {
    await app.clickAt(await centreOf(app, '.field[data-name="comments"]'));
    await app.run(`document.querySelector('.field[data-name="comments"]').select()`);
    await app.type('.field[data-name="comments"]', "Typed just before saving.");
    await app.keys("s", { ctrl: true });
    await app.click(".save-overwrite");
    await app.waitFor(`return document.querySelectorAll('.tab-dirty').length === 0`, { what: "saved" });
    await shot(app, "form-filled");
    await app.quit();

    app = await launch();
    const fields = await engineFields(app);
    assert.equal(one(fields, "name").value, "Valentine Nwangwu");
    assert.equal(one(fields, "email").value, "new@example.com");
    assert.equal(one(fields, "comments").value, "Typed just before saving.");
    assert.equal(one(fields, "subscribe").checked, true);
    assert.equal(one(fields, "country").value, "France");
    assert.equal(await app.run(`return document.querySelector('.field[data-name="name"]').value`), "Valentine Nwangwu");
  });
});
