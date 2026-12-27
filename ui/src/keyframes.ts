// Keyframes, as something you point at rather than type.

import { store } from "./store";
import type { Clip, Ease, Effect, Keyframe, Mask } from "./types";
import { ANIMATABLE, clipPathOf, covers, keyframesOf, nearest, paramAt, sampleEffect } from "./types";

/** The keyframes of one effect, and everything the panel does to them. */
export class Animation {
  /** `commit` writes the effect back, whole, as one patch. */
  constructor(private effect: Effect, private clip: Pick<Clip, "start" | "end">, private commit: (next: Effect, note: string) => void) {}

  /** The keys of a mask this effect has, which `write` writes back. */
  ofMask(m: Mask, write: (m: Mask) => void): Animation {
    return new Animation({ type: "mask", ...m } as unknown as Effect, this.clip, ({ type: _t, ...next }) => write(next as unknown as Mask));
  }

  get keys(): Keyframe[] {
    return keyframesOf(this.effect);
  }

  /** The numeric fields a key of this effect carries. */
  get fields(): string[] {
    return Object.keys(ANIMATABLE[this.effect.type] ?? {});
  }

  get animated(): boolean {
    return this.keys.length > 0;
  }

  get duration(): number {
    return this.clip.end - this.clip.start;
  }

  /** The playhead in clip-local seconds, clamped into the clip. */
  get local(): number {
    return Math.min(this.duration, Math.max(0, store.state.playhead - this.clip.start));
  }

  /** Whether it really is in there. */
  get inside(): boolean {
    return covers(this.clip, store.state.playhead);
  }

  /** The key under the playhead, or -1. */
  get index(): number {
    return this.keyAt(this.local);
  }

  /** The key at clip-local `t`, or -1. */
  keyAt(t: number): number {
    return this.keys.findIndex((k) => Math.abs(k.t - t) < store.halfFrame);
  }

  /** A clip-local time as a key may carry it: inside the clip, on the frame grid. */
  clampT(t: number): number {
    return store.snap(Math.min(this.duration, Math.max(0, t)));
  }

  /** A field's value at `t` (the playhead by default). */
  at(field: string, t = this.local): number {
    return paramAt(this.effect, field, t);
  }

  /** Every field at `t`, and the ease in force there: what a new key carries, so adding one
   *  moves nothing — including inside a hold, which a linear key would break. */
  sample(t: number): Keyframe {
    return sampleEffect(this.effect, t);
  }

  /** How the key under the playhead reaches the next one, and how to change it. */
  get ease(): Ease {
    return this.keys[this.index]?.ease ?? "linear";
  }

  setEase(ease: Ease) {
    const i = this.index;
    if (i < 0) return;
    // `linear` is the default and is not written.
    const key = { ...this.keys[i] };
    if (ease === "linear") delete key.ease;
    else key.ease = ease;
    this.write(this.keys.map((k, j) => (j === i ? key : k)), `ease ${ease}`);
  }

  private write(keys: Keyframe[], note: string) {
    // Sorted, because the validator requires it and a retimed key may have passed one.
    this.commit({ ...this.effect, keyframes: [...keys].sort((a, b) => a.t - b.t) } as Effect, note);
  }

  /** Write values at the playhead: into the key there, or into a new one carrying every other
   *  field as it already was at that moment. */
  setAt(fields: Record<string, number>) {
    const i = this.index, names = Object.keys(fields).join(", ");
    if (i >= 0) this.updateKey(i, fields, `${names} at ${this.keys[i].t.toFixed(2)}s`);
    else this.write([...this.keys, { ...this.sample(this.clampT(this.local)), ...fields }], `${names} key`);
  }

  /** Start keyframing: one key here, holding what the effect already does. */
  animate() {
    this.write([this.sample(this.clampT(this.local))], "animate");
  }

  addKey(t = this.local) {
    const at = this.clampT(t);
    if (this.keyAt(at) >= 0) return;
    this.write([...this.keys, this.sample(at)], "add key");
  }

  removeKey(i = this.index) {
    if (i < 0) return;
    this.write(this.keys.filter((_, j) => j !== i), "remove key");
  }

  moveKey(i: number, t: number) {
    if (this.keys[i] && this.clampT(t) !== this.keys[i].t) this.updateKey(i, { t }, "move key");
  }

  /** Change one key outright — a value, a time, both — as the curve view does when a point is
   *  dragged in two axes at once. */
  updateKey(i: number, patch: Partial<Keyframe>, note = "edit key") {
    if (i < 0 || !this.keys[i]) return;
    const next = { ...this.keys[i], ...patch };
    if (patch.t !== undefined) next.t = this.clampT(patch.t);
    this.write(this.keys.map((k, j) => (j === i ? next : k)), note);
  }

  /** Stop keyframing, keeping the picture: the values at the playhead become the static ones. */
  clear() {
    // `t` and `ease` belong to a key, not to the effect, which would refuse them.
    const { t: _t, ease: _e, ...values } = this.sample(this.local);
    this.commit({ ...this.effect, keyframes: [], ...values } as Effect, "clear keys");
  }

  /** Move the playhead to a clip-local time. */
  seek(t: number) {
    store.seek(this.clip.start + t);
  }

  /** To the next key that way, or — from outside the clip — to the nearest end's key. */
  step(dir: -1 | 1) {
    const ts = this.keys.map((k) => k.t);
    if (!ts.length) return;
    if (!this.inside) {
      this.seek(store.state.playhead < this.clip.start ? ts[0] : ts[ts.length - 1]);
      return;
    }
    const t = nearest(ts, this.local, dir, store.halfFrame);
    if (t !== undefined) this.seek(t);
  }
}

/** The keyframed effects of a clip, as the timeline draws them. */
export function keysOf(clip: Clip): { type: string; index: number; times: number[] }[] {
  return clip.effects.map((e, index) => ({ type: e.type, index, times: keyframesOf(e).map((k) => k.t) })).filter((k) => k.times.length > 0);
}

/** The `Animation` for one effect of a clip, wired to write it back through a patch. */
export function animationOf(clipId: string, ei: number): Animation | null {
  const f = store.findClip(clipId);
  const e = f?.clip.effects[ei];
  if (!f || !e) return null;
  return new Animation(e, f.clip, (next, note) => void store.patch([{ op: "replace", path: `${clipPathOf(f)}/effects/${ei}`, value: next }], `${e.type} ${note}`));
}
