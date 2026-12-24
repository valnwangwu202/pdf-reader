// End-to-end test for Edit PDF: change, restyle, delete and add the page's own words.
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
const file = join(work, "edit.pdf");
copyFileSync(join(root, "tests", "fixtures", "embedded-fonts.pdf"), file);
const shot = async (app, name) => writeFileSync(join(shots, `${name}.png`), await app.screenshot());

const ENTER = "\uE007";
const ESCAPE = "\uE00C";

before(startDriver);
after(stopDriver);

describe("editing the words of a PDF", () => {
  let app;
  /** The middle of the outlined stretch holding exactly these words. */
  const middleOf = (text) =>
    app.run(
      `const el = [...document.querySelectorAll('.page[data-page="0"] .edit-line')].find((e) => e.dataset.text === ${JSON.stringify(text)});
       if (!el) return null;
       const r = el.getBoundingClientRect();
       return { x: r.left + r.width / 2, y: r.top + r.height / 2, left: r.left, right: r.right };`,
    );
  const texts = () => app.run(`return [...document.querySelectorAll('.page[data-page="0"] .edit-line')].map((e) => e.dataset.text)`);
  const pageText = () => app.runAsync(`return (await window.__backend.pageText(window.__doc.id, 0)).text`);
  /** Replaces what is in the typing box, then presses a key (Enter unless told otherwise). */
  const type = async (text, key = ENTER) => {
    await app.run(`const i = document.querySelector('.edit-input'); i.focus(); i.select();`);
    await app.type(".edit-input", text);
    await app.keys(key);
  };

  before(async () => {
    app = await App.launch(exe, [file]);
    await app.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0`, { what: "first tiles" });
    await app.waitFor(`return !!window.__annotations`);
  });
  after(() => app?.quit());

  it("outlines the words once Edit PDF is turned on", async () => {
    assert.equal(await app.run(`return document.querySelectorAll('.edit-line').length`), 0);
    assert.match(await app.run(`return document.querySelector('.edit-button').textContent`), /Edit PDF/);
    await app.click(".edit-button");
    await app.waitFor(`return document.querySelectorAll('.page[data-page="0"] .edit-line').length > 10`, { what: "outlined words" });
    assert.equal(await app.run(`return window.__viewer.getTool()`), "edit");
    assert.ok((await texts()).includes("Tenancy Agreement"));
    assert.ok((await app.run(`return document.querySelectorAll('.edit-line.locked').length`)) > 0, "bullet marks are not offered");
    await shot(app, "edit-outlines");
  });

  it("changes words in place, keeping the document's own font", async () => {
    await app.clickAt(await middleOf("Made on 3 March 2026 between the parties named below"));
    await app.waitFor(`return document.activeElement?.classList.contains('edit-input')`, { what: "typing box" });
    assert.equal(await app.run(`return document.querySelector('.edit-input').value`), "Made on 3 March 2026 between the parties named below");
    assert.match(await app.run(`return document.querySelector('.edit-font').selectedOptions[0].textContent`), /Document font \(Caladea\)/);
    await app.waitFor(`return document.querySelectorAll('.edit-font option').length > 3`, { what: "the list of fonts" });
    await shot(app, "edit-typing");
    await type("Made on 6 March 2026 between the named parties");
    await app.waitFor(`return [...document.querySelectorAll('.edit-line')].some((e) => e.dataset.text === 'Made on 6 March 2026 between the named parties')`, { what: "the new words" });
    assert.equal(await app.run(`return !!document.querySelector('.line-editor')`), false);
    const text = await pageText();
    assert.ok(text.includes("Made on 6 March 2026 between the named parties") && !text.includes("3 March"), "the page itself changed");
    assert.equal(await app.run(`return window.__annotations.getSnapshot().dirty`), true, "there is something to save");
    assert.equal(await app.run(`return document.querySelector('.notice')?.textContent ?? ''`).then((t) => /closest match/.test(t)), false, "no font had to be swapped");
  });

  it("a bold word stays bold and the rest of its line moves along", async () => {
    const before = await middleOf("the deposit is held under a");
    await app.clickAt(await middleOf("Important:"));
    await app.waitFor(`return document.activeElement?.classList.contains('edit-input')`, { what: "typing box" });
    assert.equal(await app.run(`return document.querySelector('.edit-bold').classList.contains('on')`), true);
    await type("Note:");
    await app.waitFor(`return [...document.querySelectorAll('.edit-line')].some((e) => e.dataset.text === 'Note:')`, { what: "the new word" });
    const after = await middleOf("the deposit is held under a");
    assert.ok(after.left < before.left - 10, `the rest closed up: ${before.left} to ${after.left}`);
  });

  it("uses a font and size chosen from the list", async () => {
    await app.clickAt(await middleOf("Tenancy Agreement"));
    await app.waitFor(`return document.activeElement?.classList.contains('edit-input')`, { what: "typing box" });
    await app.waitFor(`return [...document.querySelectorAll('.edit-font option')].some((o) => o.value === 'DejaVu Serif')`, { what: "the list of fonts" });
    await app.run(
      `const set = (el, value, type) => { el.value = value; el.dispatchEvent(new Event(type, { bubbles: true })); };
       set(document.querySelector('.edit-font'), 'DejaVu Serif', 'change');
       set(document.querySelector('.edit-size'), '20', 'input');`,
    );
    assert.match(await app.run(`return document.querySelector('.edit-input').style.fontFamily`), /DejaVu Serif/);
    await type("Lease Agreement");
    await app.waitFor(`return [...document.querySelectorAll('.edit-line')].some((e) => e.dataset.text === 'Lease Agreement')`, { what: "the new title" });
    const lines = await app.runAsync(`return await window.__backend.textLines(window.__doc.id, 0)`);
    const title = lines.find((l) => l.text === "Lease Agreement");
    assert.equal(title.font, "DejaVu Serif");
    assert.ok(Math.abs(title.size - 20) < 0.2, `size ${title.size}`);
  });

  it("Escape leaves the words alone", async () => {
    await app.clickAt(await middleOf("1. The parties"));
    await app.waitFor(`return document.activeElement?.classList.contains('edit-input')`, { what: "typing box" });
    await type("Something else", ESCAPE);
    await app.waitFor(`return !document.querySelector('.line-editor')`);
    assert.ok((await texts()).includes("1. The parties"));
    assert.equal(await app.run(`return window.__viewer.getTool()`), "edit", "still editing");
  });

  it("deletes words", async () => {
    const count = (await texts()).length;
    await app.clickAt(await middleOf("reasonable notice."));
    await app.waitFor(`return document.activeElement?.classList.contains('edit-input')`, { what: "typing box" });
    await app.click(".edit-delete");
    await app.waitFor(`return document.querySelectorAll('.page[data-page="0"] .edit-line').length === ${count - 1}`, { what: "one stretch fewer" });
    assert.ok(!(await texts()).includes("reasonable notice."));
  });

  it("adds new words on an empty spot", async () => {
    const count = (await texts()).length;
    const spot = await app.run(
      `const r = document.querySelector('.page[data-page="0"]').getBoundingClientRect(); const s = r.width / window.__doc.pages[0].w;
       return { x: r.left + 330 * s, y: r.top + 62 * s };`,
    );
    await app.clickAt(spot);
    await app.waitFor(`return document.activeElement?.classList.contains('edit-input')`, { what: "typing box" });
    assert.equal(await app.run(`return document.querySelector('.edit-input').value`), "");
    assert.equal(await app.run(`return !!document.querySelector('.edit-delete')`), false);
    await app.waitFor(`return document.querySelector('.edit-font').value !== ''`, { what: "a font to start with" });
    await type("DRAFT copy");
    await app.waitFor(`return document.querySelectorAll('.page[data-page="0"] .edit-line').length === ${count + 1}`, { what: "one stretch more" });
    assert.ok((await pageText()).includes("DRAFT copy"));
    await app.waitFor(`const p = document.querySelector('.page[data-page="0"]'); return !p.querySelector('.page-tiles.stale')`, { what: "page redrawn" });
    await shot(app, "edit-done");
  });

  it("Undo takes an edit back and Redo makes it again", async () => {
    const count = (await texts()).length;
    const has = (words) => `[...document.querySelectorAll('.page[data-page="0"] .edit-line')].some((e) => e.dataset.text === '${words}')`;
    await app.keys("z", { ctrl: true });
    await app.waitFor(`return !${has("DRAFT copy")}`, { what: "the added words gone" });
    assert.ok(!(await pageText()).includes("DRAFT copy"));
    // One more step back: the deleted words return.
    await app.keys("z", { ctrl: true });
    await app.waitFor(`return ${has("reasonable notice.")}`, { what: "the deleted words back" });
    assert.equal((await texts()).length, count);
    await app.keys("y", { ctrl: true });
    await app.waitFor(`return !${has("reasonable notice.")}`, { what: "the deletion made again" });
    await app.click(".redo-button");
    await app.waitFor(`return ${has("DRAFT copy")}`, { what: "the words added again" });
    assert.equal((await texts()).length, count);
    assert.equal(await app.run(`return window.__annotations.getSnapshot().canRedo`), false);
  });

  it("saves the edits into the file", async () => {
    await app.click(".edit-button");
    await app.waitFor(`return document.querySelectorAll('.edit-line').length === 0 && window.__viewer.getTool() === 'select'`, { what: "editing off" });
    await app.keys("s", { ctrl: true });
    await app.click(".save-overwrite");
    await app.waitFor(`return window.__annotations.getSnapshot().dirty === false`, { what: "saved" });
    const text = await pageText();
    for (const words of ["Made on 6 March 2026 between the named parties", "Note:", "Lease Agreement", "DRAFT copy"]) assert.ok(text.includes(words), `${words} is in the saved file`);
    assert.ok(!text.includes("Tenancy Agreement"));
    // Text edits can be taken back until the file is saved, not after.
    assert.equal(await app.run(`return window.__annotations.getSnapshot().canUndo`), false);
  });
});
