// What the main process and the launcher page both know.

/** What a project row shows about a file: its name, size and rate, or that it is gone. */
export interface About {
  name: string;
  width?: number;
  height?: number;
  fps?: string;
  missing: boolean;
}

export interface Recent extends About {
  /** Absolute path to the `*.kuma.json`. */
  path: string;
  /** ms since epoch, last time this shell opened it. */
  openedAt: number;
}

/** One daemon as `kuma servers --json` reports it. */
export interface Running {
  /** Where its editor is: `http://127.0.0.1:<port>`. */
  url: string;
  /** The project file it serves, absolute. */
  project: string;
  /** Null for a daemon on 7455 that left no note (one from before notes). */
  pid: number | null;
  /** Seconds since the epoch. */
  started: number | null;
  /** False when its port is held but `/api/health` did not answer in time: busy, or hung. */
  answering: boolean;
}

/** A running daemon as the launcher lists it. */
export interface RunningRow extends Running, About {
  /** Already in a window of this app. */
  open: boolean;
  /** This app started it, rather than an agent's `kuma mcp` or a terminal's `kuma serve`. */
  owned: boolean;
}

export interface NewProject {
  /** Directory the project folder is created in. */
  parentDir: string;
  /** Folder and file name; `<parentDir>/<name>/<name>.kuma.json`. */
  name: string;
  width: number;
  height: number;
  /** `30`, `29.97` or `30000/1001` — passed through to `kuma init` as typed. */
  fps: string;
}

export interface AppInfo {
  version: string;
  kuma: { bin: string; repo: string; version: string } | null;
  error: string | null;
  warnings: string[];
  defaultParent: string;
}
