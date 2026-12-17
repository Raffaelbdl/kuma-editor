// What the shell's suites share: a scratch directory removed when the file's tests end, and
// a way to put a file — a project, or a stand-in `kuma` script — in it. Not a test file
// itself: `node --test test/*.test.mjs` does not pick it up.

import { after } from "node:test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

/** A fresh directory under the system's temp, and `write(name, text, mode?)` into it, which
 *  returns the file's path. Mode 0o755 for a script. */
export function scratch(prefix) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const write = (name, text, mode = 0o644) => {
    const file = path.join(dir, name);
    fs.writeFileSync(file, text);
    fs.chmodSync(file, mode);
    return file;
  };
  return { dir, write };
}
