// Mirrors crates/kuma-core/src/model.rs.

export interface Fps { num: number; den: number }

export type MediaKind = "video" | "audio" | "image";

export interface MediaMeta {
  duration?: number; width?: number; height?: number; fps?: Fps; variable_fps?: boolean; has_audio: boolean; alpha?: boolean;
}

/** A media file on disk: what a picture, video or sound bin entry is. */
export interface FileSource { path: string; kind: MediaKind; proxy?: string | null }

/** A timeline: what a sequence bin entry holds, master included. */
export interface Sequence { tracks: Track[]; markers?: Marker[]; effects?: Effect[] }

/** An overlay entry: a project folder (`overlays/<name>`) and its vars. */
export interface OverlaySource { overlay: string; vars?: Record<string, unknown> }

/** What a bin entry is. Exactly one shape. */
export type BinSource =
  | FileSource
  | OverlaySource
  | { color: string }
  | { folder: true }
  | Sequence;

/** One entry in the project bin: media, a configured overlay, a colour, a sequence or a folder. */
export interface BinItem {
  name: string; source: BinSource; meta?: MediaMeta | null; parent?: string; order?: number; volume?: number;
  /** On the source, before every placement's own: a video or image file's grade. */
  effects?: Effect[];
}

export type TrackKind = "video" | "audio" | "overlay";

export interface Track {
  id: string; kind: TrackKind; name: string; muted: boolean; hidden: boolean;
  clips: Clip[]; transitions: Transition[];
}

/** How a keyframe reaches the **next** one, MLT's rule: the key that opens a segment decides
 *  that segment's shape, so the last key's ease never means anything. */
export type Ease = "linear" | "hold" | "smooth";

/** One keyframe of any effect: when, how it reaches the next one. */
export type Keyframe = { t: number; ease?: Ease } & { [param: string]: number | Ease | undefined };

/** What each effect can animate, and what a parameter means when the effect does not state it
 *  (its own default). */
export const ANIMATABLE: Partial<Record<Effect["type"], Record<string, number>>> = {
  transform: { x: 0, y: 0, scale: 1, rotation: 0, opacity: 1 },
  crop: { left: 0, right: 0, top: 0, bottom: 0, radius: 0 },
  blur: { radius: 0 },
  color: { brightness: 0, contrast: 1, saturation: 1, gamma: 1 },
  volume: { gain: 1 },
  // A grade's light: the rest of it is one LUT for the whole clip.
  grade: { temperature: 0, tint: 0, exposure: 0 },
};

/** What a clip can show and sound — what an effect has to act on to do anything. */
export interface Streams { video: boolean; audio: boolean }

/** What each effect acts on. */
const EFFECT_STREAMS: Record<Effect["type"], Streams> = {
  transform: { video: true, audio: false },
  crop: { video: true, audio: false },
  blend: { video: true, audio: false },
  blur: { video: true, audio: false },
  color: { video: true, audio: false },
  grade: { video: true, audio: false },
  fade: { video: true, audio: false },
  audio_fade: { video: false, audio: true },
  volume: { video: false, audio: true },
  limiter: { video: false, audio: true },
  auto_level: { video: false, audio: true },
  high_pass: { video: false, audio: true },
  eq: { video: false, audio: true },
  compressor: { video: false, audio: true },
  freeze: { video: true, audio: false },
  mlt: { video: true, audio: true },
};

/** The kinds a sequence may carry, on its mix. Mirrors `Effect::fits_a_sequence`. */
export const SEQUENCE_EFFECTS: Effect["type"][] = ["volume", "limiter", "auto_level", "high_pass", "eq", "compressor"];

/** The kinds a sound file's bin entry may carry on its source. */
export const SOURCE_SOUND_EFFECTS: Effect["type"][] = ["high_pass", "eq", "compressor", "volume", "limiter"];

/** What a sequence's own effects have to act on: its sound, if anything in it sounds. */
export const sequenceStreams = (p: Project, id: string): Streams => ({ video: false, audio: sequenceSounds(p, id) });

/** What an effect of this kind acts on. */
export const streamsOf = (type: Effect["type"]): Streams => EFFECT_STREAMS[type];

