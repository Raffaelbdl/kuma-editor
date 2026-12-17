// Put kuma in the desktop's app grid: a `kuma-app` command on PATH, an icon, and a
// `.desktop` entry naming both. Freedesktop only (Linux); `--uninstall` takes all three away.
//
// Everything points back at this checkout — the app runs from `app/dist`, which
// `npm run rebuild` keeps current — so there is nothing to reinstall after a pull, only
// after moving the checkout.
//
// A session started from the app grid has the desktop's environment, not the shell's, and
// that lacks what a shell rc adds: nvm's `node` above all, which the hyperframes CLI runs
// under (`#!/usr/bin/env node`), so every bake would fail. The wrapper therefore puts the
// `node` running this script first on PATH.
//
// Ubuntu 23.10 and later refuse unprivileged user namespaces to any program no AppArmor
// profile names (`kernel.apparmor_restrict_unprivileged_userns`), and Chromium's sandbox
// needs one: Electron then aborts before it draws anything. From a terminal it works only
// because the terminal (VS Code, Claude) carries a profile of its own that its children
// inherit, so the app grid is where it shows. Chrome and VS Code ship a profile for exactly
// this; kuma's is written here, and installing it takes root, so this prints the command.
// Turning the sandbox off (`--no-sandbox`) would also start it, and is not done: the
// editor's windows run the project's own overlay pages.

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
const RESTRICT = "/proc/sys/kernel/apparmor_restrict_unprivileged_userns";

/** Whether this kernel refuses user namespaces to programs no profile names. */
function userNamespacesRestricted() {
  try {
    return fs.readFileSync(RESTRICT, "utf8").trim() === "1";
  } catch {
    return false;
  }
}

const quote = (s) => `'${s.replaceAll("'", `'\\''`)}'`;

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

fs.mkdirSync(path.dirname(binFile), { recursive: true });
fs.writeFileSync(
  binFile,
  `#!/bin/sh
# Written by kuma's app/scripts/install-desktop.mjs; \`npm run app:install\` rewrites it.
PATH=${quote(path.dirname(process.execPath))}:"$PATH"
export PATH
# Without its AppArmor profile Electron aborts at once on this kernel: say why, rather
# than nothing happening when the icon is clicked.
if [ "$(cat ${RESTRICT} 2>/dev/null)" = 1 ] && [ ! -e ${quote(profileTarget)} ]; then
  why='kuma needs an AppArmor profile to start on this system. In a terminal, run: sudo install -m 644 ${profileFile} ${profileTarget} && sudo apparmor_parser -r ${profileTarget}'
  echo "kuma-app: $why" >&2
  command -v notify-send >/dev/null && notify-send -a kuma -i ${quote(iconFile)} "kuma cannot start" "$why"
  exit 1
fi
exec ${quote(electron)} ${quote(app)} "$@"
`,
);
fs.chmodSync(binFile, 0o755);

fs.mkdirSync(path.dirname(iconFile), { recursive: true });
fs.copyFileSync(path.join(app, "assets", "icon.png"), iconFile);

fs.mkdirSync(path.dirname(desktopFile), { recursive: true });
fs.writeFileSync(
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

console.log(`installed ${desktopFile}\n          ${iconFile}\n          ${binFile} → ${app}`);

fs.mkdirSync(path.dirname(profileFile), { recursive: true });
fs.writeFileSync(
  profileFile,
  `# Written by kuma's app/scripts/install-desktop.mjs. Lets the kuma desktop app's Electron
# create the user namespaces Chromium's sandbox needs, as /etc/apparmor.d/code does for VS
# Code. It allows everything else as before: it only gives the binary a name.
abi <abi/4.0>,
include <tunables/global>

profile ${ID} "${electron}" flags=(unconfined) {
  userns,

  include if exists <local/${ID}>
}
`,
);
if (userNamespacesRestricted()) {
  const current = fs.existsSync(profileTarget) && fs.readFileSync(profileTarget, "utf8") === fs.readFileSync(profileFile, "utf8");
  if (!current) {
    console.log(
      `\nThis system restricts user namespaces, so Electron needs an AppArmor profile to start from\n` +
        `the app grid. Install it once (again only if the checkout moves):\n\n` +
        `  sudo install -m 644 ${profileFile} ${profileTarget} && sudo apparmor_parser -r ${profileTarget}\n`,
    );
  }
}
