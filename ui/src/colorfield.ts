// Colour fields: the picker a colour var or a colour entry is edited with.
//
// The picker is a swatch and its hex, opening into a saturation/value square, a hue strip
// and an alpha strip — alpha because a colour here may be `#rrggbbaa`, which the browser's
// own colour input cannot hold — and an eyedropper where the browser has one, to take a
// colour off the frame. Like every field
// here, it commits once, on release.

import { button, dragPointer, el, row } from "./dom";
import { hsvToRgb, parseHex, rgbToHsv, toHex, type Hsv } from "./color";

/** The hues round a circle, as CSS colours at 0°, 60°, … 360°: data, painted inline, so
 *  no theme moves them. */
const hues = (sat: number) => [0, 60, 120, 180, 240, 300, 360].map((h) => `hsl(${h} ${sat}% 50%)`);

/** The browser's eyedropper (Chromium: the app, and Chrome), absent elsewhere. */
interface EyeDropperApi { open(): Promise<{ sRGBHex: string }> }
const eyeDropper = (): EyeDropperApi | null => {
  const ctor = (window as unknown as { EyeDropper?: new () => EyeDropperApi }).EyeDropper;
  return ctor ? new ctor() : null;
};

/** Which pickers are open, by the key their field was given: a commit rebuilds the panel,
 *  and a picker that closed under every click could not be used. View state; nothing saves
 *  it. */
const openPickers = new Set<string>();

/** A colour: its swatch and hex, and the picker under them once the swatch is pressed.
 *  `key` names it across rebuilds of the panel (the document path it edits), so an open
 *  picker stays open. */
export function colorField(initial: string, commit: (css: string) => void, opts: { title?: string; key?: string } = {}): HTMLElement {
  const wrap = el("div", "color-field");
  const swatch = button("", () => toggle(), opts.title ?? "Pick a colour", "color-swatch");
  const chip = el("span", "color-chip");
  swatch.appendChild(chip);
  const hex = el("input");
  hex.type = "text";
  hex.spellcheck = false;
  hex.className = "color-hex mono";
  const head = row("color-head", swatch, hex);
  wrap.appendChild(head);

  /** What the document says; an edit is measured against it, so no change sends nothing. */
  let value = initial;
  const first = parseHex(initial) ?? { r: 0, g: 0, b: 0, a: 255 };
  let a = first.a;
  let hsv: Hsv = rgbToHsv(first);
  const current = () => toHex(hsvToRgb(hsv, a));
  const accept = () => {
    const next = current();
    if (next !== value) { value = next; commit(next); }
  };

  /** The picker, while it is open, and how it shows the colour. */
  let open: { el: HTMLElement; paint: () => void } | null = null;
  const show = () => {
    const c = current();
    chip.style.background = c;
    if (document.activeElement !== hex) hex.value = c;
    open?.paint();
  };
  /** Take a colour typed or picked off the screen — with its alpha, when it says one. */
  const take = (css: string, keepAlpha: boolean) => {
    const c = parseHex(css);
    if (!c) return false;
    hsv = rgbToHsv(c);
    if (!keepAlpha) a = c.a;
    show();
    accept();
    return true;
  };

  hex.onchange = () => { if (!take(hex.value, false)) hex.value = value; };
  hex.onkeydown = (e) => { if (e.key === "Enter") hex.blur(); else if (e.key === "Escape") { hex.value = value; hex.blur(); } };

  const toggle = () => {
    if (open) {
      open.el.remove();
      open = null;
      wrap.classList.remove("open");
      if (opts.key) openPickers.delete(opts.key);
      return;
    }
    if (opts.key) openPickers.add(opts.key);
    open = picker();
    wrap.appendChild(open.el);
    wrap.classList.add("open");
    show();
  };

  /** A strip or square that sets values from where it is pressed, committing on release. */
  const area = (cls: string, set: (fx: number, fy: number) => void) => {
    const box = el("div", cls);
    const knob = el("span", "color-knob");
    box.appendChild(knob);
    box.addEventListener("pointerdown", (e) => {
      if (e.button !== 0) return;
      const r = box.getBoundingClientRect();
      const put = (x: number, y: number) => {
        set(Math.min(1, Math.max(0, (x - r.left) / r.width)), Math.min(1, Math.max(0, (y - r.top) / r.height)));
        show();
      };
      put(e.clientX, e.clientY);
      dragPointer(e, { axes: "xy", move: (dx, dy) => put(e.clientX + dx, e.clientY + dy), end: () => accept() });
    });
    return { box, knob };
  };

  const picker = () => {
    const p = el("div", "color-pop");
    const sv = area("color-sv", (fx, fy) => { hsv = { ...hsv, s: fx, v: 1 - fy }; });
    const hue = area("color-hue", (fx) => { hsv = { ...hsv, h: fx * 360 }; });
    const alpha = area("color-alpha", (fx) => { a = Math.round(fx * 255); });
    // The hues, painted inline: the stops are data, not theme colours.
    hue.box.style.background = `linear-gradient(to right, ${hues(100).join(", ")})`;
    p.append(sv.box, hue.box, alpha.box);
    const drop = eyeDropper();
    if (drop) {
      p.appendChild(button("Pick from screen", async () => {
        // The screen has no alpha: a picked colour keeps the one this has.
        try { take((await drop.open()).sRGBHex, true); } catch { /* Escape: nothing picked */ }
      }, "Take a colour from anywhere on screen — the frame, a reference image", "color-drop"));
    }
    const paint = () => {
      const pure = toHex(hsvToRgb({ h: hsv.h, s: 1, v: 1 }));
      sv.box.style.background = `linear-gradient(to top, #000, transparent), linear-gradient(to right, #fff, ${pure})`;
      Object.assign(sv.knob.style, { left: `${hsv.s * 100}%`, top: `${(1 - hsv.v) * 100}%` });
      hue.knob.style.left = `${(hsv.h / 360) * 100}%`;
      alpha.box.style.setProperty("--alpha-to", toHex(hsvToRgb(hsv)));
      alpha.knob.style.left = `${(a / 255) * 100}%`;
    };
    return { el: p, paint };
  };

  show();
  if (opts.key && openPickers.has(opts.key)) toggle();
  return wrap;
}