/** Whether an effect of this kind does anything to a clip carrying `clip`. */
export function actsOn(type: Effect["type"], clip: Streams): boolean {
  const s = streamsOf(type);
  return (s.video && clip.video) || (s.audio && clip.audio);
}

/** A fade: two lengths of time, at the clip's start and its end, whichever stream it fades. */
const isFade = (e: Effect): e is Extract<Effect, { type: "fade" | "audio_fade" }> => e.type === "fade" || e.type === "audio_fade";

/** What a clip on `track` can show and sound. */
export function clipStreams(p: Project, track: Track, clip: Clip): Streams {
  const item = binItem(p, clip);
  if (!item) return { video: false, audio: false };
  const kind = itemKind(item);
  const video = kind !== "audio" && kind !== "folder";
  const audio = kind === "sequence" ? sequenceSounds(p, clip.bin) : sounds(item);
  return { video: video && track.kind !== "audio", audio };
}

/** Whether a sequence carries any sound, following nested ones. */
function sequenceSounds(p: Project, id: string, seen = new Set<string>()): boolean {
  const seq = sequenceOf(p, id);
  if (!seq || seen.has(id)) return false;
  seen.add(id);
  return seq.tracks.some((t) => !t.muted && t.clips.some((c) => {
    if (c.muted) return false;
    const item = binItem(p, c);
    return !!item && (itemKind(item) === "sequence" ? sequenceSounds(p, c.bin, seen) : isTimedMedia(item));
  }));
}

export type Effect =
  | { type: "transform"; x?: number; y?: number; scale?: number; rotation?: number; opacity?: number; keyframes?: Keyframe[] }
  | { type: "crop"; left?: number; right?: number; top?: number; bottom?: number; radius?: number; keyframes?: Keyframe[] }
  | { type: "blend"; mode: string }
  | { type: "blur"; radius: number; keyframes?: Keyframe[]; mask?: Mask }
  | { type: "color"; brightness?: number; contrast?: number; saturation?: number; gamma?: number; keyframes?: Keyframe[]; mask?: Mask }
  | ({ type: "grade" } & Grade)
  | { type: "fade"; in?: number; out?: number }
  | { type: "audio_fade"; in?: number; out?: number }
  | { type: "volume"; gain?: number; keyframes?: Keyframe[] }
  | { type: "limiter"; ceiling?: number; attack?: number; release?: number }
  | { type: "auto_level"; target?: number; window?: number; max_gain?: number; min_gain?: number }
  | { type: "high_pass"; freq?: number; poles?: number }
  | { type: "eq"; bands?: EqBand[] }
  | { type: "compressor"; threshold?: number; ratio?: number; attack?: number; release?: number; knee?: number; makeup?: number }
  | { type: "freeze"; t?: number }
  | { type: "mlt"; service: string; properties?: Record<string, string> };

/** One band of an `eq` (`kuma_core::EqBand`): Hz, dB, octaves. */
export interface EqBand { freq: number; gain: number; width?: number }

/** Where an effect acts (`kuma_core::Mask`): the rectangle `region` is, in composition pixels,
 *  or the ellipse inscribed in it. */
export interface Mask { shape?: "ellipse" | "rectangle"; x: number; y: number; w: number; h: number; rotation?: number; feather?: number; invert?: boolean; keyframes?: Keyframe[] }

/** What a mask's keys may set (`Mask::KEYED`). */
export const MASK_KEYED = ["x", "y", "w", "h", "rotation"] as const;

/** The shape a mask has `local` seconds into its clip. */
export function maskAt(m: Mask, local: number): Mask {
  const keys = m.keyframes ?? [];
  if (!keys.length) return m;
  const at = (f: (typeof MASK_KEYED)[number]) => sampleTrack(keys, local, (k) => (k[f] as number | undefined) ?? (m[f] ?? 0));
  return { ...m, x: at("x"), y: at("y"), w: at("w"), h: at("h"), rotation: at("rotation") };
}

/** Where `e` acts, when it is limited to a shape (`Effect::mask`). */
export const maskOf = (e: Effect): Mask | undefined => ("mask" in e ? e.mask : undefined);

/** Whether `e` takes its clip's one place of its kind (`Effect::one_per_clip`): every kind but
 *  `mlt`, unless masked. */
