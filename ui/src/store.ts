import { api, subscribeEvents } from "./api";
import type { BlueprintInfo, Clip, DaemonEvent, Effect, FontFamily, HistoryEntry, Job, LibraryInfo, Marker, MarkerInfo, OverlayInfo, PatchOp, Project, Track, TrackKind, Transition } from "./types";
import { allClips, clipPathOf, fpsValue, freeId, isFinal, isFileSource, isOverlaySource, nearest, seqDuration, seqPath, sequenceIds, sequenceOf } from "./types";

/** A clip found in the project: where it is, as the record every edit of it starts from. */
export interface Found { seq: string; track: Track; ti: number; clip: Clip; ci: number }

/** What the inspector is showing — the model's own split. */
export type Selection = { kind: "clip"; ids: string[] } | { kind: "bin"; id: string } | { kind: "blueprint"; id: string }
  /** A transition, by its track and the two clips it joins: it has no id of its own. */
  | { kind: "transition"; track: string; from: string; to: string } | null;

/** A clip waiting to be pasted, with the track it came off. */
export interface ClipboardEntry { clip: Clip; track: string; kind: TrackKind }

/** What was copied or cut: one clip, or several with the shape they were in. */
export interface Clipboard { entries: ClipboardEntry[] }

/** The tab that shows the sequence being edited. */
export const SEQUENCE_TAB = "";

export interface State {
  project: Project | null;
  /** Reusable overlays in the user's library, to copy into the project. */
  blueprints: BlueprintInfo[];
  /** The libraries they come from, lowest precedence first. */
  libraries: LibraryInfo[];
  /** The manifest of every overlay folder the bin uses, by folder. */
  manifests: Record<string, OverlayInfo>;
  /** Font families `font` vars can name. */
  fonts: FontFamily[];
  /** Bumped when a preview render finishes: preview images' cache key. */
  previewStamp: number;
  /** The sequence open for editing. */
  sequence: string;
  selection: Selection;
  /** The track a paste lands on: the one last clicked, by id, because indices shift when a
   *  track is added. */
  track: string | null;
  /** What was last copied or cut. */
  clipboard: Clipboard | null;
  /** Effects copied off a clip, to paste onto others. */
  effectClipboard: Effect[] | null;
  /** An asked-for preview reload is in flight: it can bake, which takes seconds. */
  reloading: boolean;
  playhead: number;
  playing: boolean;
  /** Play was pressed and no frame has come back yet. */
  starting: string;
  /** pixels per second */
  zoom: number;
  /** Which editor the centre shows: `SEQUENCE_TAB` for the sequence monitor, else the bin id of
   *  an entry open in its own tab. */
  tab: string;
  /** Sequences open as tabs, oldest first. */
  sequences: string[];
  /** Bin entries open as tabs, oldest first: overlays and media (`isEntryTab`). */
  entries: string[];
  connected: boolean;
  jobs: Record<number, Job>;
  /** The project's history, newest first: every step, who made it, and refused patches. */
  history: HistoryEntry[];
  /** Every sequence's markers as the daemon lists them. */
  markerList: MarkerInfo[];
}

type Listener = (s: State) => void;

class Store {
  state: State = { project: null, blueprints: [], libraries: [], manifests: {}, fonts: [], previewStamp: 0, sequence: "", selection: null, track: null, clipboard: null, effectClipboard: null, reloading: false, playhead: 0, playing: false, starting: "", zoom: 60, tab: SEQUENCE_TAB, sequences: [], entries: [], connected: false, jobs: {}, history: [], markerList: [] };
  private listeners = new Set<Listener>();
  private refreshing: Promise<void> | null = null;
  private refreshAgain = false;

  subscribe(fn: Listener): () => void {
    this.listeners.add(fn);
    fn(this.state);
    return () => this.listeners.delete(fn);
  }

  /** Subscribe to a slice of the state: `fn` runs only when one of the picked values changes
   *  (by identity). */
  select(pick: (s: State) => unknown[], fn: Listener): () => void {
    let last: unknown[] | null = null;
    return this.subscribe((s) => {
      const now = pick(s);
      if (last && now.length === last.length && now.every((v, i) => v === last![i])) return;
      last = now;
      fn(s);
    });
  }

  /** Job `id` once it has ended, from the events the daemon sends about it. */
  awaitJob(id: number): Promise<Job> {
    return new Promise((resolve) => {
      let ended = false;
      // `select` calls back at once with what the store has, before `stop` is assigned.
      const stop = this.select((s) => [s.jobs[id]], (s) => {
        const job = s.jobs[id];
        if (ended || !job || !isFinal(job)) return;
        ended = true;
        stop?.();
        resolve(job);
      });
      if (ended) stop();
    });
  }

