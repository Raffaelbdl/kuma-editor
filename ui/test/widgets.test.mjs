// The inspector's colour picker, masks and effect clipboard, in a real browser against a real
// daemon.

import { strict as assert } from "node:assert";
import { after, before, describe, it } from "node:test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { REPO, driver, missing, selectClip, settled, startDaemon } from "./harness.mjs";

const why = missing();

const PROJECT = JSON.stringify({
  version: 11, name: "widgets", master: "main",
  fps: { num: 30, den: 1 }, width: 320, height: 180, sample_rate: 48000,
  bin: {
    card: { name: "Card", source: { color: "#808080" } },
    main: { name: "Main", source: { markers: [], tracks: [
      { id: "v1", kind: "video", name: "Video", muted: false, hidden: false, transitions: [], clips: [
        { id: "c1", start: 0, end: 4, bin: "card", in: 0, speed: 1, volume: 1, muted: false, label: "", effects: [{ type: "grade", curve: [[0.5, 0.6]] }] },
      ] },
    ] } },
  },
}, null, 2);

const GRADE = `fetch("/api/project").then(r => r.json()).then(p => p.bin.main.source.tracks[0].clips[0].effects[0])`;
const CARD = `fetch("/api/project").then(r => r.json()).then(p => p.bin.card.source.color)`;

const drag = (sel, [fx0, fy0], [fx1, fy1], index = 0) => `(() => {
  const t = document.querySelectorAll(${JSON.stringify(sel)})[${index}]; const r = t.getBoundingClientRect();
  const at = (fx, fy) => ({ bubbles: true, button: 0, pointerId: 1, clientX: r.left + r.width * fx, clientY: r.top + r.height * fy });
  t.dispatchEvent(new PointerEvent("pointerdown", at(${fx0}, ${fy0})));
  window.dispatchEvent(new PointerEvent("pointermove", at(${(fx0 + fx1) / 2}, ${(fy0 + fy1) / 2})));
  window.dispatchEvent(new PointerEvent("pointermove", at(${fx1}, ${fy1})));
  window.dispatchEvent(new PointerEvent("pointerup", at(${fx1}, ${fy1}))); return true; })()`;