export const onePerClip = (e: Effect): boolean => e.type !== "mlt" && !maskOf(e);

/** A colour grade's settings, every one neutral when absent. */
export interface Grade {
  input_lut?: string; mask?: Mask; temperature?: number; tint?: number; exposure?: number;
  lift?: Rgb; gamma?: Rgb; gain?: Rgb; contrast?: number;
  curve?: [number, number][]; saturation?: number; look?: string; look_amount?: number;
  blacks?: number; shadows?: number; highlights?: number; whites?: number; vibrance?: number;
  curve_r?: [number, number][]; curve_g?: [number, number][]; curve_b?: [number, number][];
  hue_sat?: [number, number][]; hue_hue?: [number, number][]; hue_luma?: [number, number][];
  luma_sat?: [number, number][]; sat_sat?: [number, number][]; keyframes?: Keyframe[];
}

/** A rectangle of the picture in composition pixels, as `sample_frames` takes one. */
export interface Region { x: number; y: number; w: number; h: number }

/** One number per channel, each 0 when absent. */
export interface Rgb { r?: number; g?: number; b?: number }

/** A placement of a bin entry: when it plays, not what it is. */
export interface Clip {
  id: string; start: number; end: number; bin: string; in?: number;
  speed: number; volume: number; muted: boolean; effects: Effect[]; label: string;
  /** The group this clip belongs to, or absent. Clips sharing a group are selected together and
   *  move together; the compiler never reads it. */
  group?: string;
}

export interface Transition { from: string; to: string; kind: "dissolve" | "wipe"; duration: number; luma?: string | null; softness?: number }
/** The wipe patterns the compiler draws itself — `kuma_core::LUMAS`. */
export const LUMAS = ["wipe_left", "wipe_right", "wipe_up", "wipe_down", "iris", "diagonal"];

/** A marker: a moment on a sequence, with a comment or none. */
export interface Marker { t: number; label: string; color?: string | null; origin?: string | null }

/** There is no project-level `tracks`: every timeline is a sequence entry in the bin. */
export interface Project {
  version: number; name: string; revision: number; fps: Fps; width: number; height: number; sample_rate: number;
  bin: Record<string, BinItem>; master: string;
  /** The asset libraries this project uses besides the user's own, as it names them. */
  libraries?: string[];
}

/** What the daemon says about the sequence currently open (session state, not document). */
export interface SequenceState { current: string }

/** One subtitle line, seconds into the source, `end` exclusive. */
export interface Cue { start: number; end: number; text: string }

export interface VarSpec {
  type: "string" | "text" | "number" | "color" | "boolean" | "enum" | "point" | "cues" | "font" | "lang";
  label?: string; description?: string; default: unknown; min?: number; max?: number; step?: number; options?: string[];
  /** The inspector section it is listed under. */
  group?: string;
  /** Shown only while each named var has this value (or one of these values). */
  when?: Record<string, unknown>;
}
/** `overlay.json`: the same shape for a project's overlay and a library blueprint. */
export interface OverlayManifest {
  name: string; description: string; duration_default: number; static: boolean;
  vars: Record<string, VarSpec>; tags: string[];
  /** Offered in the bin's New menu under this label. */
  create?: string;
}

export interface FontFamily {
  name: string;
  origin: "project" | "library";
  /** Writing systems it can set: text in any other falls back to the machine's fonts. */
  scripts: string[];
  faces: { weight: [number, number]; italic: boolean; scripts: string[] }[];
}
/** A reusable overlay in a library, and the library (`LibraryInfo.path`) it comes from. */
export interface BlueprintInfo { id: string; library: string; manifest: OverlayManifest }
/** A library the daemon reads (`GET /api/libraries`), lowest precedence first. */
export interface LibraryInfo { path: string; name: string; source: "user" | "starter" | "project" | "env"; missing: boolean }
/** An overlay folder the bin uses: its manifest, or why it will not load. */
export interface OverlayInfo { manifest?: OverlayManifest; error?: string }

/** What `check` says about an overlay: the contract's own rules plus hyperframes'. */
export interface Finding { level: "error" | "warning"; code: string; message: string; fix?: string }
export interface LintReport { overlay: string; findings: Finding[]; renderer_skipped?: string }

