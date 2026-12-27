// The inspector's property fields, in a real browser.

import { strict as assert } from "node:assert";
import { after, before, describe, it } from "node:test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { driver, missing, selectClip, settled as caughtUp, startDaemon } from "./harness.mjs";

const clip = (effects) => ({ id: "c1", start: 0, end: 8, bin: "red", in: 0, speed: 1, volume: 1, muted: false, label: "", effects });

const PROJECT = JSON.stringify({
  version: 1, name: "props", master: "main",
  fps: { num: 30, den: 1 }, width: 1920, height: 1080, sample_rate: 48000,
  bin: {
    red: { name: "Red", source: { color: "#ff0000" } },
    main: { name: "Main", source: { markers: [], tracks: [
      { id: "v1", kind: "video", name: "Video", muted: false, hidden: false, transitions: [], clips: [
        clip([{ type: "transform", x: 0, y: 0, scale: 1, rotation: 0, opacity: 1, keyframes: [] }]),
      ] },
    ] } },
  },
}, null, 2);

const why = missing();


describe("the inspector's property fields", { skip: why ? `skipping: ${why}` : false }, () => {
  let tmp, daemon, page;

  const EFFECT = `fetch("/api/project").then(r => r.json()).then(p => p.bin.main.source.tracks[0].clips[0].effects[0])`;
  const REVISION = `fetch("/api/project").then(r => r.json()).then(p => p.revision)`;
  const reads = (sel) => `document.querySelector(${JSON.stringify(sel)} + " input").value`;

  const drag = (sel, dx, mods = {}) => `(() => {
    const el = document.querySelector(${JSON.stringify(sel)});
    const r = el.getBoundingClientRect();
    const x = r.left + 8, y = r.top + 5;
    el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: x, clientY: y }));
    for (const f of [0.5, 1]) window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: x + ${dx} * f, clientY: y, ...${JSON.stringify(mods)} }));
    window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: x + ${dx}, clientY: y }));
    return true;
  })()`;

  /** Wait for the *page* to have caught up with the document. */
  const fieldIs = (sel, text) => page.until(`document.querySelector(${JSON.stringify(sel)} + " input").value === ${JSON.stringify(text)}`);

  /** Wait for the page to have caught up with the daemon. */
  const settled = async () => {
    const rev = await page.eval(`fetch("/api/project").then(r => r.json()).then(p => p.revision)`);
    await page.until(`document.querySelector("#statusline .rev").textContent.startsWith("r${rev}")`);
  };

  const effectIs = async (key, value) => {
    try {
      await page.until(`${EFFECT}.then(e => e[${JSON.stringify(key)}] === ${JSON.stringify(value)})`, 8000);
    } catch {
      assert.deepEqual(await page.eval(`${EFFECT}.then(e => e[${JSON.stringify(key)}])`), value, `${key} never reached ${value}`);
    }
    await settled();
  };

  before(async () => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), "kuma-props-"));
    const projectFile = path.join(tmp, "props.kuma.json");
    fs.writeFileSync(projectFile, PROJECT);
    daemon = await startDaemon(projectFile);
    page = await driver(daemon.url);
    await page.until(`!!document.querySelector('.clip[data-id="c1"]')`);
    await selectClip(page, "c1");
    await page.until(`!!document.querySelector(".effect .num.axis-x")`);
  });

  after(() => {
    page?.close();
    daemon?.proc.kill("SIGTERM");
    if (tmp) fs.rmSync(tmp, { recursive: true, force: true });
  });

  it("gives the transform a position row wearing its axis colours", async () => {
    assert.deepEqual(await page.eval(`[...document.querySelectorAll(".effect .vec .num")].map(n => n.className + "|" + n.querySelector(".tag").textContent)`),
      ["num axis-x|X", "num axis-y|Y"]);
    assert.equal(await page.eval(`getComputedStyle(document.querySelector(".effect .num.axis-x .tag")).color`), "rgb(217, 87, 107)");
  });

  it("drags a number, and commits once when the drag ends", async () => {
    const before = await page.eval(REVISION);
    await page.eval(drag(".effect .num.axis-x", 20));
    await effectIs("x", 17);
    await fieldIs(".effect .num.axis-x", "17");
    assert.equal(await page.eval(REVISION), before + 1, "a drag is one edit, not one per pixel");
  });

  it("is fine with Shift and coarse with Alt", async () => {
    await page.eval(drag(".effect .num.axis-x", 20, { shiftKey: true }));
    await effectIs("x", 18.7);
    await fieldIs(".effect .num.axis-x", "18.7");
    await page.eval(drag(".effect .num.axis-x", -20, { altKey: true }));
    await effectIs("x", -150);
    await fieldIs(".effect .num.axis-x", "-150");
  });

  it("stops at the bounds the model has", async () => {
    // The validator refuses a scale of 0, so the field stops one step above it: a drag must not be
    // able to compose a patch the daemon will reject.
    await fieldIs(`[data-prop="scale"] .num`, "1");
    await page.eval(drag(`[data-prop="scale"] .num`, -500, { altKey: true }));
    await effectIs("scale", 0.01);
    await fieldIs(`[data-prop="scale"] .num`, "0.01");
  });

  it("takes a typed value, and a click that only puts a caret in costs nothing", async () => {
    const before = await page.eval(REVISION);
    // A press that never moves is a click: it focuses the field and changes nothing.
    await page.eval(drag(".effect .num.axis-y", 0));
    assert.equal(await page.eval(`document.activeElement === document.querySelector(".effect .num.axis-y input")`), true);
    assert.equal(await page.eval(REVISION), before, "a caret is not an edit");

    await page.eval(`(() => { const i = document.querySelector(".effect .num.axis-y input"); i.value = "-42.5"; i.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
    await effectIs("y", -42.5);
    assert.equal(await page.eval(reads(".effect .num.axis-y")), "-42.5");
  });
  it("keeps the field Tab moved to, through the rebuild the edit causes", async () => {
    const x = `document.querySelector(".effect .num.axis-x input")`;
    const y = `document.querySelector(".effect .num.axis-y input")`;
    const was = Number(await page.eval(`${x}.value`));
    await page.eval(`(() => { const i = ${x}; i.focus(); i.value = "7"; return true; })()`);
    await page.press("Tab");
    await effectIs("x", 7);
    await page.until(`document.activeElement === ${y}`, 3000);
    assert.equal(await page.eval(`${y}.selectionStart === 0 && ${y}.selectionEnd === ${y}.value.length`), true);
    await page.eval(`${y}.blur(), true`);
    await page.eval(`(() => { const i = ${x}; i.value = "${was}"; i.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
    await effectIs("x", was);
  });

  it("folds an effect away, and keeps it folded while you are on that clip", async () => {
    const box = `document.querySelector(".effect")`;
    const disclose = `${box}.querySelector(".disclose")`;
    const shows = (sel) => `!!document.querySelector(${JSON.stringify(sel)})?.offsetParent`;

    // Open until asked otherwise: a panel that says what it has beats three boxes to open.
    assert.equal(await page.eval(shows(".effect .effect-body")), true);
    assert.equal(await page.eval(`${disclose}.getAttribute("aria-expanded")`), "true");
    // Keyed first, because a head that can fold must say so: the strip that would otherwise tell
    // you goes away with the body.
    await page.eval(`${box}.querySelector(".head .kf-toggle").click()`);
    await page.until(`!!${box}?.querySelector(".head .kf-toggle.on")`);
    await settled();

    const before = await page.eval(REVISION);
    await page.eval(`${disclose}.click()`);
    await page.until(`${box}.classList.contains("closed")`);
    assert.equal(await page.eval(shows(".effect .effect-body")), false, "the fields are gone");
    assert.equal(await page.eval(`${disclose}.textContent.trim().startsWith("Transform")`), true, "and the head is not");
    assert.equal(await page.eval(`${disclose}.getAttribute("aria-expanded")`), "false");
    assert.equal(await page.eval(REVISION), before, "folding is looking, not editing");

    await page.eval(`(() => { const lane = document.querySelector(".tl-lane"); const r = lane.getBoundingClientRect();
      lane.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: r.right - 10, clientY: r.top + 5 }));
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true })); return true; })()`);
    await page.until(`!document.querySelector(".effect")`);
    await selectClip(page, "c1");
    await page.until(`!!document.querySelector(".effect")`);
    assert.equal(await page.eval(`${box}.classList.contains("closed")`), true);

    await page.eval(`${disclose}.click()`);
    await page.until(`!${box}.classList.contains("closed")`);
    assert.equal(await page.eval(shows(".effect .num.axis-x")), true);
  });

});

// ---------------------------------------------------------------------------------
// Keyframes.

const KEYED = JSON.stringify({
  version: 1, name: "keys", master: "main",
  fps: { num: 30, den: 1 }, width: 1920, height: 1080, sample_rate: 48000,
  bin: {
    red: { name: "Red", source: { color: "#ff0000" } },
    main: { name: "Main", source: { markers: [], tracks: [
      { id: "v1", kind: "video", name: "Video", muted: false, hidden: false, transitions: [], clips: [
        { id: "c1", start: 2, end: 10, bin: "red", in: 0, speed: 1, volume: 1, muted: false, label: "", effects: [
          { type: "transform", x: 0, y: 0, scale: 1, rotation: 0, opacity: 1, keyframes: [
            { t: 0, x: 0, y: 0, scale: 1, rotation: 0, opacity: 1 },
            { t: 4, x: 100, y: 0, scale: 1, rotation: 0, opacity: 1 },
          ] },
        ] },
      ] },
    ] } },
  },
}, null, 2);

describe("keyframes", { skip: why ? `skipping: ${why}` : false }, () => {
  let tmp, daemon, page;

  const EFFECT = `fetch("/api/project").then(r => r.json()).then(p => p.bin.main.source.tracks[0].clips[0].effects[0])`;
  const KEYS = `${EFFECT}.then(e => e.keyframes.map(k => k.t + ":" + k.x).join(" "))`;
  const X = `document.querySelector(".effect .num.axis-x input").value`;
  const button = (text) => `[...document.querySelectorAll(".effect button")].find(b => b.textContent.trim() === ${JSON.stringify(text)})`;
  const toggle = (i = 0) => `[...document.querySelectorAll(".effect")][${i}].querySelector(".head .kf-toggle")`;

  /** Wait for the page to have caught up with the daemon. */
  const settled = async () => {
    const rev = await page.eval(`fetch("/api/project").then(r => r.json()).then(p => p.revision)`);
    await page.until(`document.querySelector("#statusline .rev").textContent.startsWith("r${rev}")`);
  };

  const keysAre = async (expected) => {
    try {
      await page.until(`${KEYS}.then(s => s === ${JSON.stringify(expected)})`, 8000);
    } catch {
      assert.equal(await page.eval(KEYS), expected);
    }
    await settled();
  };
  const seek = (t) => `(() => {
    const tl = document.querySelector(".tl"), ruler = document.querySelector(".tl-ruler");
    const zoom = Number(document.querySelector("#timeline .tl-corner input.zoom").value);
    const r = tl.getBoundingClientRect();
    ruler.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: r.left + 150 + ${t} * zoom, clientY: r.top + 2 }));
    window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true }));
    return document.querySelector("#transport .time").textContent;
  })()`;
  const type = (value) => `(() => { const i = document.querySelector(".effect .num.axis-x input"); i.value = ${JSON.stringify(value)}; i.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`;

  before(async () => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), "kuma-keys-"));
    const projectFile = path.join(tmp, "keys.kuma.json");
    fs.writeFileSync(projectFile, KEYED);
    daemon = await startDaemon(projectFile);
    page = await driver(daemon.url);
    await page.until(`!!document.querySelector('.clip[data-id="c1"]')`);
    await selectClip(page, "c1");
    await page.until(`!!document.querySelector(".effect .kfs-key")`);
  });

  after(() => {
    page?.close();
    daemon?.proc.kill("SIGTERM");
    if (tmp) fs.rmSync(tmp, { recursive: true, force: true });
  });

  it("draws a key per keyframe, in the panel and on the clip", async () => {
    assert.equal(await page.eval(`document.querySelectorAll(".effect .kfs-key").length`), 2);
    assert.equal(await page.eval(`document.querySelectorAll('.clip[data-id="c1"] .kf-lane .kf').length`), 2);
  });

  it("shows the value at the playhead, not a static one", async () => {
    await page.eval(seek(4)); // two seconds into the clip: halfway between the keys
    await page.until(`${X} === "50"`);
    await page.eval(seek(6)); // on the second key
    await page.until(`${X} === "100"`);
    await page.eval(seek(2)); // the clip's own start, where the first key is
    await page.until(`${X} === "0"`);
  });

  it("writes into the key under the playhead", async () => {
    await page.eval(seek(6));
    await page.until(`${X} === "100"`);
    await page.eval(type("140"));
    await keysAre("0:0 4:140");
  });

  it("makes a key where there is none, carrying every field", async () => {
    await page.eval(seek(4));
    await page.until(`${X} === "70"`); // halfway to the edited key
    await page.eval(type("10"));
    await keysAre("0:0 2:10 4:140");
    assert.deepEqual(await page.eval(`${EFFECT}.then(e => e.keyframes[1])`), { t: 2, x: 10, y: 0, scale: 1, rotation: 0, opacity: 1 });
  });

  it("adds a key that does not move the picture", async () => {
    await page.eval(seek(3)); // one second in: between the keys at 0 and 2
    await page.until(`${X} === "5"`);
    await page.eval(`${button("+ key")}.click()`);
    await keysAre("0:0 1:5 2:10 4:140");
    assert.equal(await page.eval(X), "5", "adding a key must leave the value where it was");
  });

  it("drags a key to another time", async () => {
    const before = await page.eval(KEYS);
    const to = await page.eval(`(() => {
      const keys = [...document.querySelectorAll(".effect .kfs-key")];
      const key = keys[1], track = document.querySelector(".effect .kfs-track");
      const r = key.getBoundingClientRect(), box = track.getBoundingClientRect();
      const dx = 30, x = r.left + 4, y = r.top + 4;
      key.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: x, clientY: y }));
      for (const f of [0.5, 1]) window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: x + dx * f, clientY: y }));
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: x + dx, clientY: y }));
      // Where it was let go, in the clip's own time, on the frame grid — the same sum the
      // strip makes, rather than an assumption about where a rotated diamond's box starts.
      return Math.round((((x + dx) - box.left) / box.width) * 8 * 30) / 30;
    })()`);
    await page.until(`${KEYS}.then(s => s !== ${JSON.stringify(before)})`);
    const keys = (await page.eval(KEYS)).split(" ").map((k) => k.split(":").map(Number));
    assert.deepEqual(keys.map(([, v]) => v), [0, 5, 10, 140]);
    assert.ok(Math.abs(keys[1][0] - to) < 1e-9, `the key went to ${keys[1][0]}, not ${to}`);
    await keysAre((await page.eval(KEYS)));
  });

  it("clears the keys and keeps the value where the playhead is", async () => {
    await page.eval(seek(6));
    await page.until(`${X} === "140"`);
    assert.equal(await page.eval(`${toggle()}.classList.contains("on")`), true);
    assert.equal(await page.eval(`!!${button("Clear")}`), false);
    await page.eval(`${toggle()}.click()`);
    await keysAre("");
    assert.equal(await page.eval(`${EFFECT}.then(e => [e.x, e.scale])`).then(JSON.stringify), JSON.stringify([140, 1]));
    await page.until(`!document.querySelector(".effect .kfs-key") && !document.querySelector('.effect [data-prop="keys"]') && !${toggle()}.classList.contains("on")`);
  });

  it("starts keyframing from what the effect already does", async () => {
    await page.eval(seek(5)); // three seconds in
    await page.eval(`${toggle()}.click()`);
    await keysAre("3:140");
    assert.deepEqual(await page.eval(`${EFFECT}.then(e => e.keyframes[0])`), { t: 3, x: 140, y: 0, scale: 1, rotation: 0, opacity: 1 });
  });

  // ---- ease -----------------------------------------------------------------------
  // How a key reaches the next one.

  const setEase = (v) => `(() => { const s = document.querySelector(".kf-ease"); s.value = ${JSON.stringify(v)}; s.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`;
  const drawn = (n) => page.until(`document.querySelectorAll(".effect .kfs-key").length === ${n}`);
  const EASES = `${EFFECT}.then(e => e.keyframes.map(k => k.t + ":" + (k.ease ?? "linear")).join(" "))`;

  it("holds a value to the next key when a key eases that way", async () => {
    await page.eval(seek(8)); // six seconds in
    await page.eval(`${button("+ key")}.click()`);
    await keysAre("3:140 6:140");
    await drawn(2);
    await page.eval(type("40"));
    await keysAre("3:140 6:40");
    await page.eval(seek(6.5));
    await page.until(`${X} === "90"`);

    await page.eval(seek(5)); // back onto the first key
    await page.until(`document.querySelector(".kf-ease").disabled === false`);
    await page.eval(setEase("hold"));
    await page.until(`${EASES}.then(s => s === "3:hold 6:linear")`);
    await page.eval(seek(6.5));
    await page.until(`${X} === "140"`);
    await page.eval(seek(8));
    await page.until(`${X} === "40"`);
    await page.until(`[...document.querySelectorAll(".effect .kfs-key")].map(k => k.className).join("|") === "kfs-key hold|kfs-key"`);
  });

  it("adds a key inside a hold that keeps holding", async () => {
    await page.eval(seek(6.5)); // 4.5s in, inside the held segment
    await page.eval(`${button("+ key")}.click()`);
    await keysAre("3:140 4.5:140 6:40");
    await drawn(3);
    assert.equal(await page.eval(`${EASES}`), "3:hold 4.5:hold 6:linear", "a key put inside a hold must go on holding");
    assert.equal(await page.eval(X), "140", "and the picture must not move for it");
  });

  it("animates a blur the same way — one parameter, one key shape", async () => {
    await page.eval(`(() => { const s = [...document.querySelectorAll("#inspector select")].find(s => s.options[0]?.textContent === "+ add effect…"); s.value = "blur"; s.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
    await page.until(`document.querySelectorAll(".effect").length === 2`);
    await settled();
    const box = `[...document.querySelectorAll(".effect")][1]`;
    const BLUR = `fetch("/api/project").then(r => r.json()).then(p => JSON.stringify(p.bin.main.source.tracks[0].clips[0].effects[1].keyframes ?? null))`;
    const blurIs = async (json) => {
      try { await page.until(`${BLUR}.then(s => s === ${JSON.stringify(json)})`, 8000); }
      catch { assert.equal(await page.eval(BLUR), json); }
      await settled();
    };

    await page.eval(seek(5)); // three seconds in
    await page.eval(`${toggle(1)}.click()`);
    await blurIs('[{"t":3,"radius":4}]');
    assert.equal(await page.eval(`document.querySelectorAll('.clip[data-id="c1"] .kf-lane.blur .kf').length`), 1, "and the clip shows the blur's keys in a lane of their own");

    await page.eval(seek(9)); // seven seconds in
    await page.eval(`(() => { const i = ${box}.querySelector('[data-prop="radius"] input'); i.value = "20"; i.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
    await blurIs('[{"t":3,"radius":4},{"t":7,"radius":20}]');
    await page.eval(seek(7)); // five seconds in: halfway
    await page.until(`${box}.querySelector('[data-prop="radius"] input').value === "12"`);
  });

  it("writes no ease at all for the default", async () => {
    await page.eval(seek(5));
    await page.until(`document.querySelector(".kf-ease").value === "hold"`);
    await page.eval(setEase("linear"));
    await page.until(`${EASES}.then(s => s === "3:linear 4.5:hold 6:linear")`);
    assert.equal(await page.eval(`${EFFECT}.then(e => "ease" in e.keyframes[0])`), false);
  });
  it("moves a key by dragging it on the clip, and goes to one by clicking it", async () => {
    const dot = (i) => `[...document.querySelectorAll('.clip[data-id="c1"] .kf-lane.transform .kf')][${i}]`;
    await page.eval(`(() => { const k = ${dot(0)}; const r = k.getBoundingClientRect(); const x = r.left + 3, y = r.top + 3;
      k.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: x, clientY: y }));
      for (const f of [0.5, 1]) window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: x + 30 * f, clientY: y }));
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: x + 30, clientY: y })); return true; })()`);
    await keysAre("3.5:140 4.5:140 6:40");
    assert.equal(await page.eval(`fetch("/api/project").then(r => r.json()).then(p => p.bin.main.source.tracks[0].clips[0].start)`), 2);
    await page.eval(`(() => { const k = ${dot(1)}; const r = k.getBoundingClientRect();
      k.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: r.left + 3, clientY: r.top + 3 }));
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: r.left + 3, clientY: r.top + 3 })); return true; })()`);
    await page.until(`document.querySelector("#transport .time").textContent.startsWith("00:06.15")`); // 6s and 15 frames
  });


  it("shows the curve on request, and moves a point in two axes at once", async () => {
    const box = `[...document.querySelectorAll(".effect")][0]`;
    assert.equal(await page.eval(`!!${box}.querySelector(".kf-curve")`), false);
    await page.eval(`[...${box}.querySelectorAll(".kf-tools button")].find(b => b.textContent.trim() === "curve").click()`);
    await page.until(`${box}.querySelectorAll(".kf-point").length === 3`);
    assert.equal(await page.eval(`${box}.querySelector(".kf-curve-param").value`), "x", "the first parameter, until another is picked");
    assert.match(await page.eval(`${box}.querySelector(".kf-plot polyline").getAttribute("points")`), /^0,[\d.]+ /, "the sampled curve is drawn");

    const before = await page.eval(`${EFFECT}.then(e => e.keyframes[2])`);
    await page.eval(`(() => { const pt = [...${box}.querySelectorAll(".kf-point")][2]; const r = pt.getBoundingClientRect(); const x = r.left + 4, y = r.top + 4;
      pt.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: x, clientY: y }));
      for (const f of [0.5, 1]) window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: x - 40 * f, clientY: y - 20 * f }));
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: x - 40, clientY: y - 20 })); return true; })()`);
    await page.until(`${EFFECT}.then(e => e.keyframes[2].t < ${before.t})`);
    const after = await page.eval(`${EFFECT}.then(e => e.keyframes[2])`);
    assert.ok(after.x > before.x, `up is more: ${after.x} > ${before.x}`);
    assert.equal(Math.round(after.t * 30) / 30, after.t, "the time landed on the frame grid");
    await settled();
    assert.equal(await page.eval(`${box}.querySelectorAll(".kf-point").length`), 3);
  });

  it("lands every marker for one instant on the same pixel", async () => {
    // Clicking a key in the strip seeks to it, so the playhead is exactly on that key and every
    // marker drawn for that instant must agree.
    await page.eval(`(() => { const k = document.querySelector(".effect .kfs-key"); const r = k.getBoundingClientRect();
      k.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: r.left + 4, clientY: r.top + 4 }));
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: r.left + 4, clientY: r.top + 4 })); return true; })()`);
    await page.until(`[...document.querySelectorAll(".effect button")].find(b => b.textContent.trim() === "− key").disabled === false`);
    const mids = await page.eval(`(() => {
      const mid = (sel) => { const e = document.querySelector(sel); if (!e) return null; const r = e.getBoundingClientRect(); return +((r.left + r.right) / 2).toFixed(2); };
      return {
        strip: [mid(".effect .kfs-head"), mid(".effect .kfs-key")],
        curve: [mid(".kf-plot-head"), mid(".kf-point")],
        timeline: [mid(".tl-playhead"), mid('.clip[data-id="c1"] .kf-lane.transform .kf')],
      };
    })()`);
    for (const [where, [head, key]] of Object.entries(mids)) {
      assert.ok(head !== null && key !== null, `${where}: both markers are drawn`);
      assert.equal(head, key, `${where}: the playhead and the key it sits on`);
    }
  });

  it("has no ease on the last key, and says where the one you want lives", async () => {
    const times = await page.eval(`${EFFECT}.then(e => e.keyframes.map(k => k.t))`);
    await page.eval(seek(2 + times[times.length - 1])); // the clip starts at 2s
    await page.until(`document.querySelector(".kf-ease").disabled === true`);
    assert.match(await page.eval(`document.querySelector(".kf-hint").textContent`), /last key reaches nothing/);
    await page.eval(seek(2 + times[0]));
    await page.until(`document.querySelector(".kf-ease").disabled === false`);
    assert.equal(await page.eval(`document.querySelector(".kf-hint").textContent`), "");
    assert.equal(await page.eval(`[...document.querySelectorAll(".effect label")].some(l => l.textContent === "Ease → next")`), true);
  });
});

// ---------------------------------------------------------------------------------
// Which effects a clip is offered: only the ones that can act on it. A colour shows and never
// sounds; a song sounds and never shows.

function silentWav(file) {
  const samples = 8000, data = samples * 2, b = Buffer.alloc(44 + data);
  b.write("RIFF", 0); b.writeUInt32LE(36 + data, 4); b.write("WAVE", 8); b.write("fmt ", 12);
  b.writeUInt32LE(16, 16); b.writeUInt16LE(1, 20); b.writeUInt16LE(1, 22); b.writeUInt32LE(8000, 24);
  b.writeUInt32LE(16000, 28); b.writeUInt16LE(2, 32); b.writeUInt16LE(16, 34); b.write("data", 36); b.writeUInt32LE(data, 40);
  fs.writeFileSync(file, b);
}

const OFFERED = JSON.stringify({
  version: 5, name: "offered", master: "main",
  fps: { num: 30, den: 1 }, width: 1920, height: 1080, sample_rate: 48000,
  bin: {
    red: { name: "Red", source: { color: "#ff0000" } },
    song: { name: "Song", source: { path: "song.wav", kind: "audio" } },
    main: { name: "Main", source: { markers: [], tracks: [
      { id: "v1", kind: "video", name: "Video", muted: false, hidden: false, transitions: [], clips: [
        { id: "c1", start: 0, end: 4, bin: "red", in: 0, speed: 1, volume: 1, muted: false, label: "", effects: [{ type: "volume", gain: 0.5 }] },
      ] },
      { id: "a1", kind: "audio", name: "Audio", muted: false, hidden: false, transitions: [], clips: [
        { id: "c2", start: 0, end: 1, bin: "song", in: 0, speed: 1, volume: 1, muted: true, label: "", effects: [] },
      ] },
    ] } },
  },
}, null, 2);

describe("the effects a clip is offered", { skip: why ? `skipping: ${why}` : false }, () => {
  let tmp, daemon, page;

  const ADD = `[...document.querySelectorAll("#inspector select")].find(s => s.options[0]?.textContent === "+ add effect…")`;
  const offered = () => page.eval(`[...${ADD}.options].slice(1).map(o => o.value).join(" ")`);
  const labels = () => page.eval(`[...document.querySelectorAll("#inspector .field > label")].map(l => l.textContent).join(" ")`);

  before(async () => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), "kuma-offered-"));
    silentWav(path.join(tmp, "song.wav"));
    const projectFile = path.join(tmp, "offered.kuma.json");
    fs.writeFileSync(projectFile, OFFERED);
    daemon = await startDaemon(projectFile);
    page = await driver(daemon.url);
    await page.until(`!!document.querySelector('.clip[data-id="c2"]')`);
  });

  after(() => {
    page?.close();
    daemon?.proc.kill("SIGTERM");
    if (tmp) fs.rmSync(tmp, { recursive: true, force: true });
  });

  it("offers a colour the picture's effects (nothing to freeze), and says a volume on it does nothing", async () => {
    await selectClip(page, "c1");
    await page.until(`!!document.querySelector(".effect")`);
    assert.equal(await offered(), "transform crop blend blur color grade fade mlt");
    assert.equal(await page.eval(`document.querySelector(".effect").classList.contains("inert")`), true);
    assert.match(await page.eval(`document.querySelector(".effect .disclose").title`), /has no sound/);
    assert.doesNotMatch(await labels(), /Volume|Muted/);
  });

  it("adds a grade, writes one channel of a wheel, and leaves an emptied LUT out", async () => {
    const GRADE = `fetch("/api/project").then(r => r.json()).then(p => p.bin.main.source.tracks[0].clips[0].effects[1])`;
    const settled = () => caughtUp(page);
    const type = (sel, value) => page.eval(`(() => { const i = document.querySelector(${JSON.stringify(sel)}); i.value = ${JSON.stringify(value)}; i.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
    fs.writeFileSync(path.join(tmp, "look.cube"), "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n");
    await page.eval(`(() => { const s = ${ADD}; s.value = "grade"; s.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
    await page.until(`!!document.querySelector('.effect [data-prop="lift"]')`);
    await settled();
    await type('.effect [data-prop="lift"] .num.axis-y input', "0.1");
    await page.until(`${GRADE}.then(e => e.lift?.g === 0.1)`);
    assert.deepEqual(await page.eval(`${GRADE}.then(e => e.lift)`), { r: 0, g: 0.1, b: 0 });
    await settled();
    await type('.effect [data-prop="look"] input', "look.cube");
    await page.until(`${GRADE}.then(e => e.look === "look.cube")`);
    await settled();
    await type('.effect [data-prop="look"] input', "");
    await page.until(`${GRADE}.then(e => !("look" in e))`);
    assert.equal(await page.eval(`${GRADE}.then(e => e.lift.g)`), 0.1);
  });

  it("writes a grade's curves by hand: the tone curve always, the others from a list", async () => {
    const GRADE = `fetch("/api/project").then(r => r.json()).then(p => p.bin.main.source.tracks[0].clips[0].effects[1])`;
    const field = (key) => `document.querySelector('.effect [data-prop="${key}"] input')`;
    const type = (key, value) => page.eval(`(() => { const i = ${field(key)}; i.value = ${JSON.stringify(value)}; i.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
    await caughtUp(page);
    assert.equal(await page.eval(`!!${field("curve")} && !${field("hue_sat")}`), true);
    await type("curve", "[0.25, 0.2], [0.75, 0.8]");
    await page.until(`${GRADE}.then(e => JSON.stringify(e.curve) === "[[0.25,0.2],[0.75,0.8]]")`);
    await caughtUp(page);
    await type("curve", "");
    await page.until(`${GRADE}.then(e => !e.curve?.length)`);
    await caughtUp(page);
    assert.equal(await page.eval(`!!${field("curve")}`), true, "emptied, and still there to fill");
    await page.eval(`(() => { const s = document.querySelector(".effect .add-curve"); s.value = "hue_sat"; s.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
    await page.until(`!!${field("hue_sat")}`);
    await type("hue_sat", "[0.6, -0.4]");
    await page.until(`${GRADE}.then(e => JSON.stringify(e.hue_sat) === "[[0.6,-0.4]]")`);
    assert.equal(await page.eval(`[...document.querySelector(".effect .add-curve").options].some(o => o.value === "hue_sat")`), false);
  });

  it("offers a song the sound's effects, muted or not", async () => {
    await selectClip(page, "c2");
    await page.until(`!!${ADD} && document.querySelector("#inspector h3 .mono")?.textContent === "c2"`);
    assert.equal(await offered(), "audio_fade volume limiter auto_level high_pass eq compressor mlt");
    assert.equal(await page.eval(`${ADD}.options[1].textContent`), "audio fade");
    assert.match(await labels(), /Volume.*Muted/);
  });

  it("adds a volume as a plain gain, with a diamond to animate it and no keys row", async () => {
    await page.eval(`(() => { const s = ${ADD}; s.value = "volume"; s.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
    const VOL = `fetch("/api/project").then(r => r.json()).then(p => JSON.stringify(p.bin.main.source.tracks[1].clips[0].effects))`;
    await page.until(`${VOL}.then(s => s === '[{"type":"volume","gain":1}]')`);
    await page.until(`!!document.querySelector('.effect [data-prop="gain"]')`);
    assert.equal(await page.eval(`!!document.querySelector('.effect [data-prop="keys"]')`), false, "static until asked");
    assert.equal(await page.eval(`document.querySelector(".effect .head .kf-toggle").classList.contains("on")`), false);
  });

  it("offers the open sequence the effects on its mix when nothing is selected", async () => {
    await page.eval(`fetch("/api/project/patch", { method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ patch: [{ op: "replace", path: "/bin/main/source/tracks/1/clips/0/muted", value: false }] }) }).then(r => r.ok)`);
    await page.until(`fetch("/api/project").then(r => r.json()).then(p => p.revision).then(rev => document.querySelector("#statusline .rev").textContent.startsWith("r" + rev))`);
    await page.eval(`(() => { const lane = document.querySelector(".tl-lane"); const r = lane.getBoundingClientRect();
      lane.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: r.right - 10, clientY: r.top + 5 }));
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true })); return true; })()`);
    await page.until(`!!${ADD} && !document.querySelector("#inspector h3 .mono")`);
    assert.match(await page.eval(`[...document.querySelectorAll("#inspector h3")].map(h => h.textContent).join(" | ")`), /Master “Main” — on its mix/);
    assert.equal(await offered(), "volume limiter auto_level high_pass eq compressor");
    await page.eval(`(() => { const s = ${ADD}; s.value = "limiter"; s.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
    const STAGE = `fetch("/api/project").then(r => r.json()).then(p => JSON.stringify(p.bin.main.source.effects))`;
    await page.until(`${STAGE}.then(s => s === '[{"type":"limiter","ceiling":-1,"attack":5,"release":50}]')`);
    await page.until(`!!document.querySelector('.effect [data-prop="ceiling"]')`);
  });
});