describe("the inspector's colour picker", { skip: why ? `skipping: ${why}` : false }, () => {
  let tmp, daemon, page;

  before(async () => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), "kuma-widgets-"));
    const projectFile = path.join(tmp, "widgets.kuma.json");
    fs.writeFileSync(projectFile, PROJECT);
    daemon = await startDaemon(projectFile);
    page = await driver(daemon.url);
    await page.until(`!!document.querySelector('.clip[data-id="c1"]')`);
    await selectClip(page, "c1");
    await page.until(`!!document.querySelector('#inspector [data-prop="curve"] input')`);
  });

  after(() => {
    page?.close();
    daemon?.proc.kill("SIGTERM");
    if (tmp) fs.rmSync(tmp, { recursive: true, force: true });
  });

  it("picks a colour with alpha, and stays open while it is used", async () => {
    await page.eval(`document.querySelector('[data-sel="bin:card"]').click(), true`);
    await page.until(`!!document.querySelector("#inspector .color-swatch")`);
    await page.eval(`document.querySelector("#inspector .color-swatch").click(), true`);
    await page.until(`!!document.querySelector("#inspector .color-alpha")`);
    await page.eval(drag("#inspector .color-alpha", [0.5, 0.5], [0.5, 0.5]));
    await page.until(`${CARD}.then(c => c === "#80808080")`);
    await settled(page);
    assert.equal(await page.eval(`!!document.querySelector("#inspector .color-alpha")`), true, "the edit rebuilt the panel, and the picker is still open");
    await page.eval(`(() => { const i = document.querySelector("#inspector .color-hex"); i.value = "f00"; i.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
    await page.until(`${CARD}.then(c => c === "#ff0000")`);
  });
});

describe("copying an effect onto other clips", { skip: why ? `skipping: ${why}` : false }, () => {
  let tmp, daemon, page;
  const clip = (id, start, end, effects) => ({ id, start, end, bin: "card", in: 0, speed: 1, volume: 1, muted: false, label: "", effects });
  const COPIES = JSON.stringify({
    version: 11, name: "copies", master: "main",
    fps: { num: 30, den: 1 }, width: 320, height: 180, sample_rate: 48000,
    bin: {
      card: { name: "Card", source: { color: "#808080" } },
      main: { name: "Main", source: { markers: [], tracks: [
        { id: "v1", kind: "video", name: "Video", muted: false, hidden: false, transitions: [], clips: [
          clip("a", 0, 1, [{ type: "grade", temperature: 0.4, saturation: 0.8 }]),
          clip("b", 1, 2, [{ type: "grade", exposure: 1 }, { type: "blur", radius: 2 }]),
          clip("c", 2, 3, []),
        ] },
      ] } },
    },
  }, null, 2);
  const effects = (i) => `fetch("/api/project").then(r => r.json()).then(p => JSON.stringify(p.bin.main.source.tracks[0].clips[${i}].effects))`;

  before(async () => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), "kuma-copies-"));
    const projectFile = path.join(tmp, "copies.kuma.json");
    fs.writeFileSync(projectFile, COPIES);
    daemon = await startDaemon(projectFile);
    page = await driver(daemon.url);
    await page.until(`!!document.querySelector('.clip[data-id="a"]')`);
  });

  after(() => {
    page?.close();
    daemon?.proc.kill("SIGTERM");
    if (tmp) fs.rmSync(tmp, { recursive: true, force: true });
  });

  it("pastes a grade onto every selected clip as one edit: replacing a grade, adding one, leaving the rest", async () => {
    await selectClip(page, "a");
    await page.until(`!!document.querySelector("#inspector .fx-copy")`);
    await page.eval(`document.querySelector("#inspector .fx-copy").click(), true`);
    await selectClip(page, "b");
    await page.eval(`(() => { const c = document.querySelector('.clip[data-id="c"]'); const r = c.getBoundingClientRect();
      c.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, shiftKey: true, clientX: r.left + 20, clientY: r.top + 2 }));
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true })); return true; })()`);
    await page.until(`document.querySelectorAll(".clip.selected").length === 2`);
    const before = await page.eval(`fetch("/api/project").then(r => r.json()).then(p => p.revision)`);
    await page.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "v", ctrlKey: true, altKey: true, bubbles: true })), true`);
    await page.until(`fetch("/api/project").then(r => r.json()).then(p => p.revision > ${before})`);
    const grade = { type: "grade", temperature: 0.4, saturation: 0.8 };
    assert.deepEqual(JSON.parse(await page.eval(effects(1))), [grade, { type: "blur", radius: 2 }], "b's grade replaced, its blur kept");
    assert.deepEqual(JSON.parse(await page.eval(effects(2))), [grade], "c given one");
    assert.equal(await page.eval(`fetch("/api/project").then(r => r.json()).then(p => p.revision)`), before + 1, "one edit");
  });
});