/** An export preset, and what a render may change of it. */
export interface Preset {
  id: string; description: string; extension: string;
  quality: { key: string; default: number; min: number; max: number } | null;
  /** `options` fastest first. */
  speed: { key: string; label: string; default: string; options: string[] } | null;
  /** The hardware it needs, if any, and why the daemon's machine cannot run it, if not. */
  needs?: string | null;
  unavailable?: string | null;
}

/** An effect preset: typed params and effects whose values may be `$expr` strings. */
export interface EffectPreset {
  id: string; name: string; description: string;
  params: Record<string, VarSpec>;
  effects: unknown[];
}

/** Expand `$expr` placeholders (param names, numbers, + - * / and parentheses) with the given
 *  values (defaults for the rest). `values` may carry extra names such as the project
 *  `width`/`height`, which presets use for centring. Inside an `mlt` effect's `properties` the
 *  result is a string, as the model requires. A tiny recursive-descent evaluator, so param
 *  names like `in` are fine and nothing reaches `eval`. */
export function expandPreset(preset: EffectPreset, values: Record<string, number>): Effect[] {
  const vars: Record<string, number> = { ...values };
  for (const [n, spec] of Object.entries(preset.params)) vars[n] ??= Number(spec.default);
  const walk = (v: unknown, asString: boolean): unknown => {
    if (typeof v === "string" && v.startsWith("$")) { const n = evalArith(v.slice(1), vars); return asString ? String(n) : n; }
    if (Array.isArray(v)) return v.map((x) => walk(x, asString));
    if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, walk(x, asString || k === "properties")]));
    return v;
  };
  return walk(preset.effects, false) as Effect[];
}

/** `expr` over `vars`: numbers, identifiers, unary minus, + - * / and parentheses. */
export function evalArith(expr: string, vars: Record<string, number>): number {
  const tokens = expr.match(/\d+(?:\.\d+)?(?:e[+-]?\d+)?|[A-Za-z_]\w*|[-+*/()]/gi) ?? [];
  if (tokens.join("") !== expr.replace(/\s+/g, "")) throw new Error(`bad expression: ${expr}`);
  let i = 0;
  const peek = () => tokens[i];
  const next = () => tokens[i++];
  const atom = (): number => {
    const t = next();
    if (t === undefined) throw new Error(`bad expression: ${expr}`);
    if (t === "(") { const v = sum(); if (next() !== ")") throw new Error(`bad expression: ${expr}`); return v; }
    if (t === "-") return -atom();
    if (t === "+") return atom();
    if (/^[A-Za-z_]/.test(t)) { if (!(t in vars)) throw new Error(`unknown param \`${t}\` in: ${expr}`); return vars[t]; }
    return Number(t);
  };
  const product = (): number => { let v = atom(); while (peek() === "*" || peek() === "/") v = next() === "*" ? v * atom() : v / atom(); return v; };
  const sum = (): number => { let v = product(); while (peek() === "+" || peek() === "-") v = next() === "+" ? v + product() : v - product(); return v; };
  const v = sum();
  if (i !== tokens.length || !Number.isFinite(v)) throw new Error(`bad expression: ${expr}`);
  return v;
}

export interface Issue { severity: "error" | "warning"; path: string; message: string }

export type PatchOp =
  | { op: "add"; path: string; value: unknown }
  | { op: "replace"; path: string; value: unknown }
  | { op: "remove"; path: string }
  | { op: "move"; from: string; path: string };

export type JobState = "queued" | "running" | "done" | "failed" | "cancelled";
/** Done, failed or cancelled: it will not change again. */
export const isFinal = (j: Job) => j.state !== "queued" && j.state !== "running";
/** How many jobs are in each state. */
export function jobCounts(jobs: Record<number, Job>): Record<JobState, number> {
  const n: Record<JobState, number> = { running: 0, queued: 0, done: 0, failed: 0, cancelled: 0 };
  for (const j of Object.values(jobs)) n[j.state]++;
  return n;
}

