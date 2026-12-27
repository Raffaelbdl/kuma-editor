// What the shell decides before it starts anything.

import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { scratch } from "./helpers.mjs";

const require = createRequire(import.meta.url);
const kuma = require("../dist/kuma.js");
const REPO = path.resolve(import.meta.dirname, "..", "..");

const { dir: tmp } = scratch("kuma-app-test-");

const dir = (...parts) => {
  const p = path.join(tmp, ...parts);
  fs.mkdirSync(p, { recursive: true });
  return p;
};

describe("stale build detection", () => {
  const warns = (repo, version) => kuma.repoWarnings(repo, version).join(" | ");

  it("reports a binary built from a commit HEAD has passed", () => {
    assert.match(warns(REPO, "kuma 0.1.0 (657ec66c03)"), /commits behind this checkout/);
  });

  it("says nothing about a commit this repo has never seen", () => {
    assert.doesNotMatch(warns(REPO, "kuma 0.1.0 (deadbeef1234)"), /behind this checkout/);
  });

  it("says nothing when the version carries no commit", () => {
    assert.doesNotMatch(warns(REPO, "kuma 0.1.0"), /behind this checkout/);
  });

  it("reports ui/dist older than ui/src, and nothing when it is newer", () => {
    const root = dir("ui-stale");
    const distFile = path.join(dir("ui-stale", "ui", "dist"), "index.js");
    const srcFile = path.join(dir("ui-stale", "ui", "src"), "main.ts");
    fs.writeFileSync(distFile, "//");
    fs.writeFileSync(srcFile, "//");
    const touch = (f, whenMs) => fs.utimesSync(f, whenMs / 1000, whenMs / 1000);
    const now = Date.now();

    touch(distFile, now - 600_000);
    touch(srcFile, now);
    assert.match(kuma.repoWarnings(root).join(" | "), /ui\/dist is older than ui\/src/);

    touch(distFile, now);
    touch(srcFile, now - 600_000);
    assert.doesNotMatch(kuma.repoWarnings(root).join(" | "), /ui\/dist is older/);
  });

  it("calls a missing ui/dist missing, not stale", () => {
    const root = dir("ui-absent");
    const w = kuma.repoWarnings(root).join(" | ");
    assert.match(w, /ui\/dist is missing/);
    assert.doesNotMatch(w, /older than/);
  });
});