  set(partial: Partial<State>) {
    this.state = { ...this.state, ...partial };
    // One panel throwing must not stop the others from updating.
    for (const l of this.listeners) {
      try { l(this.state); } catch (e) { console.error(e); }
    }
  }

  async init() {
    const [project, { blueprints, libraries }, manifests, seq] = await Promise.all([api.project(), api.libraries(), api.overlays(), api.sequence()]);
    this.set({ project, blueprints, libraries, manifests, sequence: seq.current, sequences: [seq.current] });
    void this.reloadFonts();
    subscribeEvents((e) => this.onEvent(e), (connected) => {
      this.set({ connected });
      // Events only say what happens from now on: what is already queued or running (or happened
      // while the socket was down) comes from the daemon's own table.
      if (connected) { void this.loadJobs(); void this.loadSession(); }
    });
  }

  /** The session's side of the project, the history and the markers, from the daemon's own
   *  tables, as jobs are. */
  private loadSession() {
    api.history().then((h) => this.set({ history: h.entries })).catch(() => {});
    // After this, every change to them comes as a `markers` event carrying the list.
    api.markers().then((r) => this.set({ markerList: r.markers })).catch(() => {});
  }

  private async loadJobs() {
    try {
      const { jobs } = await api.jobs();
      this.set({ jobs: { ...this.state.jobs, ...Object.fromEntries(jobs.map((j) => [j.id, j])) } });
    } catch { /* an older daemon, or a dropped socket: events still arrive */ }
  }

  /** Open a sequence for editing, and give it a tab. */
  async openSequence(id: string) {
    if (id === this.state.sequence) {
      // Already the one being edited: the click is asking for the monitor, not a reload.
      this.set({ sequences: withId(this.state.sequences, id), tab: SEQUENCE_TAB });
      return;
    }
    // Stop first: the preview is about to show another timeline.
    if (this.state.playing) this.set({ playing: false });
    try {
      const { current } = await api.openSequence(id);
      // The daemon has the last word on what is open (it falls back to the master for a sequence
      // that has gone).
      this.set({ sequence: current, sequences: withId(this.state.sequences, current), selection: null, track: null, playhead: 0, tab: SEQUENCE_TAB });
    } catch (e) {
      toast((e as Error).message, "err");
    }
  }

  /** Close a sequence tab. */
  async closeSequence(id: string) {
    const rest = this.state.sequences.filter((x) => x !== id);
    if (!rest.length) return;
    this.set({ sequences: rest });
    if (id === this.state.sequence) await this.openSequence(rest[rest.length - 1]);
  }

  private async onEvent(e: DaemonEvent) {
    if (e.type === "project_changed") {
      if (!this.state.project || e.revision !== this.state.project.revision) await this.refresh();
      toast(`${e.origin} → r${e.revision}`, "ok", 1200);
    } else if (e.type === "history") {
      const { type: _, ...h } = e;
      this.set({ history: [h, ...this.state.history].slice(0, 500) });
    } else if (e.type === "markers") {
      this.set({ markerList: e.markers });
    } else if (e.type === "libraries") {
      // The blueprints, `_vendor/` and fonts the project reads: the fonts are fetched again.
      this.set({ libraries: e.libraries, blueprints: e.blueprints });
      void this.reloadFonts();
      } else if (e.type === "jobs_cleared") {
      const jobs = { ...this.state.jobs };
      for (const id of e.ids) delete jobs[id];
      this.set({ jobs });
    } else if (e.type === "job") {
      const { type: _, ...job } = e;
      this.set({ jobs: { ...this.state.jobs, [e.id]: job }, ...(e.kind === "thumbs" && e.state === "done" ? { previewStamp: e.id } : {}) });
      if (e.state === "failed") toast(`${e.kind} failed: ${e.message}`, "err", 12000);
      // A job nobody asked for (a proxy, a preview bake) is the daemon's own errand.
      else if ((e.state === "done" || e.state === "cancelled") && e.asked_by) toast(`${e.kind} ${e.state}`, "ok", 4000);
    }
  }

