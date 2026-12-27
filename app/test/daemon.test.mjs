// Finding the daemons already running, and joining one rather than starting a rival writer for its
// project.

import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { scratch } from "./helpers.mjs";

const require = createRequire(import.meta.url);
const daemon = require("../dist/daemon.js");

const { dir: tmp, write } = scratch("kuma-daemon-test-");

function fakeKuma(name, listing, { exit = 0 } = {}) {
  const mark = path.join(tmp, `${name}.served`);
  const bin = write(name, `#!/bin/sh
case "$1" in
  servers) cat <<'JSON'
${listing}
JSON
  exit ${exit};;
  serve) touch '${mark}'; exit 1;;
esac
exit 2
`, 0o755);
  return { bin, served: () => fs.existsSync(mark) };
}

const project = (name) => write(`${name}.kuma.json`, "{}");

describe("running", () => {
  it("reads what `kuma servers --json` lists", async () => {
    const listing = JSON.stringify([
      { url: "http://127.0.0.1:7455", project: "/p/a.kuma.json", pid: 12, started: 1700000000, revision: 3, answering: true },
      { url: "http://127.0.0.1:41234/", project: "/p/b.kuma.json", pid: null, started: null, revision: null, answering: false },
    ]);
    const { bin } = fakeKuma("lists", listing);
    const got = await daemon.running(bin);
    assert.equal(got.length, 2);
    assert.deepEqual(got[0], { url: "http://127.0.0.1:7455", project: "/p/a.kuma.json", pid: 12, started: 1700000000, answering: true });
    assert.equal(got[1].url, "http://127.0.0.1:41234", "a trailing slash would break `${url}/api/...`");
    assert.equal(got[1].answering, false);
  });

  it("is empty, not an error, when kuma cannot say", async () => {
    assert.deepEqual(await daemon.running(fakeKuma("fails", "[]", { exit: 1 }).bin), []);
    assert.deepEqual(await daemon.running(fakeKuma("garbage", "not json").bin), []);
    assert.deepEqual(await daemon.running(fakeKuma("object", '{"url":"x"}').bin), []);
    assert.deepEqual(await daemon.running(path.join(tmp, "no-such-kuma")), []);
  });

  it("drops entries without a url or a project", async () => {
    const { bin } = fakeKuma("partial", JSON.stringify([{ url: "http://127.0.0.1:1" }, { project: "/p" }, null]));
    assert.deepEqual(await daemon.running(bin), []);
  });
});

describe("start", () => {
  it("joins a daemon already serving the project on a spare port", async () => {
    const file = project("joined");
    const url = "http://127.0.0.1:41234";
    const kuma = fakeKuma("joins", JSON.stringify([{ url, project: file, pid: 1, started: 1, revision: 0, answering: true }]));
    const d = await daemon.start({ bin: kuma.bin, repo: tmp, projectFile: file, onExit: () => {} });
    assert.equal(d.url, url);
    assert.equal(d.child, null, "a daemon found running is left running when its window closes");
    assert.equal(kuma.served(), false, "no second writer was started");
  });

  it("does not join one that does not answer", async () => {
    const file = project("hung");
    const kuma = fakeKuma("hangs", JSON.stringify([{ url: "http://127.0.0.1:41234", project: file, pid: 1, started: 1, revision: null, answering: false }]));
    await assert.rejects(daemon.start({ bin: kuma.bin, repo: tmp, projectFile: file, onExit: () => {} }));
    assert.equal(kuma.served(), true, "it fell through to starting its own");
  });
});
