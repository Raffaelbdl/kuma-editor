// The shell itself, in Electron on a virtual display, over a stand-in for `kuma`.

import { strict as assert } from "node:assert";
import { spawn, spawnSync } from "node:child_process";
import { afterEach, describe, it } from "node:test";
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { scratch } from "./helpers.mjs";

const APP = path.resolve(import.meta.dirname, "..");
const { dir: tmp, write } = scratch("kuma-shell-test-");

/** A daemon that serves any project but one named `bad`, never answers for one named `slow`, and
 *  leaves its pid beside the project. */
const kuma = write("kuma", `#!${process.execPath}
const fs = require("node:fs");
const [cmd, , file, , bind] = process.argv.slice(2);
if (cmd === "--version") console.log("kuma 0.0.0");
else if (cmd === "servers") console.log("[]");
else if (cmd === "serve") {
  fs.writeFileSync(file + ".pid", String(process.pid));
  if (file.includes("bad")) { console.error("the project is format version 99"); process.exit(1); }
  if (file.includes("slow")) setInterval(() => {}, 1000);
  else require("node:http").createServer((req, res) => {
    if (req.url === "/api/health") return res.end(JSON.stringify({ project: file }));
    res.setHeader("content-type", "text/html");
    res.end("<title>kuma</title>");
  }).listen(Number(bind.split(":")[1]), "127.0.0.1");
}
`, 0o755);
const uiDist = path.join(tmp, "ui", "dist");

const alive = (pid) => {
  try { return process.kill(pid, 0); } catch { return false; }
};
const pidOf = (project) => Number(fs.readFileSync(`${project}.pid`, "utf8"));

async function until(what, fn) {
  const deadline = Date.now() + 10_000;
  for (;;) {
    const value = await fn();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`never happened: ${what}`);
    await new Promise((r) => setTimeout(r, 50));
  }
}

let shell = null;

/** The shell, started on `args`; `run` evaluates an expression in its main process. */
async function start(...args) {
  fs.mkdirSync(uiDist, { recursive: true });
  fs.writeFileSync(path.join(uiDist, "index.html"), "");
  const home = fs.mkdtempSync(path.join(tmp, "home-"));
  // Never the desktop these tests are run from.
  const { WAYLAND_DISPLAY: _, ...env } = process.env;
  const display = spawn("Xvfb", ["-displayfd", "3", "-screen", "0", "1600x1000x24", "-nolisten", "tcp"], { stdio: ["ignore", "ignore", "ignore", "pipe"] });
  const number = await new Promise((resolve) => display.stdio[3].once("data", (d) => resolve(String(d).trim())));
  const proc = spawn(createRequire(import.meta.url)("electron"), [
    "-r", path.join(import.meta.dirname, "shell-driver.cjs"), APP, `--user-data-dir=${home}`, "--no-sandbox", "--disable-gpu", "--ozone-platform=x11", ...args,
  ], {
    env: { ...env, DISPLAY: `:${number}`, HOME: home, KUMA_BIN: kuma, KUMA_REPO: tmp },
    stdio: ["ignore", "ignore", "ignore", "ipc"],
  });
  const exited = new Promise((resolve) => proc.once("exit", resolve));
  const pending = new Map();
  proc.on("message", ({ id, value, error }) => {
    const { resolve, reject } = pending.get(id);
    pending.delete(id);
    if (error) reject(new Error(error));
    else resolve(value);
  });
  let last = 0;
  const run = (code) => new Promise((resolve, reject) => {
    pending.set(++last, { resolve, reject });
    proc.send({ id: last, code });
  });
  shell = { proc, display, exited, run };
  return shell;
}

afterEach(async () => {
  if (!shell) return;
  shell.proc.kill("SIGTERM");
  await shell.exited;
  shell.display.kill();
  shell = null;
  // A daemon the shell left behind is a failed test's, not the next one's.
  for (const f of fs.readdirSync(tmp).filter((f) => f.endsWith(".pid"))) {
    const pid = Number(fs.readFileSync(path.join(tmp, f), "utf8"));
    if (alive(pid)) process.kill(pid, "SIGKILL");
    fs.rmSync(path.join(tmp, f));
  }
});

const skip = spawnSync("which", ["Xvfb"]).status === 0 ? false : "no Xvfb";

describe("the shell", { skip }, () => {
  it("says why a project cannot be opened", async () => {
    const { run } = await start();
    await until("the launcher", () => run(`visible().includes("kuma")`));
    const open = async (file) => {
      await run(`(asked.length = 0, page("kuma", ${JSON.stringify(`launcher.open(${JSON.stringify(file)}).catch(() => {})`)}))`);
      return run(`asked.map((a) => a.detail).join()`);
    };
    assert.match(await open(write("bad.kuma.json", "{}")), /the project is format version 99/);
    assert.match(await open(path.join(tmp, "nowhere.kuma.json")), /nowhere\.kuma\.json does not exist/);
  });

  it("stops a daemon that was still starting when it quits", async () => {
    const file = write("slow.kuma.json", '{"master":"main","bin":{}}');
    const { run, exited } = await start(file);
    const pid = await until("the daemon starts", () => fs.existsSync(`${file}.pid`) && pidOf(file));
    await run(`void setImmediate(() => electron.app.quit())`);
    await exited;
    await until("the daemon is gone", () => !alive(pid));
  });

  it("shows the launcher when a restart is cancelled", async () => {
    const file = write("restart.kuma.json", '{"master":"main","bin":{}}');
    const { run } = await start(file);
    await until("the editor", () => run(`visible().includes("restart — kuma")`));
    // Restart, then Cancel on the stale editor build.
    fs.rmSync(uiDist, { recursive: true });
    process.kill(pidOf(file));
    await until("both questions", () => run(`asked.length === 2`));
    await until("the launcher", () => run(`visible().join() === "kuma"`));
  });

  it("quits, and stops its daemon, when the last project closes", async () => {
    const file = write("last.kuma.json", '{"master":"main","bin":{}}');
    const { run, exited } = await start(file);
    await until("the editor", () => run(`visible().includes("last — kuma")`));
    const pid = pidOf(file);
    await run(`void setImmediate(() => electron.BrowserWindow.getAllWindows().find((w) => w.getTitle() === "last — kuma").close())`);
    await exited;
    await until("the daemon is gone", () => !alive(pid));
  });

  it("holds a title-bar menu open until it closes", async () => {
    const { run } = await start(write("menu.kuma.json", '{"master":"main","bin":{}}'));
    await until("the editor", () => run(`visible().includes("menu — kuma")`));
    const held = () => run(`page("menu — kuma", "globalThis.held")`);
    await run(`page("menu — kuma", "globalThis.held = true; void kumaApp.popupMenu('File', 10, 10).then(() => { held = false; })")`);
    await until("the menu", () => run(`!!menu`));
    await new Promise((r) => setTimeout(r, 300));
    assert.equal(await held(), true);
    await run(`menu.closePopup()`);
    await until("the menu closes", async () => !(await held()));
  });

  it("opens one window for a project under two paths", async () => {
    const file = write("real.kuma.json", '{"master":"main","bin":{}}');
    const link = path.join(tmp, "link.kuma.json");
    fs.symlinkSync(file, link);
    const { run } = await start(file);
    await until("the editor", () => run(`visible().includes("real — kuma")`));
    await run(`void electron.app.emit("second-instance", {}, [${JSON.stringify(link)}])`);
    await new Promise((r) => setTimeout(r, 1500));
    assert.deepEqual(await run(`visible()`), ["real — kuma"]);
  });
});