export interface Job {
  id: number; kind: string; percent: number; message: string; result: unknown;
  /** Where it is in its life — the field to read; `message` is only a label. */
  state: JobState;
  /** Whether it can be stopped (renders can). */
  cancellable?: boolean;
  /** What it was asked to do, settled when it started — a render's `{sequence, preset, output}`. */
  params?: unknown;
  /** Who asked for it, as an edit's history says who made it. */
  asked_by?: { author: "user" | "agent" | "other"; origin: string; tool: string | null; client: string | null } | null;
}

/** One part of the project's `.kuma/` cache: entries (a bake is one) and their bytes. */
export interface CachePart { entries: number; bytes: number }
/** How big the cache is, by part. */
export interface CacheUsage { bakes: CachePart; samples: CachePart; thumbs: CachePart; luts: CachePart; proxies: CachePart; bytes: number }

/** One step of the project's history: the daemon's undo stack, with who made each step. */
export interface HistoryEntry {
  revision: number | null;
  kind: "edit" | "undo" | "redo" | "restore" | "refused";
  origin: string;
  author: "agent" | "user" | "other";
  summary: string; ops: number; at: number;
  base_revision: number | null;
  error: string | null;
  /** Clip and bin ids the step touched. */
  targets: string[];
  changes: { target: string; field: string; from: unknown; to: unknown }[];
  /** Ids of the markers this step answered. */
  answers: string[];
}

/** A marker as the daemon lists it (`/api/markers`): every sequence's, with an id
 *  (`<sequence>@<t>`, the format having no marker ids), who left it, and whether it is waiting.
 *  The agent's own markers (its notes, the edges of a zone) never wait. */
export interface MarkerInfo {
  id: string; sequence: string; index: number; t: number; label: string; color: string | null;
  origin: string | null; author: "user" | "agent" | "other";
  waiting: boolean;
  /** The revision that answered it, and whether the agent did or a person ticked it. */
  done: number | null; done_by: "agent" | "user" | null;
}

export type DaemonEvent =
  | { type: "project_changed"; revision: number; origin: string }
  | ({ type: "job" } & Job)
  | { type: "jobs_cleared"; ids: number[] }
  | ({ type: "history" } & HistoryEntry)
  /** The marker list, whenever it may have changed: a marker edited, answered or ticked. */
  | { type: "markers"; markers: MarkerInfo[] }
  /** The libraries and their blueprints, at every scan. */
  | { type: "libraries"; libraries: LibraryInfo[]; blueprints: BlueprintInfo[] };

export const fpsValue = (f: Fps) => f.num / f.den;

/** What probing found in a file, as one line: `4.00s · 1920×1080 · 30 fps · audio`. */
export function mediaFacts(m: MediaMeta | null | undefined): string {
  const rate = m?.fps ? `${+fpsValue(m.fps).toFixed(3)} fps${m.variable_fps ? " (variable)" : ""}` : "";
  return [m?.duration ? `${m.duration.toFixed(2)}s` : "", m?.width ? `${m.width}×${m.height}` : "", rate, m?.alpha ? "alpha" : "", m?.has_audio ? "audio" : ""].filter(Boolean).join(" · ");
}

export const isOverlaySource = (s: BinSource): s is OverlaySource => "overlay" in s;
export const isFileSource = (s: BinSource): s is FileSource => "path" in s;
export const isSequenceSource = (s: BinSource): s is Sequence => "tracks" in s;
export const isColorSource = (s: BinSource): s is { color: string } => "color" in s;
export const isFolderSource = (s: BinSource): s is { folder: true } => "folder" in s;

/** What a bin entry is, for badges and track placement. */
export type ItemKind = "overlay" | "video" | "audio" | "image" | "color" | "sequence" | "folder";
export function itemKind(item: BinItem): ItemKind {
  if (isOverlaySource(item.source)) return "overlay";
  if (isSequenceSource(item.source)) return "sequence";
  if (isFolderSource(item.source)) return "folder";
  return isFileSource(item.source) ? item.source.kind : "color";
}

/** The timeline a bin entry holds, if it is a sequence. */
export function sequenceOf(p: Project, id: string): Sequence | undefined {
  const src = p.bin[id]?.source;
  return src && isSequenceSource(src) ? src : undefined;
}

