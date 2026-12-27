// "For YouTube" in the render dialog: the subtitles of the sequence picked written as an SRT beside
// the renders.

import { strict as assert } from "node:assert";
import { after, before, describe, it } from "node:test";
import fs from "node:fs";
import path from "node:path";

import { REPO, clip, missing, openProject, track } from "./harness.mjs";

const PROJECT = {
  version: 9, name: "yt", master: "main",
  fps: { num: 30, den: 1 }, width: 320, height: 240, sample_rate: 48000,
  bin: {
    navy: { name: "Navy", source: { color: "#102030" } },
    subs: { name: "Subs", source: { overlay: "overlays/subtitles", vars: { words_per_line: 3, cues: [
      { start: 0.5, end: 1.0, text: "Hello" }, { start: 1.0, end: 1.5, text: "from" }, { start: 1.5, end: 2.0, text: "kuma." },
    ] } } },
    intro: { name: "Intro", source: { markers: [], tracks: [track("v1", "video", "v1", [clip("c1", "navy", 0, 12)]), track("o1", "overlay", "o1", [clip("s1", "subs", 0, 12)])] } },
    body: { name: "Body", source: { markers: [], tracks: [track("v2", "video", "v2", [clip("c2", "navy", 0, 20)])] } },
    main: { name: "Main", source: { markers: [], tracks: [track("v3", "video", "v3", [
      clip("m1", "intro", 0, 12), clip("m2", "body", 12, 32, { label: "The middle" }), clip("m3", "body", 32, 44),
    ])] } },
  },
};

const why = missing();

describe("exporting for YouTube from the render dialog", { skip: why ? `skipping: ${why}` : false }, () => {
  let tmp, page, close;
  const dialog = `document.querySelector("dialog.modal.render")`;
  const click = (label) => `[...${dialog}.querySelectorAll(".render-export button")].find(b => b.textContent === ${JSON.stringify(label)}).click()`;
  const note = `${dialog}.querySelector(".render-export-note").textContent`;

  before(async () => {
    ({ tmp, page, close } = await openProject(PROJECT, {
      files: (dir) => {
        fs.mkdirSync(path.join(dir, "overlays/subtitles"), { recursive: true });
        for (const f of ["overlay.json", "index.html"]) fs.copyFileSync(path.join(REPO, "library/blueprints/subtitles", f), path.join(dir, "overlays/subtitles", f));
        fs.mkdirSync(path.join(dir, "library/blueprints"), { recursive: true });
      },
      library: "library",
    }));
    await page.until(`document.querySelector("#topbar button.primary")`);
    await page.eval(`document.querySelector("#topbar button.primary").click()`);
    await page.until(`${dialog}?.querySelector(".render-export")`);
  });

  after(() => close?.());

  it("writes the master's subtitles as an SRT beside the renders", async () => {
    await page.eval(click("Export subtitles (.srt)"));
    await page.until(`${note}.includes("written")`);
    assert.equal(await page.eval(note), "1 caption written to renders/yt.srt");
    assert.equal(fs.readFileSync(path.join(tmp, "renders/yt.srt"), "utf8"), "1\n00:00:00,500 --> 00:00:02,000\nHello from kuma.\n\n");
  });

  it("shows the chapters as description timestamps", async () => {
    await page.eval(click("Copy chapters"));
    const text = `${dialog}.querySelector(".render-chapters")`;
    await page.until(`!${text}.hidden && ${text}.value`);
    assert.equal(await page.eval(`${text}.value`), "0:00 Intro\n0:12 The middle\n0:32 Body\n");
    assert.match(await page.eval(note), /^3 chapters/);    assert.deepEqual(await page.eval(`[...${dialog}.querySelectorAll(".render-export-warnings li")].map(l => l.textContent)`), []);
  });

  it("says so when the sequence picked shows no subtitles, and writes nothing", async () => {
    await page.eval(`(() => { const s = ${dialog}.querySelector(".render-pane select[title]"); s.value = "body"; s.dispatchEvent(new Event("change")); })()`);
    await page.eval(click("Export subtitles (.srt)"));
    await page.until(`${note} === "No subtitles to export."`);
    const warnings = `[...${dialog}.querySelectorAll(".render-export-warnings li")].map(l => l.textContent)`;
    assert.match((await page.eval(warnings))[0], /`subs` is not placed in anything `body` shows/);
    assert.ok(!fs.existsSync(path.join(tmp, "renders/yt-body.srt")));
    await page.eval(click("Copy chapters"));
    await page.until(`${warnings}.some(w => w.includes("places no sequence"))`);
    assert.equal(await page.eval(`${dialog}.querySelector(".render-chapters").hidden`), true);
  });
});
