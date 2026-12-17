// Put kuma in the desktop's app grid: a `kuma-app` command on PATH, an icon, a `.desktop`
// entry naming both, and the AppArmor profile Electron needs on Ubuntu 23.10+ (root installs
// that one; this prints how). All of it points back at this checkout. Why the command sets
// PATH and why the profile exists: `docs/manual.md`, "Desktop app". Freedesktop only (Linux);
// `--uninstall` takes it away.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const app = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const home = os.homedir();
const data = process.env.XDG_DATA_HOME || path.join(home, ".local", "share");

/** Electron's own name for the app (`package.json` `name`): it becomes the window's
 *  WM_CLASS, and naming the entry after it is what lets the dock match the two. */
const ID = "kuma-app";
const binFile = path.join(home, ".local", "bin", ID);
const iconFile = path.join(data, "icons", "hicolor", "512x512", "apps", `${ID}.png`);
const desktopFile = path.join(data, "applications", `${ID}.desktop`);
/** The AppArmor profile, as written here; root copies it into `/etc/apparmor.d`. */
const profileFile = path.join(data, ID, "apparmor-profile");
const profileTarget = `/etc/apparmor.d/${ID}`;
const installProfile = `sudo install -m 644 ${profileFile} ${profileTarget} && sudo apparmor_parser -r ${profileTarget}`;
const RESTRICT = "/proc/sys/kernel/apparmor_restrict_unprivileged_userns";

const quote = (s) => `'${s.replaceAll("'", `'\\''`)}'`;

function write(file, text, mode = 0o644) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text);
  fs.chmodSync(file, mode);
}

function refreshDesktopDatabase() {
  try {
    execFileSync("update-desktop-database", [path.dirname(desktopFile)], { stdio: "ignore" });
  } catch {
    // Optional: the desktop notices a new entry on its own, this only hurries it.
  }
}

if (process.platform !== "linux") {
  console.error("install-desktop: only freedesktop (Linux) desktops are supported");
  process.exit(1);
}

if (process.argv.includes("--uninstall")) {
  for (const f of [desktopFile, iconFile, binFile, profileFile]) {
    fs.rmSync(f, { force: true });
    console.log(`removed ${f}`);
  }
  refreshDesktopDatabase();
  if (fs.existsSync(profileTarget)) {
    console.log(`\nThe AppArmor profile stays until root removes it:\n  sudo apparmor_parser -R ${profileTarget} && sudo rm ${profileTarget}`);
  }
  process.exit(0);
}

// `require("electron")` from Node is the path to Electron's binary, not the module. Real
// path, since AppArmor matches the file that is executed, not a link to it.
const electron = fs.realpathSync(createRequire(path.join(app, "package.json"))("electron"));
if (!fs.existsSync(path.join(app, "dist", "main.js"))) {
  console.error("install-desktop: app/dist is missing — run `npm run build` in app/ first");
  process.exit(1);
}

const profile = `# Written by kuma's app/scripts/install-desktop.mjs. Lets the kuma desktop app's Electron
# create the user namespaces Chromium's sandbox needs, as /etc/apparmor.d/code does for VS
# Code. It allows everything else as before: it only gives the binary a name.
abi <abi/4.0>,
include <tunables/global>

profile ${ID} "${electron}" flags=(unconfined) {
  userns,

  include if exists <local/${ID}>
}
`;

write(
  binFile,
  `#!/bin/sh
# Written by kuma's app/scripts/install-desktop.mjs; \`npm run app:install\` rewrites it.
PATH=${quote(path.dirname(process.execPath))}:"$PATH"
export PATH
# On this kernel Electron aborts at once unless a profile names this very binary — one for
# a checkout since moved does not count. Say so, rather than nothing happening on a click.
if [ "$(cat ${RESTRICT} 2>/dev/null)" = 1 ] && ! grep -qsF ${quote(`"${electron}"`)} ${quote(profileTarget)}; then
  why=${quote(`kuma needs an AppArmor profile to start on this system. In a terminal, run: ${installProfile}`)}
  echo "kuma-app: $why" >&2
  command -v notify-send >/dev/null && notify-send -a kuma -i ${quote(iconFile)} "kuma cannot start" "$why"
  exit 1
fi
exec ${quote(electron)} ${quote(app)} "$@"
`,
  0o755,
);

fs.mkdirSync(path.dirname(iconFile), { recursive: true });
fs.copyFileSync(path.join(app, "assets", "icon.png"), iconFile);

write(
  desktopFile,
  `[Desktop Entry]
Type=Application
Name=kuma
GenericName=Video editor
Comment=Hybrid video editor: MLT timeline, HTML overlays, driven over MCP
Exec=${binFile} %f
Icon=${iconFile}
Terminal=false
Categories=AudioVideo;Video;AudioVideoEditing;
Keywords=video;editor;kuma;mlt;overlay;
StartupNotify=true
StartupWMClass=${ID}
`,
);
refreshDesktopDatabase();

write(profileFile, profile);

console.log(`installed ${desktopFile}\n          ${iconFile}\n          ${binFile} → ${app}`);

let restricted = false;
try {
  restricted = fs.readFileSync(RESTRICT, "utf8").trim() === "1";
} catch {
  // No such setting: this kernel does not restrict user namespaces.
}
let installed = null;
try {
  installed = fs.readFileSync(profileTarget, "utf8");
} catch {
  // Not installed yet.
}
if (restricted && installed !== profile) {
  console.log(
    `\nThis system restricts user namespaces, so Electron needs an AppArmor profile to start from\n` +
      `the app grid. Install it once (again only if the checkout moves):\n\n  ${installProfile}\n`,
  );
}