/** Every sequence in the bin, in bin order. */
export function sequenceIds(p: Project): string[] {
  return Object.keys(p.bin).filter((id) => sequenceOf(p, id));
}

/** A sequence's own duration: its latest clip end. */
export function seqDuration(p: Project, id: string): number {
  const seq = sequenceOf(p, id);
  let end = 0;
  for (const t of seq?.tracks ?? []) for (const c of t.clips) if (c.end > end) end = c.end;
  return end;
}

/** Every clip in the project, whichever sequence it sits on. */
export const allClips = (p: Project): Clip[] => sequenceIds(p).flatMap((id) => sequenceOf(p, id)!.tracks.flatMap((t) => t.clips));

// ---- the parent relation, defined once, the way the sequence relation is below ----

/** The bin grouped by parent, each group in browser order. */
export function childrenMap(p: Project): Map<string | null, [string, BinItem][]> {
  const m = new Map<string | null, [string, BinItem][]>();
  for (const [id, item] of Object.entries(p.bin)) {
    const parent = item.parent && item.parent in p.bin ? item.parent : null;
    (m.get(parent) ?? m.set(parent, []).get(parent)!).push([id, item]);
  }
  for (const group of m.values()) group.sort(([, a], [, b]) => (a.order ?? Infinity) - (b.order ?? Infinity));
  return m;
}

/** The parent an entry is listed under, as the tree resolves it. */
export const parentOf = (p: Project, id: string): string | null => {
  const parent = p.bin[id]?.parent;
  return parent && parent in p.bin ? parent : null;
};

/** Entries listed directly under `parent` (`null` for the top level). */
export const childrenOf = (p: Project, parent: string | null): [string, BinItem][] => childrenMap(p).get(parent) ?? [];

/** The entries above `id`, nearest first. Cycle-safe, like `reachableFrom`. */
export function ancestorsOf(p: Project, id: string): Set<string> {
  const seen = new Set<string>();
  for (let at = p.bin[id]?.parent; at && !seen.has(at); at = p.bin[at]?.parent) seen.add(at);
  return seen;
}

/** Would listing `id` under `parent` put it inside itself? The validator refuses the ring; this
 *  is the same rule so the gesture is never offered. */
export const wouldNest = (p: Project, id: string, parent: string | null): boolean =>
  parent !== null && (parent === id || ancestorsOf(p, parent).has(id));

/** How many clips place this bin entry. The delete guard and the "used by N clips" hint are the
 *  same question and must stay the same answer. */
export const placementsOf = (p: Project, binId: string): number => allClips(p).filter((c) => c.bin === binId).length;

/** The sequences reachable from `id`, itself included. */
export function reachableFrom(p: Project, id: string, seen = new Set<string>()): Set<string> {
  const seq = sequenceOf(p, id);
  if (!seq || seen.has(id)) return seen;
  seen.add(id);
  for (const t of seq.tracks) for (const c of t.clips) reachableFrom(p, c.bin, seen);
  return seen;
}

/** Would placing `binId` on sequence `seqId` make a sequence contain itself? */
export const wouldRecurse = (p: Project, binId: string, seqId: string): boolean => reachableFrom(p, binId).has(seqId);

/** The track an entry goes on when placed, or `null` for one that cannot be placed. */
const TRACK_FOR: Record<ItemKind, TrackKind | null> = { overlay: "overlay", audio: "audio", video: "video", image: "video", color: "video", sequence: "video", folder: null };
export const trackFor = (item: BinItem): TrackKind | null => TRACK_FOR[itemKind(item)];

/** Whether `binId` can go on sequence `seqId` at all. */
export const canPlace = (p: Project, binId: string, seqId: string): boolean =>
  !!p.bin[binId] && !!trackFor(p.bin[binId]) && !wouldRecurse(p, binId, seqId);

/** True when a clip placing this entry could be given a speed: MLT cannot time-warp a timeline. */
export const canTimeWarp = (item: BinItem | undefined): boolean => !item || itemKind(item) !== "sequence";

