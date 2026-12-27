# Footage

## Bringing it in

- `add_media` with `paths` or a folder; `dry_run` probes first. Originals stay in `media/`, never
  overwritten; `kuma -p <project file> reprobe` after a replacement.
- SVG is refused: `rsvg-convert` it.

## Finding moments

- A sheet, a frame every 5 s, then denser around candidates:
  `ffmpeg -i f.mp4 -vf "fps=1/5,scale=240:-2,drawtext=text='%{pts\:hms}':x=4:y=4:fontcolor=white,tile=8x4" -frames:v 1 sheet.png`
- Existing cuts: `ffmpeg -i f.mp4 -vf "select='gt(scene,0.3)',showinfo" -f null -`, read `pts_time`.
- Hand a long file to a sub-agent, then check its picks with `sample_frames`.

## Cutting

- Removing a stretch is two clips of one entry, the second with its `in` advanced.
- `transcribe` speech first: gaps between cues are pauses. Cut in them.
- Transcribe from a `clip` after cutting, so subtitles follow the pieces.

## Movement

- **Punch-in**: scale 1 → 1.08 for a sentence; alternate framings to hide jump cuts. **Push** on a
  still: 1 → 1.1, linear. Keep scale ≥ 1 or the edge shows.
- `transform` scales about the centre; `x` right, `y` down, in frame pixels. To centre (cx, cy) at scale
  `s`: `x = (W/2 − cx)·s`, `y = (H/2 − cy)·s`, with `|x| ≤ (s − 1)·W/2` and `|y| ≤ (s − 1)·H/2`.
- `freeze` holds only what that clip shows, not a title above it.
- **A moving circle** is `crop` then `transform` on one clip: `left = (cx − r)/W`,
  `right = (W − cx − r)/W`, `top = (cy − r)/H`, `bottom = (H − cy − r)/H`, `radius: 1`; then, to put it
  at (px, py), `x = px − (W/2 + (cx − W/2)·s)`, `y = py − (H/2 + (cy − H/2)·s)`. For a push inside a
  still circle, put the transform in a sequence and the crop on the clip placing it.

## Colour

- Fix first: `temperature`, `tint`, `exposure`. Then `lift`, `gamma`, `gain`. Style last: `contrast`,
  `curve` (`[[0.25, 0.22], [0.75, 0.8]]`), `saturation`. Small numbers: 0.05 of `lift` shows.
- `shadows: 0.15` opens a dark face, `highlights: -0.2` recovers a sky, `vibrance: 0.2` spares skin,
  `hue_sat: [[0.5, 0], [0.6, -0.4], [0.7, 0]]` greys one
  hue (a single point greys them all), `luma_sat: [[0.1, -0.5]]` quiets noisy shadows.
- Log footage: the maker's `.cube` as `input_lut` on the **bin entry**.
- **Match by numbers.** Sample both shots without overlays, crop the same real thing in each (a face, a
  white wall), average it (`ffmpeg -vf crop=…,signalstats` or PIL), change the grade, sample again.
- **Check** several moments of every graded clip with `before: {"without": {"kinds": ["grade"]}}` and
  `tile`.
- **Masks**: read `x, y, w, h` off a sampled frame. Hide a face: `blur` `radius: 24`, `feather: 20`.
  Vignette: `exposure: -0.7`, `invert: true`, `feather` a fifth of the height. For a moving subject, a
  key at each turn; check frames between keys.

## Stills

- Fitted by default. To fill: scale `max(W/w, H/h) / min(W/w, H/h)`.
- Cover and push; a card over its own blurred copy; a tilt, only from about 1000 px wide; an inset.
- Transparency shows black when nothing is below: put a white colour clip under it.

## Transitions and portrait

- A dissolve or wipe needs half its length of source beyond the cut on each side. Use it for a change of
  place, time or topic; otherwise cut.
- Portrait: scale to fill, offset `x` to keep the subject, and check overlays at `frame: [1080, 1920]`.

## Generated footage

Start from `scripts/pixel_footage_template.py`. A frame depends on `t` only. Draw small and upscale by an
even integer. Make it longer than any clip reads. Look at stills before encoding.