  /** Refetch the project. */
  refresh(): Promise<void> {
    if (this.refreshing) {
      this.refreshAgain = true;
      return this.refreshing;
    }
    this.refreshing = (async () => {
      try {
        do {
          this.refreshAgain = false;
          const [project, manifests] = await Promise.all([api.project(), api.overlays().catch(() => this.state.manifests)]);
          // The open sequence can be deleted out from under us (undo, an agent edit).
          const sequence = sequenceOf(project, this.state.sequence) ? this.state.sequence : project.master;
          const selection = this.stillThere(project, this.state.selection);
          // The focused track can go the same way the selection can (undo, an agent edit).
          const track = sequenceOf(project, sequence)?.tracks.some((t) => t.id === this.state.track) ? this.state.track : null;
          // A tab's subject can be removed out from under us (undo, an agent edit), so every tab is
          // checked against the document it names.
          const sequences = same(this.state.sequences, withId(this.state.sequences.filter((id) => sequenceOf(project, id)), sequence));
          const entries = same(this.state.entries, this.state.entries.filter((id) => isEntryTab(project, id)));
          const tab = entries.includes(this.state.tab) ? this.state.tab : SEQUENCE_TAB;
          this.set({ project, manifests, sequence, sequences, selection, track, entries, tab });
        } while (this.refreshAgain);
      } catch (e) {
        toast(`Cannot reload the project: ${(e as Error).message}`, "err");
      } finally {
        this.refreshing = null;
      }
    })();
    return this.refreshing;
  }

  /** Re-read the fonts, and the editor's own `@font-face` for them. */
  async reloadFonts() {
    const fonts = await api.fonts().catch(() => this.state.fonts);
    let link = document.getElementById("kuma-fonts") as HTMLLinkElement | null;
    if (!link) {
      link = document.createElement("link");
      link.id = "kuma-fonts";
      link.rel = "stylesheet";
      document.head.appendChild(link);
    }
    link.href = `/api/fonts.css?v=${Date.now()}`;
    this.set({ fonts });
  }

  /** Re-read the manifests after a folder was edited on disk. */
  async reloadOverlays() {
    this.set({ manifests: await api.overlays() });
  }

  /** A selection survives a refresh only while the things it names still exist. */
  private stillThere(project: Project, sel: Selection): Selection {
    if (!sel) return null;
    if (sel.kind === "bin") return sel.id in project.bin ? sel : null;
    if (sel.kind === "blueprint") return this.state.blueprints.some((b) => b.id === sel.id) ? sel : null;
    if (sel.kind === "transition") return this.findTransition(project, sel) ? sel : null;
    const live = new Set(allClips(project).map((c) => c.id));
    const ids = sel.ids.filter((id) => live.has(id));
    // Every clip still there: the same selection, so nothing keyed on it redraws.
    return ids.length === sel.ids.length ? sel : ids.length ? { kind: "clip", ids } : null;
  }

  /** Open a bin entry in its own tab and bring it forward — an overlay on the workbench, a
   *  picture, video or sound in the viewer — from the bin, the inspector, or its own tab. */
  openEntry(id: string) {
    if (!isEntryTab(this.state.project, id)) {
      toast(`${id} has no tab of its own: only overlays and media open on their own`, "err");
      return;
    }
    this.set({ entries: withId(this.state.entries, id), tab: id, selection: { kind: "bin", id } });
  }

  /** Close an entry's tab. */
  closeEntry(id: string) {
    const entries = this.state.entries.filter((x) => x !== id);
    const tab = this.state.tab === id ? entries.at(-1) ?? SEQUENCE_TAB : this.state.tab;
    this.set({ entries, tab });
  }

  /** Point the inspector at a clip, a bin entry or a blueprint, and at nothing else. */
  selectItem(kind: "clip" | "bin" | "blueprint", id: string) {
    this.set({ selection: kind === "clip" ? { kind: "clip", ids: [id] } : { kind, id } });
  }

  selectTransition(track: string, from: string, to: string) {
    this.set({ selection: { kind: "transition", track, from, to } });
  }

  /** The selected transition's track and where it is. */
  findTransition(project: Project | null, sel: { track: string; from: string; to: string }): { ti: number; track: Track; x: Transition } | null {
    const tracks = project ? sequenceOf(project, this.state.sequence)?.tracks ?? [] : [];
    const ti = tracks.findIndex((t) => t.id === sel.track);
    const x = tracks[ti]?.transitions.find((y) => y.from === sel.from && y.to === sel.to);
    return x ? { ti, track: tracks[ti], x } : null;
  }

  /** Point the inspector at several clips, and aim the next paste at a track in the same
   *  update. */
  selectClips(ids: string[], track?: string) {
    const all = this.groupmates(ids);
    this.set({ selection: all.length ? { kind: "clip", ids: all } : null, ...(track === undefined ? {} : { track }) });
  }

  /** Add a clip to the selection, or take it out again: Ctrl/Cmd- or Shift-click. */
  toggleClip(id: string, track?: string) {
    const mates = new Set(this.groupmates([id]));
    const rest = this.selectedClips.filter((x) => !mates.has(x));
    // Nothing dropped means it was not selected, so this click adds it (and its group).
    this.selectClips(rest.length === this.selectedClips.length ? [...rest, id] : rest, track);
  }

