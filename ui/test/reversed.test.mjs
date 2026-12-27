// A reversed clip on the timeline: its filmstrip and waveform show what melt plays.

import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import { after, before, describe, it } from "node:test";
import path from "node:path";

import { clip, have, missing, openProject, track } from "./harness.mjs";

const CLIPS = [
  clip("back", "steps", 0, 4, { speed: -1 }), clip("fast", "steps", 4, 7, { in: 2, speed: -2.2 }),
  clip("half", "steps", 7, 11, { in: 1, speed: -0.5 }), clip("plain", "steps", 11, 15, { in: 3 }),
];
const PROJECT = {
  version: 11, name: "reversed", master: "main",
  fps: { num: 30, den: 1 }, width: 64, height: 64, sample_rate: 48000,
  bin: {
    steps: { name: "Steps", source: { path: "steps.mov", kind: "video" }, meta: { duration: 10, width: 64, height: 64, fps: { num: 30, den: 1 }, has_audio: true } },
    main: { name: "Main", source: { markers: [], tracks: [
      track("v1", "video", "V", CLIPS, { transitions: [{ from: "half", to: "plain", kind: "dissolve", duration: 1 }] }),
    ] } },
  },
};

const why = missing() ?? (have("melt") ? null : "no melt") ?? (have("ffmpeg") ? null : "no ffmpeg");

/** The step (two seconds of the file) a grey level stands for. */
const step = (grey) => Math.round((grey - 20) / 40);

describe("a reversed clip on the timeline", { skip: why ? `skipping: ${why}` : false }, () => {
  let url, page, close;

  before(async () => {
    ({ url, page, close } = await openProject(PROJECT, {
      files: (dir) => {
        // A shade per two seconds, which is one frame of the filmstrip each; sound in the first two.
        const ff = spawnSync("ffmpeg", ["-v", "error", "-f", "lavfi", "-i", "nullsrc=s=64x64:r=30:d=10,format=rgb24,geq=r='20+40*floor(T/2)':g='20+40*floor(T/2)':b='20+40*floor(T/2)'",
          "-f", "lavfi", "-i", "sine=f=440:d=2", "-c:v", "mjpeg", "-q:v", "2", "-c:a", "pcm_s16le", path.join(dir, "steps.mov")], { encoding: "utf8" });
        assert.equal(ff.status, 0, ff.stderr);
      },
    }));
    await page.until(`document.querySelectorAll(".clip .strip > div").length > 0 && document.querySelectorAll(".clip canvas.wave").length === 4`);
  });

  after(() => close?.());

  it("draws the frames melt shows at each moment, whatever the speed", async () => {
    const drawn = await page.eval(`[...document.querySelectorAll(".clip")].flatMap(c => [...c.querySelectorAll(".strip > div")].map(f => {
      const w = parseFloat(f.style.width);
      return { id: c.dataset.id, at: (parseFloat(f.style.left) + w / 2) / parseFloat(c.style.width), step: Math.round(-parseFloat(f.style.backgroundPosition) / w) };
    }))`);
    // Every other tile (a sample takes 32 times), at the moment it is centred on: not one its clip's
    // end cuts off, nor one the dissolve (10.5 to 11.5) blends.
    const tiles = drawn.map((f) => { const c = CLIPS.find((c) => c.id === f.id); return { ...f, t: c.start + f.at * (c.end - c.start) }; })
      .filter((f, i) => i % 2 === 0 && f.at < 1 && !(f.t > 10.5 && f.t < 11.5));
    const asked = await fetch(`${url}/api/sample/job`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ t0: 0, times: tiles.map((f) => f.t) }) }).then((r) => r.json());
    let job;
    do {
      await new Promise((r) => setTimeout(r, 50));
      job = await fetch(`${url}/api/jobs/${asked.job}`).then((r) => r.json());
    } while (job.state === "running");
    assert.equal(job.state, "done", job.message);
    const { samples } = job.result;
    const shown = samples.map((s) => step(spawnSync("ffmpeg", ["-v", "error", "-i", s.path, "-f", "rawvideo", "-pix_fmt", "gray", "-"]).stdout[2080]));
    const say = (steps) => tiles.map((f, i) => `${f.id}@${f.t.toFixed(2)}:${steps[i]}`);
    assert.ok(new Set(tiles.map((f) => f.id)).size === CLIPS.length && new Set(shown).size > 2, say(shown).join(" "));
    assert.deepEqual(say(tiles.map((f) => f.step)), say(shown));
  });

  it("draws the sound where it is heard", async () => {
    const loud = (id) => page.eval(`(() => {
      const w = document.querySelector('.clip[data-id="${id}"] canvas.wave');
      const px = w.getContext("2d").getImageData(0, 0, w.width, w.height).data;
      return [0.25, 0.75].map(f => { let n = 0; for (let y = 0; y < w.height; y++) if (px[(y * w.width + Math.floor(f * w.width)) * 4 + 3]) n++; return n > 0; });
    })()`);
    // Drawn once the peaks are in, after the clip itself.
    await page.until(`(() => { const w = document.querySelector('.clip[data-id="back"] canvas.wave'); return w.getContext("2d").getImageData(0, 0, w.width, w.height).data.some(Boolean); })()`);
    assert.deepEqual(await loud("back"), [false, true]);
    assert.deepEqual(await loud("plain"), [false, false]);
  });
});
