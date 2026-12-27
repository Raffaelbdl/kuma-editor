# Authoring kuma overlays

An **overlay** is a folder in the project that a bin entry names. A **blueprint** is the same folder
in the user's library; using one copies it.

```
overlays/<name>/
  overlay.json    manifest
  index.html      the composition
  …               fonts and pictures, by relative path; nothing outside the folder bakes
```

The folder name is the identity. Entries may share a folder with other `vars`, so
`make_overlay_unique` before changing one of them.

1. Read `design-system/DESIGN.md` if the project has one, and copy `tokens.css` into the overlay.
2. `add_blueprint` something close, or `new_overlay` for a working skeleton.
3. Edit, and `check_overlay` after every edit. It takes a second; a broken bake takes 45.
4. `import_overlay` adds it to the bin. Look at it (below), then place a clip with `apply_edits`.

## Shared files

`_vendor/<file>` is looked for in the overlay's own `_vendor/`, then `overlays/_vendor/`, then each
library's. Put a project's shared files in `overlays/_vendor/` under names of their own; a copy of one
of kuma's there shadows it (`vendor_shadowed`). Every file in it is in every overlay's bake key.

- `kuma.js`: `kumaTemplate(defaults)` returns `{ vars, width, height, duration, text(id, value),
  timeline(), onFrame(fn), onFrames(spans, fn) }`.
- `kuma.css`: the transparent reset and `--u` (`1vh × --var-size`).
- `kuma-motion.js`: named entrances and exits. `kumaMotion.enter(tl, el, vars.enter, { at, duration,
  text })` returns when it settles; `kumaMotion.exit(tl, el, vars.exit, { at, duration, after })`. The
  names are at the top of the file; `title` shows the pattern.
- `kuma-canvas.js` and `rough.min.js`: drawn overlays. `gsap.min.js`.

## What kuma gives the page

- `window.kuma = { vars, fps: {num, den}, width, height, duration, speed, bake, clip }`. `duration` is
  the clip's length × |speed|.
- `--var-<name>` for each scalar var, `--var-<name>-x` and `-y` for a `point`. `cues` reach the page
  only through `vars`.
- `<html lang>` from the entry's `lang` var. Text in another language gets its own element:
  `<span id="name" lang="ja">`.
- The root's `data-duration`, `data-width` and `data-height`, rewritten to the clip's. A child ending
  where the root's default does is stretched to the clip's end; one ending earlier keeps its timing
  and is unmounted then.

## What the overlay must do

1. **Be transparent** down to the root.
2. **Have one root**: `<div id="root" data-composition-id="main" data-start="0" data-duration="4"
   data-width="1920" data-height="1080">`. Timed children take `class="clip"`, `data-start` and
   `data-duration`.
3. **Be a pure function of time.** One paused GSAP timeline from `timeline()`; CSS animations and WAAPI
   also work, and Lottie, Anime.js and Three.js through hyperframes' adapters. No timers,
   `requestAnimationFrame`, `Date.now()`, unseeded `Math.random()` or autoplaying video.
   - Per-frame JS goes in `onFrame(t => …)`, never `onUpdate`, which a seek suppresses. If the picture
     holds still at times, use `onFrames([[1, 1.5], [4, 4.3]], t => …)`: frames between the spans are
     reused, unless the page has a `<canvas>`.
   - With no GSAP timeline, put `data-no-timeline` on the root.
4. **Start with** `const { vars, duration, text, timeline } = kumaTemplate({ …defaults })`, repeating
   the manifest's defaults. `text("id", vars.label)` hides the element when the value is empty.
5. **Anchor the exit to the end**: `tl.to(el, {…}, Math.max(minIn, duration - 0.45))`. If its times are
   its own on purpose, put `data-fixed-timing` on the root.
6. **Work at 1920×1080 and 1080×1920**: sizes in `--u`, `vh`, `vw`, `%`; positions from `point` vars.
7. **Name fonts through a `font` var**: `font-family: var(--var-<name>), <fallback>`. A font bundled in
   the folder works too, the readable file first in `src`. No Google Fonts links.
8. **Measure again** on resize and after `document.fonts.ready`, if it measures at all, and restore any
   temporary style on an early return.

Transitions are refused on overlay clips. Blend, opacity and transform belong to the clip.

## Manifest

