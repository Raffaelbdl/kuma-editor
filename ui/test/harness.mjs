// Shared plumbing for the browser tests: finding what they need, a daemon to point at.

import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";

export const REPO = path.resolve(import.meta.dirname, "..", "..");

export function findBrowser() {
  const env = process.env.HYPERFRAMES_BROWSER_PATH;
  if (env && fs.existsSync(env)) return env;
  for (const root of ["/opt/pw-browsers", path.join(os.homedir(), ".cache/ms-playwright")]) {
    let entries = [];
    try { entries = fs.readdirSync(root); } catch { continue; }
    for (const e of entries.filter((x) => x.startsWith("chromium"))) {
      for (const rel of ["chrome-linux/headless_shell", "chrome-linux/chrome"]) {
        const p = path.join(root, e, rel);
        if (fs.existsSync(p)) return p;
      }
    }
  }
  for (const dir of (process.env.PATH ?? "").split(path.delimiter)) {
    for (const name of ["chromium", "chromium-browser", "google-chrome"]) {
      const p = path.join(dir, name);
      if (dir && fs.existsSync(p)) return p;
    }
  }
  return null;
}

const mtime = (file) => fs.statSync(file, { throwIfNoEntry: false })?.mtimeMs ?? 0;

/** The daemon to test: `KUMA_BIN` (as the desktop shell has it), else the build made last — a
 *  release build left from weeks ago must not win over today's debug one. */
export function findKuma() {
  if (process.env.KUMA_BIN) return path.resolve(process.env.KUMA_BIN);
  return ["target/release/kuma", "target/debug/kuma"].map((p) => path.join(REPO, p))
    .filter((p) => fs.existsSync(p)).sort((a, b) => mtime(b) - mtime(a))[0] ?? null;
}

function changedSince(kuma) {
  let deps;
  try { deps = fs.readFileSync(`${kuma}.d`, "utf8"); } catch { return null; }
  const built = mtime(kuma);
  const sources = deps.split("\n")[0].replace(/^.*?: /, "").match(/(?:\\ |\S)+/g) ?? [];
  return sources.map((s) => s.replaceAll("\\ ", " ")).find((s) => !fs.existsSync(s) || mtime(s) > built) ?? null;
}

export const freePort = () =>
  new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.once("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const { port } = srv.address();
      srv.close(() => resolve(port));
    });
  });

export function missing() {
  const kuma = findKuma();
  if (!kuma) return "no kuma binary (cargo build)";
  if (!fs.existsSync(kuma)) throw new Error(`KUMA_BIN names ${kuma}, which does not exist`);
  const changed = process.env.KUMA_BIN ? null : changedSince(kuma);
  if (changed) {
    throw new Error(`${path.relative(REPO, kuma)} is older than ${path.relative(REPO, changed)}: these tests would run an old daemon. ` +
      "Run `cargo build`, or name a binary in KUMA_BIN to test that one as it is.");
  }
  if (!fs.existsSync(path.join(REPO, "ui/dist/index.html"))) return "ui/dist is not built";
  return findBrowser() ? null : "no Chromium";
}

export const FAKE_ENGINE = `(() => {
  const Real = window.WebSocket;
  window.__engine = [];
  window.WebSocket = function (url, protocols) {
    if (!String(url).includes("/api/preview/ws")) return new Real(url, protocols);
    const ws = { readyState: 0, binaryType: "blob", onopen: null, onmessage: null, onclose: null, onerror: null,
      send(m) { window.__engine.push(String(m)); }, close() {} };
    // What the engine says back, for a test to put words in its mouth.
    window.__engineSocket = ws;
    setTimeout(() => {
      ws.readyState = 1;
      ws.onopen?.({});
      ws.onmessage?.({ data: JSON.stringify({ ready: true, scale: 0.5 }) });
    }, 50);
    return ws;
  };
  window.WebSocket.OPEN = 1;
})();`;

export async function startDaemon(projectFile, library) {
  const port = await freePort();
  const url = `http://127.0.0.1:${port}`;
  const proc = spawn(findKuma(), ["serve", "--project", projectFile, "--bind", `127.0.0.1:${port}`], {
    env: { ...process.env, KUMA_REPO: REPO, ...(library ? { KUMA_LIBRARY: library, XDG_DATA_HOME: fs.mkdtempSync(path.join(os.tmpdir(), "kuma-data-")) } : {}) },
    stdio: "ignore",
  });
  const deadline = Date.now() + 30_000;
  for (;;) {
    if (await fetch(`${url}/api/health`).then((r) => r.ok).catch(() => false)) break;
    if (Date.now() >= deadline) throw new Error("the daemon never answered");
    await new Promise((r) => setTimeout(r, 200));
  }
  return { url, proc };
}

