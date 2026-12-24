// End-to-end test for scanned documents: read the words off the pictures, then find them.
// Run with: npm run e2e
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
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
const file = join(work, "scan.pdf");
copyFileSync(join(root, "tests", "fixtures", "scan.pdf"), file);
const shot = async (app, name) => writeFileSync(join(shots, `${name}.png`), await app.screenshot());

// Off Windows the reading is done by Tesseract; without it there is nothing to test.
let canRead = process.platform === "win32";
try {
  execFileSync("tesseract", ["--version"], { stdio: "ignore" });
  canRead = true;
} catch {
  /* not installed */
}

before(startDriver);
after(stopDriver);

describe("a scanned document", { skip: canRead ? false : "no text reader on this computer" }, () => {
  let app;
  const pageText = () => app.runAsync(`return (await window.__backend.pageText(window.__doc.id, 0)).text`);

  before(async () => {
    app = await App.launch(exe, [file]);
    await app.waitFor(`return document.querySelectorAll('.page-tiles:not(.stale) canvas.tile').length > 0`, { what: "first tiles" });
    await app.waitFor(`return !!window.__annotations`);
  });
  after(() => app?.quit());

  it("is recognised as a scan and offers to read it", async () => {
    await app.waitFor(`return !!document.querySelector('.read-button')`, { what: "the Read text button" });
    assert.match(await app.run(`return document.querySelector('.read-button').textContent`), /Read text/);
    assert.equal((await pageText()).trim(), "", "no words yet");
    await shot(app, "scan-before");
  });

  it("reads the words, after which they can be found", async () => {
    await app.click(".read-button");
    await app.waitFor(`return !document.querySelector('.read-button')`, { timeout: 60000, what: "reading to finish" });
    const text = await pageText();
    assert.ok(text.includes("Tenancy") && text.includes("landlord"), text.slice(0, 200));
    assert.equal(await app.run(`return window.__annotations.getSnapshot().dirty`), true, "there is something to save");

    await app.keys("f", { ctrl: true });
    await app.waitFor(`return !!document.querySelector('.findbar input')`, { what: "find bar" });
    await app.type(".findbar input", "landlord");
    await app.waitFor(`return document.querySelectorAll('.hit').length > 0`, { what: "highlighted matches" });
    await shot(app, "scan-read");
  });

  it("keeps the words when saved", async () => {
    await app.keys("\uE00C");
    await app.keys("s", { ctrl: true });
    await app.click(".save-overwrite");
    await app.waitFor(`return window.__annotations.getSnapshot().dirty === false`, { what: "saved" });
    assert.ok((await pageText()).includes("landlord"));
    assert.equal(await app.run(`return !!document.querySelector('.read-button')`), false, "nothing left to read");
  });
});
