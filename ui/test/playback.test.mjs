// Playback stops when the timeline it plays is no longer the one open, in a real browser.

import { strict as assert } from "node:assert";
import { after, before, describe, it } from "node:test";

import { FAKE_ENGINE, clip, missing, openProject, track } from "./harness.mjs";

const PROJECT = {
  version: 1, name: "playback", master: "main",
  fps: { num: 30, den: 1 }, width: 320, height: 180, sample_rate: 48000,
  bin: {
    red: { name: "Red", source: { color: "#ff0000" } },
    main: { name: "Main", source: { markers: [], tracks: [track("v1", "video", "v1", [clip("a", "red", 0, 20)])] } },
    intro: { name: "Intro", source: { markers: [], tracks: [track("v2", "video", "v2", [clip("b", "red", 0, 5)])] } },
  },
};

const why = missing();

describe("playback", { skip: why ? `skipping: ${why}` : false }, () => {
  let page, close;
  const SENT = `window.__engine.filter(m => m === "play" || m === "pause").join(" ")`;
  const PLAYING = `document.querySelector("#transport button.icon[data-playing]")?.dataset.playing`;
  const key = (k, code) => page.eval(`(window.dispatchEvent(new KeyboardEvent("keydown", { key: ${JSON.stringify(k)}, code: ${JSON.stringify(code ?? k)}, bubbles: true })), true)`);

  before(async () => {
    ({ page, close } = await openProject(PROJECT));
    await page.onNewDocument(FAKE_ENGINE);
    await page.eval(`(location.reload(), true)`);
    await page.until(`!!window.__engine && document.querySelectorAll("#library .bin-row").length === 3`);
    await page.until(`document.querySelector(".stage .badge").textContent.startsWith("engine")`);
  });

  after(() => close?.());

  it("plays and pauses on Space", async () => {
    await key(" ", "Space");
    await page.until(`${PLAYING} === "true" && ${SENT} === "play"`);
    await key(" ", "Space");
    await page.until(`${PLAYING} === "false" && ${SENT} === "play pause"`);
  });

  it("stops when another sequence is opened from the bin", async () => {
    await page.eval(`(window.__engine.length = 0, true)`);
    await key(" ", "Space");
    await page.until(`${PLAYING} === "true" && ${SENT} === "play"`);
    await page.eval(`(document.querySelector('#library .bin-row[data-sel="bin:intro"]').dispatchEvent(new MouseEvent("dblclick", { bubbles: true })), true)`);
    // The page's own answer, not the daemon's: until it has one, a click on the other tab does nothing.
    await page.until(`document.querySelector("#editor-tabs .etab.on")?.textContent.includes("Intro")`);
    await page.until(`${SENT} === "play pause" && ${PLAYING} === "false"`);
  });

  it("stops when a sequence tab is clicked", async () => {
    await page.eval(`(window.__engine.length = 0, true)`);
    await key(" ", "Space");
    await page.until(`${PLAYING} === "true" && ${SENT} === "play"`);
    await page.eval(`[...document.querySelectorAll("#editor-tabs .etab")].find(t => t.textContent.includes("Main")).click()`);
    await page.until(`fetch("/api/sequence").then(r => r.json()).then(j => j.current === "main")`);
    await page.until(`${SENT} === "play pause" && ${PLAYING} === "false"`);
    await page.until(`document.querySelector("#editor-tabs .etab.on")?.textContent.includes("Main")`);
  });

  const STARTING = `document.querySelector("#transport button.icon[data-playing]")?.dataset.starting`;
  const BADGE = `document.querySelector(".stage .badge").textContent`;
  const say = (j) => page.eval(`(window.__engineSocket.onmessage({ data: ${JSON.stringify(JSON.stringify(j))} }), true)`);
  const frame = (f) => page.eval(`(async () => {
    const c = document.createElement("canvas"); c.width = 16; c.height = 9;
    const jpeg = await new Promise((r) => c.toBlob(r, "image/jpeg")).then((b) => b.arrayBuffer());
    const buf = new Uint8Array(8 + jpeg.byteLength);
    new DataView(buf.buffer).setBigInt64(0, BigInt(${f}), true);
    buf.set(new Uint8Array(jpeg), 8);
    window.__engineSocket.onmessage({ data: buf.buffer });
    return true;
  })()`);

  it("says it is starting, and what on, until the first frame", async () => {
    await key(" ", "Space");
    await page.until(`${PLAYING} === "true" && ${STARTING} === "true" && ${BADGE}.startsWith("starting")`);
    await say({ waiting: "for the timeline to load" });
    await page.until(`${BADGE}.includes("for the timeline to load")`);
    await say({ playing: true });
    await page.until(`${BADGE}.includes("rendering the first frame")`);
    await frame(3);
    await page.until(`${STARTING} === "false" && ${PLAYING} === "true" && ${BADGE}.startsWith("engine")`);
    await key(" ", "Space");
    await page.until(`${PLAYING} === "false"`);
  });

  it("turns back off when the engine refuses to play, and says why", async () => {
    await key(" ", "Space");
    await page.until(`${PLAYING} === "true" && ${STARTING} === "true"`);
    await say({ refused: "no timeline loaded" });
    await page.until(`${PLAYING} === "false" && ${STARTING} === "false"`);
    await page.until(`[...document.querySelectorAll("#toasts .toast")].some((t) => t.textContent.includes("no timeline loaded"))`);
  });
});