export async function driver(url) {
  const port = await freePort();
  const chrome = spawn(findBrowser(), [
    "--headless", `--remote-debugging-port=${port}`, "--no-sandbox", "--hide-scrollbars",
    "--disable-gpu",
    "--window-size=1600,950", "about:blank",
  ], { stdio: "ignore" });

  const deadline = Date.now() + 30_000;
  let target = null;
  for (;;) {
    target = await fetch(`http://127.0.0.1:${port}/json/list`).then((r) => r.json()).then((l) => l.find((t) => t.type === "page")).catch(() => null);
    if (target) break;
    if (Date.now() >= deadline) { chrome.kill("SIGKILL"); throw new Error("the browser never opened a page"); }
    await new Promise((r) => setTimeout(r, 200));
  }

  const ws = new WebSocket(target.webSocketDebuggerUrl);
  const pending = new Map();
  let id = 0;
  ws.onmessage = (m) => {
    const msg = JSON.parse(m.data);
    if (msg.id && pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); }
  };
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
  const send = (method, params = {}) => new Promise((res) => { const i = ++id; pending.set(i, res); ws.send(JSON.stringify({ id: i, method, params })); });

  await send("Page.enable");
  await send("Runtime.enable");
  await send("Page.navigate", { url });

  return {
    onNewDocument(source) {
      return send("Page.addScriptToEvaluateOnNewDocument", { source });
    },
    async eval(expression) {
      const r = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
      const failed = r.result?.exceptionDetails;
      if (failed) throw new Error(`${expression}\n${failed.exception?.description ?? JSON.stringify(failed)}`);
      return r.result?.result?.value;
    },
    async until(expression, ms = 15_000) {
      const end = Date.now() + ms;
      for (;;) {
        let v, threw;
        try {
          v = await this.eval(expression);
        } catch (e) {
          threw = e;
        }
        if (v) return v;
        if (Date.now() > end) throw new Error(`timed out waiting for: ${expression}${threw ? `\nlast: ${threw.message}` : ""}`);
        await new Promise((r) => setTimeout(r, 150));
      }
    },
    dragFiles(type, x, y, files) {
      return send("Input.dispatchDragEvent", { type, x, y, data: { items: [], files, dragOperationsMask: 1 } });
    },
    mouse(type, x, y, opts = {}) {
      return send("Input.dispatchMouseEvent", { type, x, y, button: type === "mouseMoved" && !opts.held ? "none" : "left", buttons: opts.held || type === "mousePressed" ? 1 : 0, clickCount: opts.clickCount ?? 1 });
    },
    async press(key, code = key, opts = {}) {
      const vk = { " ": 32, ArrowLeft: 37, ArrowRight: 39, Tab: 9 }[key] ?? key.toUpperCase().charCodeAt(0);
      const base = { key, code, windowsVirtualKeyCode: vk, modifiers: opts.shift ? 8 : 0 };
      await send("Input.dispatchKeyEvent", { type: "keyDown", ...base, ...(key.length === 1 ? { text: key } : {}) });
      await send("Input.dispatchKeyEvent", { type: "keyUp", ...base });
    },
    async screenshot(file) {
      const r = await send("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(file, Buffer.from(r.result.data, "base64"));
    },
    close() {
      try { ws.close(); } catch { /* already gone */ }
      chrome.kill("SIGTERM");
    },
  };
}

/** A track and a clip as the format writes them; `extra` sets any field otherwise. */
export const track = (id, kind, name = kind, clips = [], extra = {}) => ({ id, kind, name, muted: false, hidden: false, transitions: [], clips, ...extra });
export const clip = (id, bin, start, end, extra = {}) => ({ id, start, end, bin, in: 0, speed: 1, volume: 1, muted: false, effects: [], label: "", ...extra });

/** `project` in a temporary folder of its own, a daemon on it and a page open at `at`. `files` puts
 *  in the folder what the project needs; `library` is a path in it, or an absolute one. */
export async function openProject(project, { files, library, at = "" } = {}) {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), `kuma-${project.name}-`));
  let daemon, page;
  const close = () => {
    page?.close();
    daemon?.proc.kill("SIGTERM");
    fs.rmSync(tmp, { recursive: true, force: true });
  };
  try {
    files?.(tmp);
    const projectFile = path.join(tmp, `${project.name}.kuma.json`);
    fs.writeFileSync(projectFile, JSON.stringify(project, null, 2));
    daemon = await startDaemon(projectFile, library && path.resolve(tmp, library));
    page = await driver(daemon.url + at);
    return { tmp, url: daemon.url, page, close };
  } catch (e) {
    close();
    throw e;
  }
}

export const have = (bin) => spawnSync(bin, ["-version"], { stdio: "ignore" }).status === 0;

export const selectClip = (page, id) => page.eval(`(() => { const c = document.querySelector('.clip[data-id="${id}"]'); const r = c.getBoundingClientRect();
  c.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: r.left + 20, clientY: r.top + 2 }));
  window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true })); return true; })()`);

export const settled = (page) => page.until(`fetch("/api/project").then(r => r.json()).then(p => p.revision).then(rev => document.querySelector("#statusline .rev").textContent.startsWith("r" + rev))`);