```json
{
  "name": "Location tag", "description": "…", "duration_default": 4.0,
  "static": false,
  "create": "Location tag",
  "tags": ["label"],
  "vars": {
    "label":  { "type": "string", "default": "Paris", "label": "Place" },
    "note":   { "type": "text", "default": "multi-line" },
    "font":   { "type": "font", "default": "Inter", "group": "Text" },
    "box":    { "type": "boolean", "default": false, "group": "Box" },
    "box_color": { "type": "color", "default": "#111111", "group": "Box", "when": { "box": true } },
    "size":   { "type": "number", "default": 1, "min": 0.5, "max": 2.5, "step": 0.1 },
    "style":  { "type": "enum", "options": ["pin", "chip"], "default": "pin" },
    "anchor": { "type": "point", "default": { "x": 0.68, "y": 0.28 } },
    "lang":   { "type": "lang", "default": "", "label": "Language" },
    "cues":   { "type": "cues", "default": [ { "start": 0, "end": 1.5, "text": "line" } ] }
  }
}
```

- `static` bakes one still. `create` offers a blueprint in the bin's **New** menu.
- The inspector shows vars in this order. `group` folds them; `when` hides one until other vars hold a
  value, or one of a list.
- Defaults must fit their specs, and an entry's unknown vars are refused. At most one `lang` var.
- `cjk_lang` follows text written with `text("id", vars.x)`; text written another way is judged by the
  page's `lang`.

## Motion

The viewer came for the footage. Animate arrival, departure and change, nothing else.

| | |
|---|---|
| Entrance | 0.3–0.5 s, `power3.out` |
| Exit | 0.25–0.4 s, `power2.in`, anchored to `duration` |
| Stagger | 0.08–0.15 s |
| Hold after settling | ≥ 1.2 s for one line, 2 s for two, 2.5 s for a name |
| Over 0.6 s | only when the motion is the content |
| Loops | a pointer's pulse, under 20% |

Scale from 0.9, not 0. Overshoot marks, not text. One thing moves at a time. Blur, large shadows and
full-frame filters are paid for on every frame.

## Drawn overlays

```js
const tpl = kumaTemplate({ … });
kumaCanvas(tpl, "#paint", (g, t) => {
  g.rough("mark").circle(g.w / 2, g.h / 2, 20 * g.u, { fill: tpl.vars.accent, fillStyle: "hachure" });
});
```

- `draw(g, t)` paints the whole frame from `t`. `g` has `ctx`, `w`, `h`, `u`, and seeded `rough(key)`,
  `jitter(key)` in [0, 1) and `seed(key)`, which change 12 times a second. `kumaCanvas.rand(key)` never
  changes: use it for positions, sizes and delays. Do not use `kumaCanvas.hash` or `g.rand`.
- `g.still(key, ({ ctx, w, h, u, rough }) => …)` paints what never moves once and returns a canvas to
  `drawImage`. A key names a layer, never a time. Nothing kept on `g` lasts to the next frame.
- `kumaCanvas` also has `kf`, `spring`, `ring`, `jump`, `take`, `arcPt`, `onTwos`, `noise`, `cycles`,
  `phase`, `loopNoise`, `rgba(hex, a)` and `mix(hexA, hexB, k)`. Eases are GSAP's `parseEase`.
- 2D only: a bake has no GPU.

**A layer that is the picture** (a sky, grain, a backdrop) runs for the whole clip: `data-fixed-timing`,
or `static` if nothing moves. Every periodic motion completes whole cycles, so it loops:

```js
const n = kumaCanvas.cycles(tpl.duration, 4);          // about one every 4 s, whole
const sway = Math.sin(2 * Math.PI * kumaCanvas.phase(t, tpl.duration, n));
const drift = kumaCanvas.loopNoise(x * 0.01, y * 0.01, t, tpl.duration);
```

Keep it small and slow, with far things moving less. Give grain its own alpha. Compare frame 0 with one
just before `duration`.

## Looking at it

`sample_frames` with `overlay: "<bin id>"` needs no placement. `entries` compares variants on one sheet.

- Five or six `times` across the clip, with 0: fully visible at 0 means it has no entrance.
- `duration - 0.05`: what should have left is gone.
- `frame: [1080, 1920]`.
- `backdrop` `#ffffff` and `#000000`.
- Text 5–6% inside every edge.
- The sample's `warnings`: a script that throws does not fail a bake.