/** JSON pointers into the document. */
const segment = (id: string) => id.replace(/~/g, "~0").replace(/\//g, "~1");
export const binPath = (binId: string) => `/bin/${segment(binId)}`;
export const seqPath = (seqId: string) => `${binPath(seqId)}/source`;
/** …and to a found clip's track and to the clip itself, from where `findClip` says it is. */
export const trackPathOf = (f: { seq: string; ti: number }): string => `${seqPath(f.seq)}/tracks/${f.ti}`;
export const clipPathOf = (f: { seq: string; ti: number; ci: number }): string => `${trackPathOf(f)}/clips/${f.ci}`;

/** The entry a clip plays, if it resolves. */
export const binItem = (p: Project, c: Clip): BinItem | undefined => p.bin[c.bin];
export const isOverlayClip = (p: Project, c: Clip): boolean => !!binItem(p, c) && itemKind(binItem(p, c)!) === "overlay";
/** True when `in` and a time warp mean something: video and audio only. */
/** True when `in` means something: video, audio and sequences have a timeline to offset into. */
export const isTimedMedia = (item: BinItem | undefined): boolean =>
  !!item && ["video", "audio", "sequence"].includes(itemKind(item));

/** A media entry whose audio can be transcribed. */
export const hasAudio = (item: BinItem | undefined): boolean =>
  !!item && isFileSource(item.source) && (item.meta?.has_audio ?? true);

/** A video or audio file with sound. Mirrors `BinItem::sounds`. */
export const sounds = (item: BinItem | undefined): boolean => isTimedMedia(item) && hasAudio(item);

/** Whether an entry may carry an effect of this kind on its source. */
export function entryTakes(item: BinItem, type: Effect["type"]): boolean {
  const kind = itemKind(item);
  return type === "grade" ? kind === "video" || kind === "image" : SOURCE_SOUND_EFFECTS.includes(type) && sounds(item);
}

/** Which way round the frame is. Nothing but its size decides it. */
export const orientation = (p: { width: number; height: number }) => (p.height > p.width ? "portrait" : "landscape");

/** The track lane a clip is drawn in. */
export type ClipKind = "overlay" | "video" | "audio" | "color" | "sequence";
export function clipKind(p: Project, c: Clip, track?: Track): ClipKind {
  const item = binItem(p, c);
  if (!item) return "color";
  const k = itemKind(item);
  if (k === "overlay" || k === "color" || k === "audio" || k === "sequence") return k;
  return track?.kind === "audio" ? "audio" : "video";
}

/** Lowest free `${prefix}${n}` (n ≥ 1) given the ids already in use. */
export function freeId(prefix: string, taken: Iterable<string>): string {
  const ids = new Set(taken);
  let n = 1;
  while (ids.has(`${prefix}${n}`)) n++;
  return `${prefix}${n}`;
}

/** Catmull-Rom through four values — MLT's `~=`, and the same formula. */
const catmull = (p0: number, p1: number, p2: number, p3: number, u: number) => {
  const u2 = u * u;
  return 0.5 * (2 * p1 + (p2 - p0) * u + (2 * p0 - 5 * p1 + 4 * p2 - p3) * u2 + (3 * p1 - p0 - 3 * p2 + p3) * u2 * u);
};

/** Sample a scalar track at `t` (seconds from the clip's start), reading it the way MLT reads
 *  an animation string: **the preceding key's ease decides the segment**. */
export function sampleTrack<K extends { t: number; ease?: Ease }>(keys: K[], t: number, value: (k: K) => number): number {
  if (!keys.length) return 0;
  if (t <= keys[0].t) return value(keys[0]);
  // At a key's own time the value is the key's.
  let i = 0;
  while (i < keys.length - 1 && t >= keys[i + 1].t - 1e-9) i++;
  const a = keys[i];
  const b = keys[i + 1];
  if (!b || a.ease === "hold") return value(a);
  const u = (t - a.t) / Math.max(1e-9, b.t - a.t);
  if (a.ease !== "smooth") return value(a) + (value(b) - value(a)) * u;
  return catmull(value(keys[i - 1] ?? a), value(a), value(b), value(keys[i + 2] ?? b), u);
}

/** The ease in force at `t`: the key that opens the segment `t` falls in. */
export function easeAt(kfs: { t: number; ease?: Ease }[], t: number): Ease {
  let ease: Ease = "linear";
  for (const k of kfs) {
    if (k.t > t + 1e-9) break;
    ease = k.ease ?? "linear";
  }
  return ease;
}

export type TransformSample = { x: number; y: number; scale: number; rotation: number; opacity: number };

/** An effect's keyframes, for any kind — empty for one that takes none. */
export const keyframesOf = (e: Effect): Keyframe[] => ((e as unknown as { keyframes?: Keyframe[] }).keyframes ?? []);

/** What the effect states for a parameter, or what the parameter means unstated. */
export const staticOf = (e: Effect, param: string): number => {
  const v = (e as unknown as Record<string, unknown>)[param];
  return typeof v === "number" ? v : (ANIMATABLE[e.type]?.[param] ?? 0);
};

/** One parameter of an effect at `local` seconds into the clip. */
export function paramAt(e: Effect, param: string, local: number): number {
  const stat = staticOf(e, param);
  const kfs = keyframesOf(e);
  if (!kfs.length) return stat;
  return sampleTrack(kfs, local, (k) => (k[param] as number | undefined) ?? stat);
}

/** Whether `t` falls inside the clip: `end` is exclusive, as everywhere in the model. */
export const covers = (c: { start: number; end: number }, t: number): boolean => t >= c.start && t < c.end;

/** The nearest of `times` that way from `from`, ignoring any within `margin` of it. */
export function nearest(times: number[], from: number, dir: -1 | 1, margin: number): number | undefined {
  const ahead = dir < 0 ? times.filter((t) => t < from - margin) : times.filter((t) => t > from + margin);
  if (!ahead.length) return undefined;
  return dir < 0 ? Math.max(...ahead) : Math.min(...ahead);
}

/** Every animatable parameter at `local`, plus the ease in force there. */
export function sampleEffect(e: Effect, local: number): Keyframe {
  const key: Keyframe = { t: local };
  for (const param of Object.keys(ANIMATABLE[e.type] ?? {})) key[param] = paramAt(e, param, local);
  const ease = easeAt(keyframesOf(e), local);
  if (ease !== "linear") key.ease = ease;
  return key;
}

/** The transform effect's values at `local` seconds, keyframes applied. */
export function transformAt(e: Extract<Effect, { type: "transform" }>, local: number): TransformSample {
  return { x: paramAt(e, "x", local), y: paramAt(e, "y", local), scale: paramAt(e, "scale", local), rotation: paramAt(e, "rotation", local), opacity: paramAt(e, "opacity", local) };
}

/** Re-base a time-relative effect for a clip that starts `cut` seconds later (the right half of
 *  a split). */
export function shiftEffect(e: Effect, cut: number): Effect {
  if (isFade(e)) return { ...e, in: 0 };
  // The same frame is held on both halves: `t` counts from the clip's start, which moved.
  if (e.type === "freeze") return { ...e, t: (e.t ?? 0) - cut };
  const kfs = keyframesOf(e);
  if (!kfs.length) return e;
  // The key the cut lands in carries that segment's ease (`sampleEffect` does), or a half cut out
  // of a hold would come back interpolating.
  return { ...e, keyframes: [{ ...sampleEffect(e, cut), t: 0 }, ...kfs.filter((k) => k.t > cut).map((k) => ({ ...k, t: k.t - cut }))] } as Effect;
}

/** The complementary trim for the left half: keep keyframes up to the cut, then hold. */
export function trimEffect(e: Effect, cut: number): Effect {
  if (isFade(e)) return { ...e, out: 0 };
  const kfs = keyframesOf(e);
  if (!kfs.some((k) => k.t > cut)) return e;
  return { ...e, keyframes: [...kfs.filter((k) => k.t <= cut), sampleEffect(e, cut)] } as Effect;
}

/** Seconds of source a clip's entry has after the clip's out point, when that is knowable. */
export function sourceAfter(p: Project, c: Clip): number | undefined {
  const item = binItem(p, c);
  if (!isTimedMedia(item)) return undefined;
  const total = item && isSequenceSource(item.source) ? seqDuration(p, c.bin) : item?.meta?.duration;
  return total === undefined || total === null ? undefined : total - (c.in ?? 0) - (c.end - c.start) * Math.abs(c.speed || 1);
}
