// What the shell's suites share: a scratch directory removed when the file's tests end.

import { after } from "node:test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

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
