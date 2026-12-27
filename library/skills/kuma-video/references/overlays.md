# Overlays beyond the contract

## Structure

- Blueprints first, vars before markup. Write a component only for what none does.
- Shared helpers, tokens and `enter`/`exit` functions go in `overlays/_vendor/`. Changing any file there
  **re-bakes every overlay**.
- Pictures are copied into the overlay's folder; `../../media/x.png` does not bake. Choose one per entry
  with a string var holding its file name.
- A graphic under a picture: draw both in the overlay. Only moving footage needs a hole.
- A texture or vignette is image media; a fixed frame is a `static` overlay.

## Cost

- About 45 ms a 1080p frame, plus 2–3 s a bake for the browser.
- Shadows, blur and full-frame gradients are painted in software on every frame. Removing them took one
  8 s scene from 57 s to 24 s.
- Held frames are reused, except under `onFrame` or with a canvas: use `onFrames`, and keep endless
  motion out of the holds.
- Anything an overlay reads re-bakes it. Progress within a chapter, not over the whole video.

## One engine for a whole video

One folder draws every scene from data in vars. An engine edit re-bakes everything, and a changed word
re-bakes its scene. Keep on-screen text in `string`, `text` or `cues` vars, where `validate_project` and
`reading_audit.py` can see it. Escape HTML in one place. Look at every scene after a size change.

## Motion

- Arrive in about 0.3 s (`expo.out`; pops `back.out(2.6)` from 0.8), leave in 0.2 s.
- A frozen pose is an `at` var and `gsap.parseEase`, not a second timeline.
- Two or three easings for a whole video.
- **A transition overlay** is centred on the cut, a function of its own progress, and covers the frame
  fully at the midpoint.

## Geometry and text

- Work in pixels of a 1920 frame: `--px: calc(100vw / 1920)`, then `calc(24 * var(--px))`.
- Marks over footage need a dark line under the light one.
- `add_font`, never a file per folder. Ligatures off on code.
- After lengthening text, check its right and bottom edges in both orientations.

## Lint and blank frames

- "fallback font family without @font-face": `var(--var-font), var(--var-jp, serif), serif`.
- "private gsap.timeline not registered": use `timeline()`.
- "invalid inline script": a regex literal; use `new RegExp("…")` or a file beside `index.html`.
- "baked fully transparent": the page drew nothing. Pass values between scripts on `window`; a
  top-level `const` may not be visible to the next file.