  /** These clips and everything grouped with them, on the open sequence. */
  groupmates(ids: string[]): string[] {
    const asked = new Set(ids);
    const clips = this.tracks.flatMap((t) => t.clips);
    const groups = new Set(clips.filter((c) => c.group && asked.has(c.id)).map((c) => c.group));
    if (!groups.size) return ids;
    return [...clips.filter((c) => c.group && groups.has(c.group) && !asked.has(c.id)).map((c) => c.id), ...ids];
  }

  /** Aim the next paste at a track: a paste needs a *where* as well as a *when*. */
  focusTrack(id: string | null) {
    this.set({ track: id });
  }

  /** Every selected clip, in click order. Empty when a bin entry (or nothing) is selected. */
  get selectedClips(): string[] {
    return this.state.selection?.kind === "clip" ? this.state.selection.ids : [];
  }

  /** The clip a single-clip action means: the last one clicked. */
  get selectedClip(): string | null {
    return this.selectedClips.at(-1) ?? null;
  }

  async undo() { await this.reach((await api.undo()).revision); }
  async redo() { await this.reach((await api.redo()).revision); }

  /** Be at `revision` (or past it). */
  async reach(revision: number | null): Promise<void> {
    if (this.refreshing) await this.refreshing;
    if (revision === null || (this.state.project?.revision ?? -1) < revision) await this.refresh();
  }

  /** Send a patch against the current revision. On a 409, refetch and report. */
  async patch(ops: PatchOp[], note: string): Promise<boolean> {
    const p = this.state.project;
    if (!p) return false;
    try {
      await this.reach((await api.patch(ops, p.revision, `ui: ${note}`)).revision);
      return true;
    } catch (e) {
      await this.refused(e);
      return false;
    }
  }

  /** Say why the daemon refused an edit; on a 409, refetch first. */
  async refused(e: unknown): Promise<void> {
    const err = e as Error & { status?: number; body?: { issues?: { severity?: string; message: string }[] } };
    if (err.status === 409) {
      toast("Project changed elsewhere — reloaded. Try again.", "err");
      await this.refresh();
    } else if (err.status === 422) {
      const issues = (err.body?.issues ?? []).filter((i) => i.severity !== "warning");
      toast(`Rejected: ${issues.map((i) => i.message).join("; ") || err.message}`, "err", 8000);
    } else {
      toast(err.message, "err");
    }
  }

  // ---- helpers -------------------------------------------------------------

  get fps(): number {
    return this.state.project ? fpsValue(this.state.project.fps) : 30;
  }

  /** Duration of the sequence being edited, not of the whole project. */
  get duration(): number {
    const p = this.state.project;
    if (!p) return 0;
    const d = this.durationOf;
    if (d.project !== p || d.sequence !== this.state.sequence) this.durationOf = { project: p, sequence: this.state.sequence, value: seqDuration(p, this.state.sequence) };
    return this.durationOf.value;
  }
  private durationOf: { project: Project | null; sequence: string; value: number } = { project: null, sequence: "", value: 0 };

  /** The tracks on screen: those of the open sequence. */
  get tracks(): Track[] {
    const p = this.state.project;
    return (p && sequenceOf(p, this.state.sequence)?.tracks) ?? [];
  }

  /** The markers on screen: those of the open sequence. */
  get markers(): Marker[] {
    const p = this.state.project;
    return (p && sequenceOf(p, this.state.sequence)?.markers) ?? [];
  }

  /** JSON pointer to the open sequence's timeline — the prefix for every track edit. */
  get seqPath(): string {
    return seqPath(this.state.sequence);
  }

  /** Find a clip anywhere in the project; ids are unique across every sequence. */
  findClip(id: string | null): Found | null {
    const p = this.state.project;
    if (!p || !id) return null;
    if (this.clipIndex.project !== p) {
      const byId = new Map<string, Found>();
      for (const seq of sequenceIds(p)) {
        sequenceOf(p, seq)!.tracks.forEach((track, ti) => track.clips.forEach((clip, ci) => byId.set(clip.id, { seq, track, ti, clip, ci })));
      }
      this.clipIndex = { project: p, byId };
    }
    return this.clipIndex.byId.get(id) ?? null;
  }
  private clipIndex: { project: Project | null; byId: Map<string, Found> } = { project: null, byId: new Map() };

  /** The clips of `ids` that are in the project, in the same order; the rest are skipped. */
  findClips(ids: string[]): Found[] {
    return ids.map((id) => this.findClip(id)).filter((f): f is Found => f !== null);
  }

