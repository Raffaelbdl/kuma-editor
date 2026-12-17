// Daemon lifecycle. The shell owns every daemon it starts: port, health, restart, and
// the kill when the window closes or the app quits.
//
// The one it does **not** own is a daemon already serving the same project file. Two
// daemons writing one `.kuma.json` would each believe they own it — the invariant the
// design rests on — and that one is usually a `kuma mcp`. So the shell attaches instead,
// and leaves it running. It is found wherever it listens: `kuma servers` reads the notes
// every daemon leaves (`crates/kuma-daemon/src/running.rs`), so a `kuma mcp` that started
// a private daemon on a spare port is joined, not doubled.

import { ChildProcess, execFile, spawn } from "node:child_process";
import net from "node:net";
import fs from "node:fs";
import path from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);

/** Where a hand-run `kuma serve` and `kuma mcp` look by default. */
const DEFAULT_PORT = 7455;
const DEFAULT_URL = `http://127.0.0.1:${DEFAULT_PORT}`;
const START_TIMEOUT_MS = 30_000;
const KILL_GRACE_MS = 4_000;

export interface Daemon {
  /** Canonical project file this daemon serves. */
  projectFile: string;
  url: string;
  /** True when this shell spawned it, and therefore kills it. */
  owned: boolean;
  /** Set when `owned` and the process is alive. */
  child: ChildProcess | null;
  /** Tail of the daemon's stderr, kept so a crash can be reported with its reason. */
  log: string[];
}

export interface StartOptions {
  bin: string;
  repo: string;
  projectFile: string;
  /** Called if an owned daemon exits on its own (crash, or killed from outside). */
  onExit: (d: Daemon, code: number | null, signal: string | null) => void;
}

/** `/api/health` from the daemon at `url`, or null if nothing healthy answers. */
async function health(url: string, timeoutMs = 1500): Promise<Record<string, unknown> | null> {
  try {
    const r = await fetch(`${url}/api/health`, { signal: AbortSignal.timeout(timeoutMs) });
    if (!r.ok) return null;
    return (await r.json()) as Record<string, unknown>;
  } catch {
    return null;
  }
}

export function realpath(p: string): string {
  try {
    return fs.realpathSync(p);
  } catch {
    return path.resolve(p);
  }
}

/** Whether two paths name one file, links and all. */
function sameFile(a: string, b: string): boolean {
  return realpath(a) === realpath(b);
}

/** True when the daemon at `url` serves exactly `projectFile`. */
async function serves(url: string, projectFile: string): Promise<boolean> {
  const h = await health(url);
  return typeof h?.project === "string" && sameFile(h.project, projectFile);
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

/**
 * Every kuma daemon on this machine, by `kuma servers --json` — the one reader of the
 * notes daemons leave, which also drops the notes of daemons that were killed. Empty when
 * it cannot say (a `kuma` from before `servers`, or one that failed): a list missing a
 * daemon only costs the launcher a suggestion.
 */
export async function running(bin: string, timeoutMs = 10_000): Promise<Running[]> {
  let parsed: unknown;
  try {
    parsed = JSON.parse((await run(bin, ["servers", "--json"], { encoding: "utf8", timeout: timeoutMs })).stdout);
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];
  return parsed
    .filter((x): x is { url: string; project: string } & Record<string, unknown> => typeof x?.url === "string" && typeof x?.project === "string")
    .map((x) => ({
      url: x.url.replace(/\/+$/, ""),
      project: x.project,
      pid: typeof x.pid === "number" ? x.pid : null,
      started: typeof x.started === "number" ? x.started : null,
      answering: x.answering !== false,
    }));
}

/**
 * The daemon already serving `projectFile`, wherever it listens, or null. 7455 is asked
 * first: one request, and where an agent's `kuma mcp` usually is. Otherwise the notes are
 * read, and a match asked again rather than trusted — the listing compares paths as written
 * and is a moment old, and the wrong project's daemon would show it in this one's window.
 */
async function alreadyServing(bin: string, projectFile: string): Promise<string | null> {
  if (await serves(DEFAULT_URL, projectFile)) return DEFAULT_URL;
  const mine = realpath(projectFile);
  const candidates = (await running(bin)).filter((r) => r.url !== DEFAULT_URL && r.answering && realpath(r.project) === mine);
  for (const r of candidates) if (await serves(r.url, projectFile)) return r.url;
  return null;
}

async function portFree(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const srv = net.createServer();
    srv.once("error", () => resolve(false));
    srv.once("listening", () => srv.close(() => resolve(true)));
    srv.listen(port, "127.0.0.1");
  });
}

