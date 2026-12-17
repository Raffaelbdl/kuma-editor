// The recent-projects list behind the launcher.
//
// It is the shell's own state, not the project's: it lives in Electron's userData and
// never touches a `.kuma.json`. Entries carry a cached summary so the launcher can draw
// the list without starting a daemon for every project on it.

import fs from "node:fs";
import path from "node:path";

export interface Recent {
  /** Absolute path to the `*.kuma.json`. */
  path: string;
  name: string;
  /** ms since epoch, last time this shell opened it. */
  openedAt: number;
  width?: number;
  height?: number;
  fps?: string;
  /** Filled in when listing: the file is no longer where we left it. */
  missing?: boolean;
}

const MAX = 24;

export class Recents {
  private file: string;
  private items: Recent[] = [];

  constructor(userDataDir: string) {
    this.file = path.join(userDataDir, "recents.json");
    this.load();
  }

  private load() {
    try {
      const parsed: unknown = JSON.parse(fs.readFileSync(this.file, "utf8"));
      // A hand-edited or half-written file must not take the launcher down with it.
      this.items = Array.isArray(parsed) ? parsed.filter((x): x is Recent => typeof x?.path === "string") : [];
    } catch {
      this.items = [];
    }
  }

  private save() {
    try {
      fs.mkdirSync(path.dirname(this.file), { recursive: true });
      fs.writeFileSync(this.file, JSON.stringify(this.items, null, 2));
    } catch (e) {
      console.error("kuma: cannot write the recents file:", e);
    }
  }

  /** Newest first, each marked with whether its file is still there. */
  list(): Recent[] {
    return this.items.map((r) => ({ ...r, ...describe(r.path) }));
  }

  /** Record an open. Moves an existing entry to the front rather than duplicating it. */
  touch(file: string): void {
    const p = path.resolve(file);
    const { missing: _, ...about } = describe(p);
    this.items = [{ path: p, openedAt: Date.now(), ...about }, ...this.items.filter((r) => path.resolve(r.path) !== p)].slice(0, MAX);
    this.save();
  }

  /** Forget one entry. Never deletes the project itself. */
  remove(file: string): void {
    const p = path.resolve(file);
    this.items = this.items.filter((r) => path.resolve(r.path) !== p);
    this.save();
  }

  clear(): void {
    this.items = [];
    this.save();
  }
}

/** Project name implied by `<name>.kuma.json`, matching `Project::name_from_path`. */
export function nameOf(file: string): string {
  return path.basename(file).replace(/\.kuma\.json$/i, "").replace(/\.json$/i, "");
}

/** What a project row shows about a file: its name, size and rate, or that it is gone. */
export type About = Pick<Recent, "name" | "width" | "height" | "fps"> & { missing: boolean };

/** Each file's `About`, by its mtime and size: the launcher asks every few seconds for every
 *  running project, and a project file can be large and rarely changes. */
const described = new Map<string, { mtimeMs: number; size: number; about: About }>();

/** Name, size and fps read straight off the file — a read-only peek, so no daemon is needed. */
export function describe(file: string): About {
  let stat: fs.Stats;
  try {
    stat = fs.statSync(file);
  } catch {
    described.delete(file);
    return { name: nameOf(file), missing: true };
  }
  const hit = described.get(file);
  if (hit && hit.mtimeMs === stat.mtimeMs && hit.size === stat.size) return hit.about;
  const about: About = { name: nameOf(file), missing: false };
  try {
    const p = JSON.parse(fs.readFileSync(file, "utf8")) as { name?: string; width?: number; height?: number; fps?: { num?: number; den?: number } | number };
    const fps = typeof p.fps === "number" ? p.fps : p.fps?.num && p.fps?.den ? p.fps.num / p.fps.den : undefined;
    about.name = p.name || about.name;
    about.width = p.width;
    about.height = p.height;
    // 29.97 rather than 29.970029970029973, and 30 rather than 30.00.
    if (fps !== undefined) about.fps = String(Math.round(fps * 100) / 100);
  } catch {
    // Unreadable or not JSON: the name from the file name is all there is to say.
  }
  described.set(file, { mtimeMs: stat.mtimeMs, size: stat.size, about });
  return about;
}
