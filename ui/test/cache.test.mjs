// The queue panel's cache line: its size, and a button that prunes it and says what it freed.

import { strict as assert } from "node:assert";
import { after, before, describe, it } from "node:test";
import fs from "node:fs";
import path from "node:path";

import { missing, openProject } from "./harness.mjs";

const PROJECT = {
  version: 1, name: "cache", master: "main",
  fps: { num: 30, den: 1 }, width: 1920, height: 1080, sample_rate: 48000,
  bin: { main: { name: "Main", source: { markers: [], tracks: [] } } },
};

const why = missing();

describe("pruning the cache from the editor", { skip: why ? `skipping: ${why}` : false }, () => {
  let tmp, page, close;

  before(async () => {
    ({ tmp, page, close } = await openProject(PROJECT, {
      files: (dir) => {
        const stale = path.join(dir, ".kuma/bakes/0123456789abcdef01234567/frames");
        fs.mkdirSync(stale, { recursive: true });
        fs.writeFileSync(path.join(stale, "frame_000001.png"), Buffer.alloc(2_500_000));
      },
    }));
    await page.until(`!!document.querySelector("#topbar .queue-btn")`);
  });

  after(() => close?.());

  it("shows the cache's size in the job queue and prunes it", async () => {
    await page.eval(`document.querySelector("#topbar .queue-btn").click()`);
    const note = await page.until(`document.querySelector(".cache-size")?.textContent || ""`);
    assert.match(note, /^Cache 2\.5 MB · 1 bake, 0 frames$/);

    await page.eval(`[...document.querySelectorAll(".queue-panel button")].find(b => b.textContent === "prune cache").click()`);
    await page.until(`[...document.querySelectorAll(".q-job .q-title")].some(t => t.textContent.endsWith("· prune"))`);
    await page.until(`document.querySelector(".cache-size").textContent.startsWith("Cache 0 B")`);
    assert.ok(await page.eval(`[...document.querySelectorAll(".toast")].some(t => t.textContent === "Freed 2.5 MB")`));
    assert.equal(fs.readdirSync(path.join(tmp, ".kuma/bakes")).length, 0);
  });
});