/** An ephemeral port the OS says is free. Racy in principle; the daemon's bind is the
 *  real arbiter, and a lost race surfaces as a start failure rather than a wrong port. */
async function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.once("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      const port = typeof addr === "object" && addr ? addr.port : 0;
      srv.close(() => (port ? resolve(port) : reject(new Error("could not get a free port"))));
    });
  });
}

/**
 * The port a daemon of our own serves on. 7455 is preferred because that is where
 * `kuma mcp` — and so the `.mcp.json` that `kuma init` writes — looks for a daemon:
 * a project opened there is a project Claude Code can join without configuration.
 */
async function choosePort(): Promise<number> {
  return (await portFree(DEFAULT_PORT)) ? DEFAULT_PORT : freePort();
}

export async function start(opts: StartOptions): Promise<Daemon> {
  const projectFile = path.resolve(opts.projectFile);
  const theirs = await alreadyServing(opts.bin, projectFile);
  if (theirs) return { projectFile, url: theirs, owned: false, child: null, log: [] };
  const port = await choosePort();
  const url = `http://127.0.0.1:${port}`;

  // Which library it reads is the daemon's rule (`library_dirs`); the launcher only reports it.
  const child = spawn(opts.bin, ["serve", "--project", projectFile, "--bind", `127.0.0.1:${port}`], {
    cwd: path.dirname(projectFile),
    env: { ...process.env, KUMA_REPO: opts.repo },
    stdio: ["ignore", "pipe", "pipe"],
  });

  const daemon: Daemon = { projectFile, url, owned: true, child, log: [] };
  const record = (chunk: Buffer) => {
    for (const line of chunk.toString().split("\n")) {
      if (!line.trim()) continue;
      daemon.log.push(line);
      if (daemon.log.length > 200) daemon.log.shift();
    }
  };
  child.stdout?.on("data", record);
  child.stderr?.on("data", record);

  let settled = false;
  child.on("exit", (code, signal) => {
    daemon.child = null;
    if (settled) opts.onExit(daemon, code, signal);
  });
  child.on("error", (e) => {
    daemon.log.push(`spawn failed: ${e.message}`);
    daemon.child = null;
  });

  // The daemon loads and validates the project before it binds, so a bad project file
  // shows up as an exit with a reason on stderr rather than as a timeout.
  const deadline = Date.now() + START_TIMEOUT_MS;
  for (;;) {
    if (await serves(url, projectFile)) {
      settled = true;
      return daemon;
    }
    if (daemon.child === null) {
      throw new Error(`The kuma daemon exited while starting.\n\n${daemon.log.join("\n") || "(no output)"}`);
    }
    if (Date.now() > deadline) {
      stop(daemon);
      throw new Error(`The kuma daemon did not answer on ${url} within ${START_TIMEOUT_MS / 1000}s.\n\n${daemon.log.join("\n")}`);
    }
    await new Promise((r) => setTimeout(r, 150));
  }
}

/** Stop a daemon this shell started. Attached daemons are left alone. */
export function stop(d: Daemon): void {
  const child = d.child;
  if (!d.owned || !child || child.exitCode !== null) return;
  d.child = null;
  child.removeAllListeners("exit");
  child.kill("SIGTERM");
  // The daemon's own shutdown is a ctrl-c handler; give it a moment before insisting.
  const timer = setTimeout(() => {
    if (child.exitCode === null) child.kill("SIGKILL");
  }, KILL_GRACE_MS);
  child.once("exit", () => clearTimeout(timer));
}

/** The reason an owned daemon is gone, for the dialog that offers to restart it. */
export function exitReason(d: Daemon, code: number | null, signal: string | null): string {
  const how = signal ? `killed by ${signal}` : `exited with code ${code ?? "?"}`;
  const tail = d.log.slice(-12).join("\n");
  return tail ? `${how}\n\n${tail}` : how;
}
