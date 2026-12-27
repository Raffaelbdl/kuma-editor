// The dock, in a real browser with real pointer input: panels dragged by their tabs into another
// group, beside one, beside the frame; a seam dragged.

import { strict as assert } from "node:assert";
import { after, before, describe, it } from "node:test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { driver, missing, startDaemon } from "./harness.mjs";

const PROJECT = JSON.stringify({
  version: 1, name: "dock", master: "main",
  fps: { num: 30, den: 1 }, width: 1920, height: 1080, sample_rate: 48000,
  bin: { main: { name: "Main", source: { markers: [], tracks: [] } } },
});

const why = missing();

describe("the dock", { skip: why ? `skipping: ${why}` : false }, () => {
  let tmp, daemon, page;
  const GROUPS = `[...document.querySelectorAll(".dock-group:not([hidden])")].map(g => [...g.querySelectorAll(".dock-tab")].map(t => t.dataset.panel + (t.classList.contains("on") ? "*" : "")).join("+")).join(" | ")`;
  const box = (sel) => page.eval(`(() => { const r = document.querySelector(${JSON.stringify(sel)}).getBoundingClientRect(); return [r.left, r.top, r.width, r.height]; })()`);
  const key = (k) => page.eval(`(window.dispatchEvent(new KeyboardEvent("keydown", { key: ${JSON.stringify(k)}, bubbles: true })), true)`);
  const drag = async ([x0, y0], [x1, y1]) => {
    await page.mouse("mouseMoved", x0, y0);
    await page.mouse("mousePressed", x0, y0);
    for (let i = 1; i <= 8; i++) await page.mouse("mouseMoved", x0 + ((x1 - x0) * i) / 8, y0 + ((y1 - y0) * i) / 8, { held: true });
    await page.mouse("mouseReleased", x1, y1);
  };
  const tab = async (panel) => { const [x, y, w, h] = await box(`.dock-tab[data-panel="${panel}"]`); return [x + w / 2, y + h / 2]; };
  const group = (panel) => box(`.dock-group:has(.dock-tab[data-panel="${panel}"])`);

  before(async () => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), "kuma-dock-"));
    const projectFile = path.join(tmp, "dock.kuma.json");
    fs.writeFileSync(projectFile, PROJECT);
    daemon = await startDaemon(projectFile);
    page = await driver(daemon.url);
    await page.until(`!!document.querySelector(".dock-tab")`);
    await page.eval(`(localStorage.clear(), location.reload(), true)`);
    await page.until(`!!document.querySelector(".dock-tab")`);
  });

  after(() => {
    page?.close();
    daemon?.proc.kill("SIGTERM");
    if (tmp) fs.rmSync(tmp, { recursive: true, force: true });
  });

  it("starts as power always was: the side panels as tabs, the inspector, the timeline", async () => {
    assert.equal(await page.eval(GROUPS), "bin*+blueprints+fonts+markers+history+queue | inspector* | timeline*");
  });

  it("holds still until the panels are let move, from the foot of the rail", async () => {
    const [x, y, w, h] = await group("timeline");
    await drag(await tab("queue"), [x + w / 2, y + h / 2]);
    await new Promise((r) => setTimeout(r, 300));
    assert.equal(await page.eval(GROUPS), "bin+blueprints+fonts+markers+history+queue* | inspector* | timeline*");
    assert.equal(await page.eval(`!!document.querySelector("#app.dock-locked")`), true);
    await page.eval(`document.querySelector("#rail .rail-key.lock").click()`);
    await page.until(`!document.querySelector("#app.dock-locked") && document.querySelector("#rail .rail-key.lock.free")`);
    await page.eval(`document.querySelector('.dock-tab[data-panel="bin"]').dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0 })); window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true })); true`);
    await page.until(`${GROUPS}.startsWith("bin*")`);
  });

  it("joins a group when a tab is dropped on its middle", async () => {
    const [x, y, w, h] = await group("timeline");
    await drag(await tab("queue"), [x + w / 2, y + h / 2]);
    await page.until(`${GROUPS} === "bin*+blueprints+fonts+markers+history | inspector* | timeline+queue*"`);
  });

  it("splits a group when a tab is dropped on its edge", async () => {
    const [x, y, w, h] = await group("inspector");
    await drag(await tab("history"), [x + w / 2, y + h - 8]);
    await page.until(`${GROUPS} === "bin*+blueprints+fonts+markers | inspector* | history* | timeline+queue*"`);
    const [, iy, , ih] = await group("inspector");
    const [, hy, , hh] = await group("history");
    assert.ok(ih > 40 && hh > 40, `both have room: ${ih}, ${hh}`);
    assert.ok(hy >= iy + ih - 2, "history is below the inspector");
  });

  it("goes beside the frame when dropped on the frame's edge", async () => {
    const [x, y, , h] = await box("#center");
    await drag(await tab("markers"), [x + 12, y + h / 2]);
    await page.until(`${GROUPS} === "bin*+blueprints+fonts | markers* | inspector* | history* | timeline+queue*"`);
    const [px, , pw] = await group("markers");
    const [cx] = await box("#center");
    assert.ok(px + pw <= cx + 2, "markers is left of the frame");
  });

  it("is resized by the seam beside it", async () => {
    const [, , w0] = await group("bin");
    const [gx, gy, , gh] = await box('[data-group="g-side"] + .dock-grip');
    await drag([gx, gy + gh / 2], [gx + 60, gy + gh / 2]);
    const [, , w1] = await group("bin");
    assert.ok(Math.abs(w1 - w0 - 60) < 3, `${w0} → ${w1}`);
  });

  it("comes back where it was closed from, by its letter", async () => {
    await page.eval(`document.querySelector('.dock-group:has(.dock-tab[data-panel="inspector"]) .dock-head button[title^="Close"]').click()`);
    await page.until(`${GROUPS} === "bin*+blueprints+fonts | markers* | history* | timeline+queue*"`);
    await key("i");
    await page.until(`${GROUPS}.includes("inspector*")`);
    const [ix] = await group("inspector");
    const [cx, , cw] = await box("#center");
    assert.ok(ix >= cx + cw - 2, "the inspector is right of the frame");
  });

  it("changes nothing when a tab is dropped off the dock", async () => {
    const before = await page.eval(GROUPS);
    const [x, y, w] = await box("#topbar");
    await drag(await tab("queue"), [x + w / 2, y + 10]);
    assert.equal(await page.eval(GROUPS), before);
    assert.equal(await page.eval(`!!document.querySelector(".dock-ghost, #dock-drop")`), false);
  });

  it("drops a panel this build no longer has from a stored arrangement", async () => {
    await page.eval(`(() => {
      const t = JSON.parse(localStorage.getItem("kuma.dock"));
      const group = (n) => n.kind === "group" ? n : (n.children ?? []).map(group).find(Boolean);
      const g = group(t);
      g.tabs.push("agent", "scopes");
      g.active = "agent";
      localStorage.setItem("kuma.dock", JSON.stringify(t));
      location.reload();
      return true;
    })()`);
    await page.until(`document.readyState === "complete" && !!document.querySelector(".dock-tab")`);
    assert.equal(await page.eval(`!!document.querySelector('[data-panel="agent"], [data-panel="scopes"]')`), false);
    assert.ok((await page.eval(GROUPS)).startsWith("bin*+blueprints+fonts"));
  });

  it("docks a panel an older build left floating, once", async () => {
    const before = await page.eval(GROUPS);
    await page.eval(`(() => {
      const drop = (n) => n.kind === "group" ? { ...n, tabs: n.tabs.filter((t) => t !== "inspector") } : n.children ? { ...n, children: n.children.map(drop) } : n;
      localStorage.setItem("kuma.dock", JSON.stringify(drop(JSON.parse(localStorage.getItem("kuma.dock")))));
      localStorage.setItem("kuma.panels.power", JSON.stringify({ open: ["inspector", "scopes"], geom: {} }));
      window.old = true; location.reload(); return true;
    })()`);
    await page.until(`!window.old && !!document.querySelector('.dock-tab.on[data-panel="inspector"]')`);
    assert.equal(await page.eval(`localStorage.getItem("kuma.panels.power")`), null);
    assert.equal((await page.eval(GROUPS)).split("inspector").length, before.split("inspector").length);
  });

  it("keeps the arrangement across a reload, and the rail brings a tab to the front", async () => {
    const before = await page.eval(GROUPS);
    await page.eval(`(location.reload(), true)`);
    await page.until(`!!document.querySelector(".dock-tab")`);
    assert.equal(await page.eval(GROUPS), before);
    await page.eval(`document.querySelector('#rail .rail-key[data-panel="blueprints"]').click()`);
    await page.until(`${GROUPS}.startsWith("bin+blueprints*+fonts")`);
  });
});
