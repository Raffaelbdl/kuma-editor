// Copy the launcher's static files next to its compiled JS.
import { cpSync, mkdirSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const app = dirname(dirname(fileURLToPath(import.meta.url)));
const ui = join(dirname(app), "ui", "src");
const src = join(app, "launcher");
const dst = join(app, "dist", "launcher");
mkdirSync(dst, { recursive: true });
for (const name of readdirSync(src)) {
  if (name.endsWith(".ts")) continue;
  cpSync(join(src, name), join(dst, name), { recursive: true });
}
for (const css of ["themes.css", "fonts.css", "chrome.css"]) cpSync(join(ui, css), join(dst, css));
cpSync(join(ui, "fonts"), join(dst, "fonts"), { recursive: true });
for (const bear of ["bear.png", "bear-sleep.png", "bear-look.png"]) cpSync(join(ui, "assets", bear), join(dst, bear));
console.log(`copied launcher assets → ${dst}`);