  /** The selected clips as records, in click order. */
  get selectedFound(): Found[] {
    return this.findClips(this.selectedClips);
  }

  clipPath(id: string): string | null {
    const f = this.findClip(id);
    return f ? clipPathOf(f) : null;
  }

  /** A clip id free across the whole project: ids are global, not per sequence. */
  newId(prefix: string, minted: Iterable<string> = []): string {
    return freeId(prefix, [...allClips(this.state.project!).map((c) => c.id), ...minted]);
  }

  /** A group id free across the whole project: minting project-wide keeps a pasted group from
   *  meeting its twin on another timeline. */
  newGroupId(minted: Iterable<string> = []): string {
    const p = this.state.project!;
    return freeId("g", [...allClips(p).flatMap((c) => (c.group ? [c.group] : [])), ...minted]);
  }

  /** A track id free across the whole project, for the same reason, `minted` included. */
  newTrackId(prefix: string, minted: Iterable<string> = []): string {
    const p = this.state.project!;
    return freeId(prefix, [...sequenceIds(p).flatMap((id) => sequenceOf(p, id)!.tracks.map((t) => t.id)), ...minted]);
  }

  /** Half a frame: the tolerance for "on the same frame". */
  get halfFrame(): number {
    return 0.5 / this.fps;
  }

  /** Round to the frame grid. */
  snap(t: number): number {
    const f = this.fps;
    return Math.max(0, Math.round(t * f) / f);
  }

  /** Jump to the nearest cut before or after the playhead — Alt+←/→. */
  seekEdge(dir: -1 | 1) {
    const edges = [0, ...this.tracks.flatMap((t) => t.clips.flatMap((c) => [c.start, c.end]))];
    const t = nearest(edges, this.state.playhead, dir, this.halfFrame);
    if (t !== undefined) this.seek(t);
  }

  /** Move the playhead; it may sit past the last clip (that is where new clips go). */
  seek(t: number) {
    this.set({ playhead: this.snap(Math.min(Math.max(0, t), this.duration + 10)) });
  }
}

export const store = new Store();

/** `ids` with `id` in it, appended if it was not — how a tab strip gains one. */
const withId = (ids: string[], id: string): string[] => (ids.includes(id) ? ids : [...ids, id]);


/** An entry the workbench can open: one that exists and is an overlay. */
export const isOverlayEntry = (p: Project | null, id: string): boolean =>
  !!p && !!p.bin[id] && isOverlaySource(p.bin[id].source);

/** An entry the viewer can open: one that exists and is a file — picture, video or sound. */
export const isMediaEntry = (p: Project | null, id: string): boolean =>
  !!p && !!p.bin[id] && isFileSource(p.bin[id].source);

/** An entry that opens in a tab of its own (a sequence's tab is its timeline instead). */
export const isEntryTab = (p: Project | null, id: string): boolean => isOverlayEntry(p, id) || isMediaEntry(p, id);

// ---- toasts ------------------------------------------------------------------

export function toast(text: string, kind: "ok" | "err" | "" = "", ms = 3500) {
  const host = document.getElementById("toasts")!;
  const el = document.createElement("div");
  el.className = `toast ${kind}`;
  el.textContent = text;
  host.appendChild(el);
  setTimeout(() => el.remove(), ms);
}

/** Start a background job and say so. */
export async function startJob(label: string, start: () => Promise<{ job: number }>): Promise<void> {
  try {
    const r = await start();
    toast(`${label} job #${r.job} started`, "ok");
  } catch (e) {
    toast((e as Error).message, "err");
  }
}

/** What a bin entry is called: its name, else its id. */
export const binName = (id?: string) => (id && store.state.project?.bin[id]?.name) || id || "?";
/** A sequence as a list offers it, the master said so. */
export const sequenceLabel = (id: string) => `${binName(id)}${id === store.state.project?.master ? " (master)" : ""}`;

/** `prev` when `next` holds the same ids in the same order, else `next`. */
const same = (prev: string[], next: string[]): string[] => (prev.length === next.length && prev.every((x, i) => x === next[i]) ? prev : next);

/** `mm:ss.ff`, computed from whole frames so the frame field never reaches `fps`. */
export const fmtTime = (t: number, fps: number) => {
  const frames = Math.max(0, Math.round(t * fps));
  const whole = Math.floor(frames / fps);
  const fr = frames - Math.round(whole * fps);
  return `${String(Math.floor(whole / 60)).padStart(2, "0")}:${String(whole % 60).padStart(2, "0")}.${String(fr).padStart(2, "0")}`;
};