describe("a mask: where an effect acts", { skip: why ? `skipping: ${why}` : false }, () => {
  let tmp, daemon, page;
  const EFFECTS = `fetch("/api/project").then(r => r.json()).then(p => p.bin.main.source.tracks[0].clips[0].effects)`;

  before(async () => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), "kuma-mask-"));
    const projectFile = path.join(tmp, "mask.kuma.json");
    fs.writeFileSync(projectFile, PROJECT.replace(`"effects": [{ "type": "grade", "curve": [[0.5, 0.6]] }]`, `"effects": [{ "type": "grade" }]`));
    daemon = await startDaemon(projectFile);
    page = await driver(daemon.url);
    await page.until(`!!document.querySelector('.clip[data-id="c1"]')`);
    await selectClip(page, "c1");
    await page.until(`!!document.querySelector('#inspector [data-prop="where"] select')`);
  });

  after(() => {
    page?.close();
    daemon?.proc.kill("SIGTERM");
    if (tmp) fs.rmSync(tmp, { recursive: true, force: true });
  });

  it("puts a shape in the middle of the frame", async () => {
    await page.eval(`(() => { const s = document.querySelector('#inspector [data-prop="where"] select'); s.value = "rectangle"; s.dispatchEvent(new Event("change")); return true; })()`);
    await page.until(`${EFFECTS}.then(e => !!e[0].mask)`);
    assert.deepEqual(await page.eval(`${EFFECTS}.then(e => e[0].mask)`), { shape: "rectangle", x: 80, y: 45, w: 160, h: 90, feather: 9 });
    await settled(page);
    await page.until(`!!document.querySelector('#inspector [data-prop="where"] .vec')`);
  });

  it("keys the shape at the playhead, writes into the key, and holds where it was when the last key goes", async () => {
    const where = `document.querySelector('#inspector [data-prop="where"]')`;
    const press = (label) => `[...${where}.querySelectorAll("button")].find(b => b.textContent === ${JSON.stringify(label)}).click(), true`;
    await page.eval(press("+ key"));
    await page.until(`${EFFECTS}.then(e => e[0].mask.keyframes?.length === 1)`);
    assert.deepEqual(await page.eval(`${EFFECTS}.then(e => e[0].mask.keyframes[0])`), { t: 0, x: 80, y: 45, w: 160, h: 90, rotation: 0 });
    await settled(page);
    await page.until(`${where}.textContent.includes("1 key")`);
    const setX = (v) => page.eval(`(() => { const i = ${where}.querySelector(".axis-x input"); i.focus(); i.value = "${v}"; i.dispatchEvent(new Event("change", { bubbles: true })); i.blur(); return true; })()`);
    const seek = (key) => page.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "${key}", shiftKey: ${key !== "Home"}, bubbles: true, cancelable: true })), true`);
    await setX(200);
    await page.until(`${EFFECTS}.then(e => e[0].mask.keyframes[0].x === 200)`);
    assert.equal(await page.eval(`${EFFECTS}.then(e => e[0].mask.x)`), 80);
    await settled(page);
    // Away from the key, a value makes one there that holds the rest of the shape.
    await seek("ArrowRight");
    await setX(100);
    await page.until(`${EFFECTS}.then(e => e[0].mask.keyframes.length === 2)`);
    assert.deepEqual(await page.eval(`${EFFECTS}.then(e => e[0].mask.keyframes[1])`), { t: 1, x: 100, y: 45, w: 160, h: 90, rotation: 0 });
    await settled(page);
    await page.eval(press("− key"));
    await page.until(`${EFFECTS}.then(e => e[0].mask.keyframes.length === 1 && e[0].mask.keyframes[0].x === 200)`);
    await settled(page);
    await seek("Home");
    await page.eval(press("− key"));
    await page.until(`${EFFECTS}.then(e => !e[0].mask.keyframes)`);
    assert.equal(await page.eval(`${EFFECTS}.then(e => e[0].mask.x)`), 200, "the last key gone, the shape stays where it was");
    await settled(page);
  });

  it("offers keys on a grade's light", async () => {
    await page.until(`!!document.querySelector('#inspector .kf-toggle')`);
    await page.eval(`document.querySelector('#inspector .kf-toggle').click(), true`);
    await page.until(`${EFFECTS}.then(e => (e[0].keyframes ?? []).length > 0)`);
    const key = await page.eval(`${EFFECTS}.then(e => e[0].keyframes[0])`);
    assert.deepEqual(Object.keys(key).sort(), ["exposure", "t", "temperature", "tint"]);
    await settled(page);
  });

  it("adds a second window of the same effect, and the whole picture takes the mask away", async () => {
    await page.eval(`[...document.querySelectorAll('#inspector [data-prop="where"] button')].find(b => b.textContent === "+ window").click(), true`);
    await page.until(`${EFFECTS}.then(e => e.length === 2)`);
    const second = await page.eval(`${EFFECTS}.then(e => e[1])`);
    assert.equal(second.type, "grade");
    assert.equal(second.mask.shape, "ellipse");
    await settled(page);
    await page.until(`document.querySelectorAll('#inspector [data-prop="where"] select').length === 2`);
    await page.eval(`(() => { const s = document.querySelector('#inspector [data-prop="where"] select'); s.value = ""; s.dispatchEvent(new Event("change")); return true; })()`);
    await page.until(`${EFFECTS}.then(e => !("mask" in e[0]))`);
    await settled(page);
  });
});

describe("a grade on the source: every placement's", { skip: why ? `skipping: ${why}` : false }, () => {
  let tmp, daemon, page;
  const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNoAAAAggCBd81ytgAAAABJRU5ErkJggg==", "base64");
  const ENTRY = `fetch("/api/project").then(r => r.json()).then(p => p.bin.still)`;

  before(async () => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), "kuma-entry-"));
    fs.writeFileSync(path.join(tmp, "still.png"), PNG);
    const projectFile = path.join(tmp, "entry.kuma.json");
    const p = JSON.parse(PROJECT);
    p.bin.still = { name: "Still", source: { path: "still.png", kind: "image" } };
    fs.writeFileSync(projectFile, JSON.stringify(p));
    daemon = await startDaemon(projectFile);
    page = await driver(daemon.url);
    await page.until(`!!document.querySelector('.bin-row[data-sel="bin:still"]')`);
  });

  after(() => {
    page?.close();
    daemon?.proc.kill("SIGTERM");
    if (tmp) fs.rmSync(tmp, { recursive: true, force: true });
  });

  it("adds a grade to an image entry, with no shape of its own", async () => {
    await page.eval(`document.querySelector('.bin-row[data-sel="bin:still"]').click(), true`);
    await page.until(`[...document.querySelectorAll("#inspector h3")].some(h => h.textContent === "On the source")`);
    await page.eval(`(() => { const s = [...document.querySelectorAll("#inspector select")].find(s => s.options[0]?.textContent === "+ add effect…"); s.value = "grade"; s.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
    await page.until(`${ENTRY}.then(e => e.effects?.[0]?.type === "grade")`);
    await settled(page);
    await page.until(`!!document.querySelector('#inspector [data-prop="where"]')`);
    assert.match(await page.eval(`document.querySelector('#inspector [data-prop="where"]').textContent`), /a shape goes on a clip's own grade/);
    assert.equal(await page.eval(`!!document.querySelector('#inspector .kf-toggle')`), false, "an entry's grade holds still");
  });
});

