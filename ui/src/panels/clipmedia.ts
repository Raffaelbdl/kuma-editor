// What a media clip shows of itself on the timeline: frames along the top, its waveform along the
// bottom.

import { api } from "../api";
import { el } from "../dom";
import { binItem, type Clip, type Project, type Track } from "../types";

interface Strip { count: number; step: number; width: number; height: number }
interface Peaks { rate: number; peaks: number[] }

/** A fetch, and its value once it has one — so a re-render draws synchronously. */
interface Loaded<T> { value?: T | null; wait: Promise<T | null> }
const strips = new Map<string, Loaded<Strip>>();
const waves = new Map<string, Loaded<Peaks>>();

function load<T>(cache: Map<string, Loaded<T>>, key: string, get: () => Promise<T>): Loaded<T> {
  const hit = cache.get(key);
  if (hit) return hit;
  // A failure (no ffmpeg, a missing file) draws nothing rather than toasting once per clip.
  const entry: Loaded<T> = { wait: get().catch(() => null).then((v) => (entry.value = v)) };
  cache.set(key, entry);
  return entry;
}

/** Draw `draw` now if the data is here, else when it arrives and the node is still up. */
function whenLoaded<T>(l: Loaded<T>, node: Element, draw: (v: T) => void) {
  if (l.value !== undefined) { if (l.value) draw(l.value); return; }
  void l.wait.then((v) => { if (v && node.isConnected) draw(v); });
}

/** The source second under a clip's first pixel, and how many go by in one of the clip's:
 *  negative when it plays backwards. */
export interface Span { from: number; rate: number }

/** What `c` plays on `t`. Reversed, MLT counts back from the end of the stretch the clip covers (a
 *  dissolve out of it included), whatever `in` is, unless the file ends first. */
export function spanOf(p: Project, t: Track, c: Clip): Span {
  const from = c.in ?? 0, rate = c.speed || 1;
  if (rate > 0) return { from, rate };
  const after = (t.transitions.find((x) => x.from === c.id)?.duration ?? 0) / 2;
  const left = (binItem(p, c)?.meta?.duration ?? Infinity) - from;
  return { from: Math.min((c.end - c.start + after) * -rate, left), rate };
}

/** Source seconds at `x` pixels into the span. */
const sourceAt = (s: Span, zoom: number, x: number) => s.from + (x / zoom) * s.rate;

/** Frames across `band`, `width`×`height` pixels of clip. */
export function drawStrip(band: HTMLElement, bin: string, path: string, span: Span, zoom: number, width: number, height: number) {
  whenLoaded(loadStrip(bin, path), band, (s) => {
    const tile = (s.width * height) / s.height;
    const slot = Math.max(tile, width / 200);
    const url = `url("${stripUrl(bin, path)}")`;
    for (let x = 0; x < width; x += slot) {
      const i = s.step ? Math.min(s.count - 1, Math.max(0, Math.floor(sourceAt(span, zoom, x + tile / 2) / s.step))) : 0;
      const f = el("div");
      Object.assign(f.style, {
        left: `${x}px`, width: `${tile}px`, backgroundImage: url,
        backgroundSize: `${s.count * tile}px ${height}px`, backgroundPosition: `${-i * tile}px 0`,
      });
      band.appendChild(f);
    }
  });
}

const loadStrip = (bin: string, path: string) => load(strips, `${bin}\n${path}`, () => api.strip(bin).then((r) => r.strip));

/** The filmstrip image of `bin` made from `path`. */
export const stripUrl = (bin: string, path: string) => `/api/bin/${encodeURIComponent(bin)}/strip.jpg?v=${encodeURIComponent(path)}`;

/** Whether `bin`'s filmstrip could be made, waiting for it the first time. */
export const hasStrip = (bin: string, path: string): Promise<boolean> => loadStrip(bin, path).wait.then((s) => !!s);

/** The waveform on `canvas`: the loudest moment under each pixel column, mirrored. */
export function drawWave(canvas: HTMLCanvasElement, bin: string, path: string, span: Span, zoom: number, width: number, height: number, color: string) {
  whenLoaded(load(waves, `${bin}\n${path}`, () => api.peaks(bin)), canvas, (w) => paint(canvas, w, span, zoom, width, height, color));
}

function paint(canvas: HTMLCanvasElement, w: Peaks, span: Span, zoom: number, width: number, height: number, color: string) {
  // A canvas has a size limit; past it the wave is stretched, which a wave survives.
  const dpr = window.devicePixelRatio || 1;
  const cw = Math.max(1, Math.min(8192, Math.round(width * dpr)));
  const ch = Math.max(1, Math.round(height * dpr));
  canvas.width = cw;
  canvas.height = ch;
  const g = canvas.getContext("2d");
  if (!g) return;
  g.fillStyle = color;
  const mid = ch / 2;
  for (let x = 0; x < cw; x++) {
    const ends = [x, x + 1].map((e) => sourceAt(span, zoom, (e / cw) * width) * w.rate);
    const a = Math.floor(Math.min(...ends));
    const b = Math.max(a + 1, Math.ceil(Math.max(...ends)));
    let m = 0;
    for (let i = Math.max(0, a); i < Math.min(b, w.peaks.length); i++) m = Math.max(m, w.peaks[i]);
    // Square-root, so speech at a sensible level is more than a hairline.
    const h = Math.max(m ? 1 : 0, Math.sqrt(m / 255) * mid);
    g.fillRect(x, mid - h, 1, 2 * h);
  }
}
