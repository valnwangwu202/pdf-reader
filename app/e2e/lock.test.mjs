// End-to-end test for passwords: put one on a file, change it, take it off.
// Run with: npm run e2e
import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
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
const file = join(work, "lock.pdf");
copyFileSync(join(root, "tests", "fixtures", "basic.pdf"), file);
const shot = async (app, name) => writeFileSync(join(shots, `${name}.png`), await app.screenshot());
const readable = () => readFileSync(file).includes("Chapter One");

before(startDriver);
after(stopDriver);

describe("protecting a PDF with a password", () => {
  let app;
  const ready = (a) => a.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0 && !!window.__annotations`, { what: "the document on screen" });
  const notice = () => app.run(`return document.querySelector('.notice')?.textContent ?? ''`);
  const lockTitle = () => app.run(`return document.querySelector('.lock-button').title`);

  after(() => app?.quit());

  it("puts a password on the file", async () => {
    app = await App.launch(exe, [file]);
    await ready(app);
    assert.equal(await lockTitle(), "Protect with a password");
    assert.equal(readable(), true);
    await app.click(".lock-button");
    assert.equal(await app.run(`return document.querySelector('.lock-dialog h2').textContent`), "Protect with a password");
    assert.equal(await app.run(`return !!document.querySelector('.lock-remove')`), false);
    assert.equal(await app.run(`return document.querySelector('.lock-apply').disabled`), true);
    await app.type(".lock-dialog input[aria-label='New password']", "tea at four");
    await app.type(".lock-dialog input[aria-label='New password again']", "tea at for");
    assert.match(await app.run(`return document.querySelector('.lock-dialog').textContent`), /The two do not match yet/);
    assert.equal(await app.run(`return document.querySelector('.lock-apply').disabled`), true);
    await shot(app, "lock-dialog");
    await app.run(`const i = document.querySelector(".lock-dialog input[aria-label='New password again']"); i.focus(); i.select();`);
    await app.type(".lock-dialog input[aria-label='New password again']", "tea at four");
    await app.waitFor(`return !document.querySelector('.lock-apply').disabled`, { what: "the two match" });
    await app.click(".lock-apply");
    await app.waitFor(`return !document.querySelector('.lock-dialog')`, { what: "saved and closed", timeout: 20000 });
    assert.match(await notice(), /now asks for the password/);
    assert.match(await lockTitle(), /Protected with a password/);
    assert.equal(readable(), false, "nothing in the file can be read without the password");
    // The document stays open and usable.
    assert.match(await app.runAsync(`return (await window.__backend.pageText(window.__doc.id, 0)).text`), /Chapter One/);
    await app.quit();
    app = null;
  });

  it("asks for the password when the file is opened again, then changes it", async () => {
    app = await App.launch(exe, [file]);
    await app.waitFor(`return !!document.querySelector('.modal input[type=password]')`, { what: "password prompt" });
    await app.type(".modal input[type=password]", "tea at four");
    await app.keys("\uE007");
    await ready(app);
    assert.match(await lockTitle(), /Protected with a password/);
    await app.click(".lock-button");
    assert.equal(await app.run(`return document.querySelector('.lock-dialog h2').textContent`), "Change or remove the password");
    await app.type(".lock-dialog input[aria-label='New password']", "coffee at nine");
    await app.type(".lock-dialog input[aria-label='New password again']", "coffee at nine");
    await app.click(".lock-apply");
    await app.waitFor(`return !document.querySelector('.lock-dialog')`, { what: "saved and closed", timeout: 20000 });
    await app.quit();
    app = null;
  });

  it("refuses the old password, takes the new one, and can remove it", async () => {
    app = await App.launch(exe, [file]);
    await app.waitFor(`return !!document.querySelector('.modal input[type=password]')`, { what: "password prompt" });
    await app.type(".modal input[type=password]", "tea at four");
    await app.keys("\uE007");
    await app.waitFor(`return !!document.querySelector('.modal-error')`, { what: "the old password is turned away" });
    await app.run(`const i = document.querySelector('.modal input[type=password]'); i.focus(); i.select();`);
    await app.type(".modal input[type=password]", "coffee at nine");
    await app.keys("\uE007");
    await ready(app);
    await app.click(".lock-button");
    await app.click(".lock-remove");
    await app.waitFor(`return !document.querySelector('.lock-dialog')`, { what: "saved and closed", timeout: 20000 });
    assert.match(await notice(), /Saved without a password/);
    assert.equal(await lockTitle(), "Protect with a password");
    assert.equal(readable(), true);
    await app.quit();
    app = await App.launch(exe, [file]);
    await ready(app);
    assert.equal(await app.run(`return !!document.querySelector('.modal input[type=password]')`), false);
  });
});
