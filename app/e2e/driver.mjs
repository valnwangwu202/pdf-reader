// A minimal WebDriver client for driving the real app through tauri-driver.
// No dependencies: it speaks the W3C WebDriver protocol over fetch.
import { spawn } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";

const PORT = 4444;
const BASE = `http://127.0.0.1:${PORT}`;
const ELEMENT = "element-6066-11e4-a52e-4f735466cecf";

let driverProcess = null;

export async function startDriver() {
  if (driverProcess) return;
  driverProcess = spawn("tauri-driver", ["--port", String(PORT)], { stdio: "ignore" });
  for (let i = 0; i < 50; i++) {
    try {
      const r = await fetch(`${BASE}/status`);
      if (r.ok) return;
    } catch {
      // not up yet
    }
    await sleep(100);
  }
  throw new Error("tauri-driver did not start");
}

export function stopDriver() {
  driverProcess?.kill();
  driverProcess = null;
}

async function call(method, path, body) {
  const response = await fetch(`${BASE}${path}`, {
    method,
    headers: { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const json = await response.json();
  if (!response.ok) {
    const e = json.value ?? {};
    throw new Error(`${method} ${path}: ${e.error ?? response.status} ${e.message ?? ""}`);
  }
  return json.value;
}

export class App {
  static async launch(application, args = []) {
    const value = await call("POST", "/session", {
      capabilities: { alwaysMatch: { browserName: "wry", "tauri:options": { application, args } } },
    });
    return new App(value.sessionId);
  }

  constructor(session) {
    this.session = session;
  }

  quit() {
    return call("DELETE", `/session/${this.session}`).catch(() => undefined);
  }

  /** Runs a function body in the page and returns its result. */
  run(script, ...args) {
    return call("POST", `/session/${this.session}/execute/sync`, { script, args });
  }

  /** Runs a function body that returns a promise. */
  runAsync(script, ...args) {
    return call("POST", `/session/${this.session}/execute/async`, {
      script: `const done = arguments[arguments.length - 1]; (async () => { ${script} })().then(done, (e) => done({ __error: String(e) }));`,
      args,
    });
  }

  async find(selector) {
    const value = await call("POST", `/session/${this.session}/element`, { using: "css selector", value: selector });
    return value[ELEMENT];
  }

  async click(selector) {
    const id = await this.find(selector);
    await call("POST", `/session/${this.session}/element/${id}/click`, {});
  }

  async type(selector, text) {
    const id = await this.find(selector);
    await call("POST", `/session/${this.session}/element/${id}/value`, { text });
  }

  /** Presses keys with optional modifiers, e.g. keys("f", { ctrl: true }). */
  async keys(key, { ctrl = false, shift = false } = {}) {
    const actions = [];
    if (ctrl) actions.push({ type: "keyDown", value: "\uE009" });
    if (shift) actions.push({ type: "keyDown", value: "\uE008" });
    actions.push({ type: "keyDown", value: key }, { type: "keyUp", value: key });
    if (shift) actions.push({ type: "keyUp", value: "\uE008" });
    if (ctrl) actions.push({ type: "keyUp", value: "\uE009" });
    await call("POST", `/session/${this.session}/actions`, { actions: [{ type: "key", id: "kb", actions }] });
    await call("DELETE", `/session/${this.session}/actions`);
  }

  /** Presses the mouse at one viewport point, moves to another and releases. */
  async drag(from, to, steps = 6) {
    const actions = [
      { type: "pointerMove", duration: 0, x: Math.round(from.x), y: Math.round(from.y) },
      { type: "pointerDown", button: 0 },
    ];
    for (let i = 1; i <= steps; i++) {
      actions.push({
        type: "pointerMove",
        duration: 20,
        x: Math.round(from.x + ((to.x - from.x) * i) / steps),
        y: Math.round(from.y + ((to.y - from.y) * i) / steps),
      });
    }
    actions.push({ type: "pointerUp", button: 0 });
    await call("POST", `/session/${this.session}/actions`, {
      actions: [{ type: "pointer", id: "mouse", parameters: { pointerType: "mouse" }, actions }],
    });
    await call("DELETE", `/session/${this.session}/actions`);
  }

  async clickAt(point, count = 1) {
    const actions = [{ type: "pointerMove", duration: 0, x: Math.round(point.x), y: Math.round(point.y) }];
    for (let i = 0; i < count; i++) actions.push({ type: "pointerDown", button: 0 }, { type: "pointerUp", button: 0 });
    await call("POST", `/session/${this.session}/actions`, {
      actions: [{ type: "pointer", id: "mouse", parameters: { pointerType: "mouse" }, actions }],
    });
    await call("DELETE", `/session/${this.session}/actions`);
  }

  /** The app's windows, as handles to pass to switchTo. */
  async windows() {
    return call("GET", `/session/${this.session}/window/handles`);
  }

  /** Makes later calls act on this window. */
  async switchTo(handle) {
    await call("POST", `/session/${this.session}/window`, { handle });
  }

  /** Makes the window this size, in pixels. */
  async resize(width, height) {
    await call("POST", `/session/${this.session}/window/rect`, { width, height });
  }

  async screenshot() {
    return Buffer.from(await call("GET", `/session/${this.session}/screenshot`), "base64");
  }

  /** Polls until the page-side predicate returns something truthy, and returns it. */
  async waitFor(script, { timeout = 8000, args = [], what = script } = {}) {
    const deadline = Date.now() + timeout;
    let last;
    while (Date.now() < deadline) {
      last = await this.run(script, ...args);
      if (last) return last;
      await sleep(80);
    }
    throw new Error(`timed out waiting for: ${what} (last value: ${JSON.stringify(last)})`);
  }
}

export { sleep };