describe("adding several fonts at once", { skip: why ? `skipping: ${why}` : false }, () => {
  let tmp, daemon, page;

  before(async () => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), "kuma-fonts-"));
    const projectFile = path.join(tmp, "fonts.kuma.json");
    fs.writeFileSync(projectFile, PROJECT);
    daemon = await startDaemon(projectFile, path.join(tmp, "library"));
    page = await driver(daemon.url);
    await page.until(`!!document.querySelector("#rail .rail-key")`);
  });

  after(() => {
    page?.close();
    daemon?.proc.kill("SIGTERM");
    if (tmp) fs.rmSync(tmp, { recursive: true, force: true });
  });

  it("adds every file picked", async () => {
    const files = ["Anton/Anton-Regular.ttf", "Bebas Neue/BebasNeue-Regular.ttf"].map((f) => path.join(REPO, "library/fonts", f));
    await page.eval(`window.kumaApp = { pickFonts: async () => ${JSON.stringify(files)} }; document.querySelector('#rail .rail-key[data-panel="fonts"]').click()`);
    await page.eval(`document.querySelector('button[title^="Add font files to this project"]').click()`);
    await page.until(`document.querySelector("dialog.modal h3")?.textContent === "Add 2 fonts"`);
    await page.eval(`document.querySelector("dialog.modal form").requestSubmit()`);
    await page.until(`[...document.querySelectorAll(".toast")].some(t => t.textContent.startsWith("Added"))`);
    const project = `fetch("/api/fonts").then(r => r.json()).then(fs => fs.filter(f => f.origin === "project").map(f => f.name).sort())`;
    assert.deepEqual(await page.eval(project), ["Anton", "Bebas Neue"]);
  });
});
