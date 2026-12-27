// Moving clips as a block, in a real browser.

import { strict as assert } from "node:assert";
import { after, before, describe, it } from "node:test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { driver, missing, startDaemon } from "./harness.mjs";

const track = (id, kind, name, clips = []) => ({ id, kind, name, muted: false, hidden: false, transitions: [], clips });
const clip = (id, bin, start, end) => ({ id, start, end, bin, in: 0, speed: 1, volume: 1, muted: false, effects: [], label: "" });

/** `a` on video and `b` on audio are staggered on purpose. */
const PROJECT = JSON.stringify({
  version: 1, name: "groups", master: "main",
  fps: { num: 30, den: 1 }, width: 1920, height: 1080, sample_rate: 48000,
  bin: {
    red: { name: "Red", source: { color: "#ff0000" } },
    main: { name: "Main", source: { markers: [], tracks: [
      track("v1", "video", "Video", [clip("a", "red", 1, 5)]),
      track("v2", "video", "Video 2", [clip("c", "red", 6, 8)]),
      track("v3", "video", "Video 3"),
      track("a1", "audio", "Audio", [clip("b", "red", 0, 4)]),
    ] } },
  },
}, null, 2);

const why = missing();

describe("clip groups", { skip: why ? `skipping: ${why}` : false }, () => {
  let tmp, daemon, page;

  const CLIPS = `fetch("/api/project").then(r => r.json()).then(p => p.bin.main.source.tracks
    .flatMap(t => t.clips.map(c => c.id + "@" + c.start + "-" + c.end + (c.group ? ":" + c.group : ""))).sort().join(" "))`;
  const GROUP = (id) => `fetch("/api/project").then(r => r.json()).then(p => p.bin.main.source.tracks
    .flatMap(t => t.clips).find(c => c.id === ${JSON.stringify(id)})?.group ?? "")`;
  const WHERE = `fetch("/api/project").then(r => r.json()).then(p => p.bin.main.source.tracks
    .flatMap(t => t.clips.map(c => t.id + "/" + c.id + "@" + c.start)).sort().join(" "))`;
  const REVISION = `fetch("/api/project").then(r => r.json()).then(p => p.revision)`;
  const SELECTED = `[...document.querySelectorAll("#timeline .clip.selected")].map(c => c.dataset.id).sort().join(",")`;

  const clipsAre = async (expected) => {
    try { await page.until(`${CLIPS}.then(s => s === ${JSON.stringify(expected)})`, 8000); }
    catch { assert.equal(await page.eval(CLIPS), expected); }
  };
  const whereIs = async (expected) => {
    try { await page.until(`${WHERE}.then(s => s === ${JSON.stringify(expected)})`, 8000); }
    catch { assert.equal(await page.eval(WHERE), expected); }
    const on = expected.split(" ").map((s) => s.split("/"));
    for (const [tid, rest] of on) {
      await page.until(`document.querySelector('.clip[data-id="${rest.split("@")[0]}"]:not(.ghost)')?.closest(".tl-track")?.dataset.tid === ${JSON.stringify(tid)}`);
    }
  };

  const pointer = (selector, dx = 0, modifiers = {}) => `(() => {
    const e = document.querySelector(${JSON.stringify(selector)});
    const r = e.getBoundingClientRect();
    e.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: r.left + ${dx}, clientY: r.top + 2, ...${JSON.stringify(modifiers)} }));
    window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true }));
    return true;
  })()`;
  const selectClip = (id) => pointer(`.clip[data-id="${id}"]`, 20);
  const addClip = (id) => pointer(`.clip[data-id="${id}"]`, 20, { ctrlKey: true });
  const ACTION = (label) => `([...document.querySelectorAll("#inspector .insp-actions button")].find(b => b.textContent.trim() === ${JSON.stringify(label)}) ?? null)`;
  const key = (k, mods = {}) => `window.dispatchEvent(new KeyboardEvent("keydown", { key: ${JSON.stringify(k)}, ctrlKey: true, bubbles: true, ...${JSON.stringify(mods)} })) || true`;

  const dragClip = (id, dx) => `(() => {
    const el = document.querySelector('.clip[data-id="${id}"]:not(.ghost)');
    const r = el.getBoundingClientRect();
    const x = r.left + 20, y = r.top + 6;
    el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: x, clientY: y }));
    for (const f of [0.5, 1]) window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: x + ${dx} * f, clientY: y }));
    window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: x + ${dx}, clientY: y }));
    return true;
  })()`;

  const dragToTrack = (id, dx, tid) => `(() => {
    const el = document.querySelector('.clip[data-id="${id}"]:not(.ghost)');
    const row = document.querySelector('.tl-track[data-tid="${tid}"]');
    const r = el.getBoundingClientRect(), rr = row.getBoundingClientRect();
    const x = r.left + 20, y = r.top + 6;
    el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: x, clientY: y }));
    for (const f of [0.5, 1]) row.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: x + ${dx} * f, clientY: rr.top + 5 }));
    window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: x + ${dx}, clientY: rr.top + 5 }));
    return true;
  })()`;

  before(async () => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), "kuma-groups-"));
    const projectFile = path.join(tmp, "groups.kuma.json");
    fs.writeFileSync(projectFile, PROJECT);
    daemon = await startDaemon(projectFile);
    page = await driver(daemon.url);
    await page.until(`!!document.querySelector('.clip[data-id="a"]')`);
    await page.until(`document.querySelector("#timeline .tl-corner input.zoom").value === "60"`);
  });

  after(() => {
    page?.close();
    daemon?.proc.kill("SIGTERM");
    if (tmp) fs.rmSync(tmp, { recursive: true, force: true });
  });

  it("moves a selection of ungrouped clips as one", async () => {
    await page.eval(selectClip("a"));
    await page.eval(addClip("b"));
    await page.until(`${SELECTED} === "a,b"`);
    const before = await page.eval(REVISION);
    await page.eval(dragClip("a", 120)); // two seconds at 60px/s
    await clipsAre("a@3-7 b@2-6 c@6-8");
    assert.equal(await page.eval(REVISION), before + 1, "one patch, as a group's move is");
    await page.until(`${SELECTED} === "a,b"`);
    await page.eval(dragClip("a", -120));
    await clipsAre("a@1-5 b@0-4 c@6-8");
  });

  it("collapses to the clip you pressed when the press turns out to be a click", async () => {
    await page.until(`${SELECTED} === "a,b"`);
    await page.eval(selectClip("a"));
    await page.until(`${SELECTED} === "a"`);
  });

  it("drags one clip onto another track", async () => {
    await page.eval(selectClip("a"));
    await page.until(`${SELECTED} === "a"`);
    await page.eval(dragToTrack("a", 0, "v2"));
    await whereIs("a1/b@0 v2/a@1 v2/c@6");
    await page.eval(dragToTrack("a", 0, "v1"));
    await whereIs("a1/b@0 v1/a@1 v2/c@6");
  });

  it("shifts a block by whole tracks, keeping the shape it has across them", async () => {
    await page.eval(selectClip("a"));
    await page.eval(addClip("c"));
    await page.until(`${SELECTED} === "a,c"`);
    const before = await page.eval(REVISION);
    await page.eval(dragToTrack("a", 0, "v2"));
    await whereIs("a1/b@0 v2/a@1 v3/c@6");
    assert.equal(await page.eval(REVISION), before + 1, "one patch, tracks and all");
    await page.eval(dragToTrack("a", 0, "v1"));
    await whereIs("a1/b@0 v1/a@1 v2/c@6");
    await page.eval(selectClip("a"));
    await page.until(`${SELECTED} === "a"`);
  });

  it("groups the selected clips, across the tracks they are on", async () => {
    await page.eval(selectClip("a"));
    await page.eval(addClip("b"));
    await page.until(`${SELECTED} === "a,b"`);
    assert.equal(await page.eval(`${ACTION("Group")} !== null`), true, "the inspector offers it");
    await page.eval(key("g"));
    await page.until(`${GROUP("a")}.then(g => !!g)`);
    const g = await page.eval(GROUP("a"));
    assert.equal(await page.eval(GROUP("b")), g, "one group, whatever tracks its clips are on");
    assert.equal(await page.eval(GROUP("c")), "", "and nothing else joins it");
    assert.equal(await page.eval(`document.querySelectorAll("#timeline .clip.grouped").length`), 2);
  });

  it("selects the whole group when you click any of it", async () => {
    await page.eval(`(() => { const lane = document.querySelector('.tl-track[data-tid="v2"] .tl-lane'); const r = lane.getBoundingClientRect();
      lane.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: r.right - 10, clientY: r.top + 5 }));
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true })); return true; })()`);
    await page.until(`${SELECTED} === ""`);
    await page.eval(selectClip("b"));
    await page.until(`${SELECTED} === "a,b"`);
    assert.match(await page.eval(`document.querySelector("#inspector h3").textContent`), /Clip\s*b/);
  });

  it("moves the block when you drag one of it, in one patch", async () => {
    const before = await page.eval(REVISION);
    await page.eval(dragClip("a", 120)); // two seconds at 60px/s
    await clipsAre("a@3-7:g1 b@2-6:g1 c@6-8");
    assert.equal(await page.eval(REVISION), before + 1, "a block is one edit: half a group having moved is not a state");
  });

  it("stops the block when its earliest clip reaches 0, not the one you are dragging", async () => {
    await page.eval(dragClip("a", -240));
    await clipsAre("a@1-5:g1 b@0-4:g1 c@6-8");
  });

  it("gives a pasted copy a group of its own", async () => {
    await page.eval(selectClip("a"));
    await page.until(`${SELECTED} === "a,b"`);
    const had = await page.eval(`[...document.querySelectorAll("#timeline .clip:not(.ghost)")].map(c => c.dataset.id)`);
    await page.eval(key("c"));
    await page.eval(key("v"));
    await page.until(`(() => { const s = document.querySelector("#timeline .clip.selected"); return !!s && !${JSON.stringify(had)}.includes(s.dataset.id); })()`);
    const groups = await page.eval(`fetch("/api/project").then(r => r.json()).then(p => p.bin.main.source.tracks
      .flatMap(t => t.clips).filter(c => !${JSON.stringify(had)}.includes(c.id)).map(c => c.group))`);
    assert.equal(groups.length, 2, "the copy is the whole group, because selecting one selected both");
    assert.equal(groups[0], groups[1], "and it is a group");
    assert.notEqual(groups[0], "g1", "its own, or the copy would move with the original forever");
  });

  it("lists the shortcuts, on ? and from the top bar", async () => {
    await page.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "?", bubbles: true })) || true`);
    await page.until(`!!document.querySelector("dialog.modal .shortcuts")`);
    const rows = await page.eval(`[...document.querySelectorAll("dialog.modal .sc-row")].map(r => r.querySelector(".sc-keys").textContent + " = " + r.querySelector(".sc-what").textContent)`);
    assert.ok(rows.some((r) => r.startsWith("Ctrl+G ")), `grouping is listed: ${rows.join(" | ")}`);
    assert.ok(rows.some((r) => r.startsWith("Space ")), "and so is the transport");
    assert.ok(rows.some((r) => r.startsWith("Drag a clip =")), `and the gestures: ${rows.join(" | ")}`);
    assert.deepEqual(await page.eval(`[...document.querySelectorAll("dialog.modal h4")].map(h => h.textContent)`), ["Panels", "Transport", "Editing", "Workbench and viewer"]);
    await page.eval(`document.querySelector("dialog.modal .modal-actions button").click()`);
    await page.until(`!document.querySelector("dialog.modal")`);
    await page.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true, bubbles: true }))`);
    await page.until(`!!document.querySelector(".palette input")`);
    await page.eval(`(() => { const i = document.querySelector(".palette input"); i.value = "shortcuts"; i.dispatchEvent(new Event("input")); i.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); return true; })()`);
    await page.until(`!!document.querySelector("dialog.modal .shortcuts")`);
    await page.eval(`document.querySelector("dialog.modal .modal-actions button").click()`);
    await page.until(`!document.querySelector("dialog.modal")`);
  });

  it("ungroups, and leaves nothing behind in the document", async () => {
    await page.eval(selectClip("a"));
    await page.until(`${SELECTED} === "a,b"`);
    await page.until(`${ACTION("Ungroup")} !== null`);
    await page.eval(key("g", { shiftKey: true }));
    await page.until(`${GROUP("a")}.then(g => g === "")`);
    assert.equal(await page.eval(GROUP("b")), "", "the whole group goes, since selecting one selects them all");
    assert.equal(await page.eval(`fetch("/api/project").then(r => r.json()).then(p => "group" in p.bin.main.source.tracks[0].clips[0])`), false);
  });
});
