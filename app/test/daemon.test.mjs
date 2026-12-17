// Finding the daemons already running, and joining one rather than starting a rival
// writer for its project. A stand-in `kuma` answers `servers --json` and a small HTTP
// server plays the daemon, so neither a Rust build nor a real daemon is needed.

import { strict as assert } from "node:assert";
import { after, describe, it } from "node:test";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const daemon = require("../dist/daemon.js");

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "kuma-daemon-test-"));
after(() => fs.rmSync(tmp, { recursive: true, force: true }));

/** A fake `kuma`: `servers --json` prints `listing`; `serve` leaves a mark and fails, so a
 *  test can tell whether the shell tried to start a daemon of its own. */
function fakeKuma(name, listing, { exit = 0 } = {}) {
  const bin = path.join(tmp, name);
  const mark = path.join(tmp, `${name}.served`);
  fs.writeFileSync(bin, `#!/bin/sh
case "$1" in
  servers) cat <<'JSON'
${listing}
JSON
  exit ${exit};;
  serve) touch '${mark}'; exit 1;;
esac
exit 2
`);
  fs.chmodSync(bin, 0o755);
  return { bin, served: () => fs.existsSync(mark) };
}

/** A stand-in daemon on a spare port whose `/api/health` names `project`. */
async function fakeDaemon(project) {
  const srv = http.createServer((req, res) => {
    if (req.url === "/api/health") {
      res.setHeader("content-type", "application/json");
      res.end(JSON.stringify({ ok: true, project }));
    } else {
      res.statusCode = 404;
      res.end();
    }
  });
  await new Promise((r) => srv.listen(0, "127.0.0.1", r));
  after(() => srv.close());
  return `http://127.0.0.1:${srv.address().port}`;
}

const project = (name) => {
  const f = path.join(tmp, `${name}.kuma.json`);
  fs.writeFileSync(f, "{}");
  return f;
};

describe("running", () => {
  it("reads what `kuma servers --json` lists", async () => {
    const listing = JSON.stringify([
      { url: "http://127.0.0.1:7455", project: "/p/a.kuma.json", pid: 12, started: 1700000000, revision: 3, answering: true },
      { url: "http://127.0.0.1:41234/", project: "/p/b.kuma.json", pid: null, started: null, revision: null, answering: false },
    ]);
    const { bin } = fakeKuma("lists", listing);
    const got = await daemon.running(bin);
    assert.equal(got.length, 2);
    assert.deepEqual(got[0], { url: "http://127.0.0.1:7455", project: "/p/a.kuma.json", pid: 12, started: 1700000000, revision: 3, answering: true });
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
    const url = await fakeDaemon(file);
    const kuma = fakeKuma("joins", JSON.stringify([{ url, project: file, pid: 1, started: 1, revision: 0, answering: true }]));
    const d = await daemon.start({ bin: kuma.bin, repo: tmp, projectFile: file, onExit: () => {} });
    assert.equal(d.url, url);
    assert.equal(d.owned, false, "a daemon found running is left running when its window closes");
    assert.equal(d.child, null);
    assert.equal(kuma.served(), false, "no second writer was started");
  });

  it("does not join a note whose daemon now serves another project", async () => {
    const file = project("mine");
    const url = await fakeDaemon(project("theirs"));
    // The listing is a moment old: the address answers for something else by now.
    const kuma = fakeKuma("stale", JSON.stringify([{ url, project: file, pid: 1, started: 1, revision: 0, answering: true }]));
    await assert.rejects(daemon.start({ bin: kuma.bin, repo: tmp, projectFile: file, onExit: () => {} }));
    assert.equal(kuma.served(), true, "it fell through to starting its own");
  });
});
