// What an overlay can measure in the preview, and when.

import { strict as assert } from "node:assert";
import { after, before, describe, it } from "node:test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { driver, missing, startDaemon } from "./harness.mjs";

const TEMPLATE = `<!doctype html><html><head><style>
  html, body { margin: 0; width: 100%; height: 100%; background: transparent; }
  #root { position: absolute; inset: 0; }
  #col { width: 50%; height: 10%; }
</style></head><body>
  <div id="root" data-composition-id="probe" data-duration="4" data-width="1920" data-height="1080" data-no-timeline>
    <div id="col"></div>
  </div>
  <script>
    window.__atLoad = { w: innerWidth, h: innerHeight, col: document.getElementById("col").clientWidth };
  </script>
</body></html>`;

const PROJECT = JSON.stringify({
  version: 1, name: "ovl", master: "main",
  fps: { num: 30, den: 1 }, width: 1920, height: 1080, sample_rate: 48000,
  bin: {
    probe: { name: "Probe", source: { overlay: "overlays/probe", vars: {} } },
    main: { name: "Main", source: { markers: [], tracks: [
      { id: "o1", kind: "overlay", name: "O", muted: false, hidden: false, transitions: [],
        clips: [{ id: "oc1", start: 6, end: 10, bin: "probe", in: 0, speed: 1, volume: 1, muted: false, effects: [], label: "" }] },
    ] } },
  },
}, null, 2);

const why = missing();

describe("what an overlay can measure in the preview", { skip: why ? `skipping: ${why}` : false }, () => {
  let tmp, daemon, page;

  const OV = `document.querySelector("#preview .ov")`;
  const seen = (prop) => `getComputedStyle(${OV}).${prop}`;

  before(async () => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), "kuma-ovl-"));
    const tpl = path.join(tmp, "overlays/probe");
    fs.mkdirSync(tpl, { recursive: true });
    fs.writeFileSync(path.join(tpl, "overlay.json"), JSON.stringify({ name: "Probe", static: true }));
    fs.writeFileSync(path.join(tpl, "index.html"), TEMPLATE);
    const projectFile = path.join(tmp, "ovl.kuma.json");
    fs.writeFileSync(projectFile, PROJECT);
    daemon = await startDaemon(projectFile, path.join(tmp, "library"));
    page = await driver(daemon.url);
    await page.until(`!!document.querySelector("#preview iframe")?.contentWindow?.__atLoad`);
  });

  after(() => {
    page?.close();
    daemon?.proc.kill("SIGTERM");
    if (tmp) fs.rmSync(tmp, { recursive: true, force: true });
  });

  it("hands it the project's frame while its scripts run, off screen or not", async () => {
    // The playhead is at 0 and the clip starts at 6, so this page has never been shown.
    assert.deepEqual(await page.eval(`document.querySelector("#preview iframe").contentWindow.__atLoad`), { w: 1920, h: 1080, col: 960 },
      "a hidden overlay still lays out at the project frame; zeros here mean it was hidden with `display: none`");
    assert.equal(await page.eval(seen("visibility")), "hidden");
  });

  it("lays the hidden wrapper out rather than collapsing it", async () => {
    assert.equal(await page.eval(`${OV}.getBoundingClientRect().width > 0 && ${OV}.getBoundingClientRect().height > 0`), true);
  });

  it("shows it when the playhead reaches the clip, and hides it again after", async () => {
    const seek = (t) => `(() => {
      const tl = document.querySelector(".tl"), ruler = document.querySelector(".tl-ruler");
      const zoom = Number(document.querySelector("#timeline .tl-corner input.zoom").value);
      const r = tl.getBoundingClientRect();
      ruler.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: r.left + 150 + ${t} * zoom, clientY: r.top + 2 }));
      window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true }));
      return true;
    })()`;
    await page.eval(seek(7));
    await page.until(`${seen("visibility")} === "visible"`);
    await page.eval(seek(2));
    await page.until(`${seen("visibility")} === "hidden"`);
  });
});
