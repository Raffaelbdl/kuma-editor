// `r`, the render queue: every job the daemon runs, whoever asked for it (the editor, an agent,
// the CLI), newest first, each with its progress and a way to stop it; then "render master", which
// is the one render nobody has to choose anything for, and the cache with its prune.

import { who } from "../authors";
import { api } from "../api";
import { desktop } from "../desktop";
import { button, el, plural, reconcile, row, setText } from "../dom";
import { panels } from "../panelhost";
import { binName, store, toast } from "../store";
import { isFinal, jobCounts, type CacheUsage, type Job } from "../types";
import { defaultPreset, describe } from "./render";

const fail = (e: unknown) => toast((e as Error).message, "err", 8000);

export function queuePanel(): HTMLElement {
  const list = el("div", "q-list");
  const empty = el("p", "muted tiny", "No jobs yet. Renders, bakes, samples and transcripts show up here, the agent's too.");
  const renderMaster = button("render master", () => void renderMasterNow(), "Render the master with the preset last used (the dialog has the choices)", "primary q-render");
  const done = button("", () => void api.clearJobs().catch(fail), "Clear the finished jobs from the queue", "q-done");
  const cacheSize = el("span", "cache-size");
  const prune = button("prune cache", () => {
    prune.disabled = true;
    api.pruneCache().catch((e) => { prune.disabled = false; fail(e); });
  }, "Delete overlay bakes the project no longer uses, sampled frames, and thumbnails of removed entries", "linkish q-prune");
  const body = row("queue-panel", list, row("q-foot", renderMaster, done, cacheSize, prune));

  // One row per job, kept by id and updated in place: a press on cancel must outlast a redraw.
  const rows = new Map<number, JobRow>();
  // The jobs that had ended when the cache was last measured: another may have filled it since.
  let ended: string | undefined;
  // Prunes seen running, so each result is reported once.
  const pruning = new Set<number>();
  store.select((s) => [s.jobs], panels.lazily("queue", () => {
    const { jobs } = store.state;
    const all = Object.values(jobs).sort((a, b) => b.id - a.id);
    for (const id of rows.keys()) if (!(id in jobs)) rows.delete(id);
    for (const j of all) {
      if (!rows.has(j.id)) rows.set(j.id, jobRow(j.id));
      rows.get(j.id)!.update(j);
    }
    reconcile(list, all.length ? all.map((j) => rows.get(j.id)!.root) : [empty]);
    const finals = all.filter(isFinal);
    setText(done, `${jobCounts(jobs).done} done`);
    done.disabled = !finals.length;

    const prunes = all.filter((j) => j.kind === "prune");
    prune.disabled = prunes.some((j) => !isFinal(j));
    for (const j of prunes) {
      if (!isFinal(j)) pruning.add(j.id);
      else if (pruning.delete(j.id) && j.result) toast(`Freed ${bytes((j.result as { freed: CacheUsage }).freed.bytes)}`, "ok");
    }
    const now = finals.map((j) => j.id).join();
    if (now === ended) return;
    ended = now;
    void api.cache().then((u) => { cacheSize.textContent = cacheNote(u); }).catch(() => { cacheSize.textContent = ""; });
  }).run);
  return body;
}

async function renderMasterNow() {
  try {
    const preset = defaultPreset(await api.presets());
    if (!preset) { toast("No export preset can run on this machine", "err"); return; }
    await api.render(preset.id);
    toast(`Rendering the master · ${preset.id}`, "ok");
  } catch (e) {
    fail(e);
  }
}

/** `1.4 GB`, decimal, as a file manager says it. */
function bytes(n: number): string {
  const units = ["B", "kB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1000 && i < units.length - 1) { n /= 1000; i++; }
  return i === 0 ? `${n} B` : `${n < 10 ? n.toFixed(1) : Math.round(n)} ${units[i]}`;
}

const cacheNote = (u: CacheUsage) =>
  `Cache ${bytes(u.bytes)} · ${plural(u.bakes.entries, "bake")}, ${plural(u.samples.entries, "frame")}`;

/** What the daemon settled when the render was queued; `path` is `output`, project-relative. */
interface RenderParams { sequence?: string; preset?: string; output?: string; path?: string; threads?: number | null; quality?: number | null; speed?: string | null }

/** What a job other than a render works on, as its params name it: `· Main`, `· talk`. */
function subject(params: unknown): string {
  const p = (params ?? {}) as { sequence?: string | null; overlay?: string | null; bin?: string | null; clip?: string | null; path?: string | null };
  const what = p.overlay ?? p.bin ?? (p.sequence ? binName(p.sequence) : null) ?? (p.clip ? `clip ${p.clip}` : null) ?? p.path;
  return what ? ` · ${what}` : "";
}

interface JobRow { root: HTMLElement; update: (j: Job) => void }

function jobRow(id: number): JobRow {
  const title = el("div", "q-title");
  const action = el("span", "q-action");
  const fill = el("div");
  const bar = row("q-bar", fill);
  const state = el("div", "q-state");
  const root = row("q-job", row("q-head", title, action), bar, state);
  root.dataset.id = String(id);
  let file = "";
  const cancel = button("cancel", () => {
    cancel.disabled = true;
    api.cancelJob(id).catch((e) => { cancel.disabled = false; fail(e); });
  }, "Stop this job; a render keeps nothing it wrote", "linkish");
  const open = button("open", () => void desktop()?.reveal(file), "Show the file in its folder", "linkish");
  return {
    root,
    update(j) {
      const p = (j.params ?? {}) as RenderParams;
      file = p.output ?? "";
      root.className = `q-job ${j.state}`;
      const asked = describe(p);
      title.textContent = `#${j.id} · ${j.kind === "render" ? `${binName(p.sequence)} · ${p.preset ?? ""}${asked ? ` (${asked})` : ""}` : `${j.kind}${subject(j.params)}`}`;
      fill.style.width = `${j.percent}%`;
      bar.hidden = j.state !== "running";
      const where = p.path ?? file;
      state.textContent = j.state === "running" ? `${j.message || "running"} · ${j.percent}%`
        : j.state === "failed" ? `failed: ${j.message}`
        : `${j.state}${where ? ` · ${where}` : ""}`;
      state.title = state.textContent;
      // Moved only when it changes: a press on cancel must outlast a progress event.
      reconcile(action, !isFinal(j) && j.cancellable ? [cancel] : j.state === "done" && file && desktop() ? [open] : []);
      // Who asked, as the history says who edited.
      const a = j.asked_by;
      const by = !a ? "" : ` · asked by ${a.author === "agent" ? `${who("agent")}${a.client ? ` (${a.client}${a.tool ? ` · ${a.tool}` : ""})` : ""}` : a.author === "user" ? who("user") : a.origin}`;
      root.title = `${title.textContent}${by}`;
      root.classList.toggle("agent", a?.author === "agent");
    },
  };
}
