# kuma timeline guide

## Editing

- From a shell, always name the project: `kuma -p <project file> …`. Without `-p`, kuma opens (and may
  create) `project.kuma.json`.
- The project is JSON (`get_project`, schema `get_schema`). Times are seconds; a clip's `end` is
  exclusive; `fps` is rational.
- `apply_edits` takes a JSON Patch with the `base_revision` you read and a `note`, inline or from a
  project file (`patch_path`). It lands whole or not at all.
- `undo` takes back the last edit whoever made it, a person's included.
- `apply_plan` (`kuma apply`) makes the project the document a script wrote. A field at its default
  is no difference; `kuma canonical plan.json` prints the stored form.
- `transcribe` and `sync_audio` take no `base_revision`: their edit is composed when it lands.

## The bin, sequences and clips

- `bin` holds everything placeable, by id: media `{"source": {"path": …}}`, overlays
  `{"source": {"overlay": "overlays/<name>", "vars": {…}}}`, colours `{"source": {"color": …}}`,
  sequences `{"source": {"tracks": […], "markers": […]}}`. `{"source": {"folder": true}}` only
  organises, as do `parent` and `order`.
- A clip places one entry: `bin`, `start`, `end`, `in`, `speed`, `effects`. Editing an overlay's
  entry changes every placement; a second wording is a second entry.
- There is no project-level `tracks`. `master` names the sequence that renders, so a clip is at
  `/bin/<sequence>/source/tracks/<i>/clips/<j>`. Track and clip ids are unique project-wide.
- A sequence can be placed on another. It cannot contain itself, change speed (render it and place
  the file) or be placed empty.
- Tracks stack bottom-up and every overlay track comes after the video tracks. A picture that must
  sit over an overlay is drawn by the overlay.
- A clip reading past its source shows the tracks below and is silent there.
- Portrait is `width`/`height`: 1080×1920.

**Media.** `add_media` takes `path`, `paths` or a folder as one edit and lists what it `skipped`; a
named file that cannot be added refuses the call. SVG is refused: rasterise it. After replacing a file
on disk, run `kuma -p <project file> reprobe`. `kuma -p <project file> unused` lists entries nothing places. A picture with transparency
shows what is below it, else black: put a white colour clip under a drawing made for a white page.

## Effects

On the picture: `transform`, `crop`, `blur`, `color`, `grade`, `blend`, `fade`, `freeze`. On the sound:
`volume`, `audio_fade`, `limiter`, `auto_level`, `high_pass`, `eq`, `compressor`. `mlt` on either. One
that cannot act on its clip does nothing and comes back as a warning.

- **Keyframes** on `transform`, `crop`, `blur`, `color`, `volume`: `[{t, <param>: value, ease?}]`, `t`
  from the clip's start. A parameter a key leaves out keeps its static value.
- **crop** is in fractions of the whole frame, so crop a letterboxed still to its own edges first.
  `radius` is a fraction of half the shorter side left (1 on a square is a circle).
- **freeze** `{t}` holds the frame at `t` for the whole clip. Its sound runs on; its other effects
  still move.
- **mask** on `grade`, `color`, `blur`: `{x, y, w, h}` in composition pixels, as `sample_frames`' `rect` is, with
  `shape` (`ellipse` by default, or `rectangle`), `rotation` (degrees clockwise), `feather` (pixels),
  `invert`, and `keyframes: [{t, x?, y?, w?, h?, rotation?}]` (straight lines, no `ease`). A clip has
  one of each effect over its whole picture, and any number masked.
- **auto_level** `{target (LUFS, -23), window (s, 3), max_gain, min_gain (dB, ±15)}` evens out a
  drifting source. It lags a sudden change by about a window.
- **high_pass** `{freq (80 Hz), poles (1 or 2)}`. **eq** `{bands: [{freq, gain (dB, ±24), width
  (octaves, 1)}]}`. **compressor** `{threshold (dBFS, -20), ratio (3), attack (ms, 5), release (ms, 80),
  knee (dB, 2.8), makeup (dB, 0)}`.
- **limiter** `{ceiling (dBFS, -1), attack (ms, 5), release (ms, 50)}` holds sample peaks; true peak can
  land about a dB higher. It delays the sound by `attack`.
- There is no ducking: key the music's `volume`.

**grade** applies in this order, every field neutral when left out:

| Field | Range |
|---|---|
| `input_lut` | a `.cube` under the project, such as the maker's log conversion |
| `temperature`, `tint` | -2..2 warmer/cooler (tungsten to daylight ≈ 1.5), -1..1 magenta/green |
| `exposure` | stops, -5..5 |
| `lift`, `gamma`, `gain` | `{r, g, b}`, -1..1: shadows, midtones, highlights |
| `contrast` | 0..3, 1 neutral |
| `blacks`, `shadows`, `highlights`, `whites` | -1..1; 1 is a quarter of white |
| `curve`, then `curve_r`, `curve_g`, `curve_b` | `[[in, out], …]` in 0..1, through [0,0] and [1,1] |
| `hue_sat`, `hue_hue` (±1 is half a turn), `hue_luma` | `[[hue, amount], …]`, amount -1..1; hue in turns from +Cb, wrapping, 0..1 and below 1; skin ≈ 0.34 |
| `luma_sat`, `sat_sat` | `[[x, amount], …]`, through [0,0] and [1,0] |
| `saturation`, `vibrance` | 0..3 (1 neutral), -1..1 |
| `look`, `look_amount` | a `.cube`, mixed 0..1 |

Its `keyframes` may move only `temperature`, `tint` and `exposure`; for more, split the clip. A video or
image **bin entry** takes one still grade in its own `effects`, applied before every clip's: put a log
conversion or a camera match there.

**Presets** (`list_effect_presets`): write a preset's `effects` onto a clip yourself, replacing each
`"$…"` by the arithmetic it spells (params, `width`, `height`, + - * / and parentheses). Inside an `mlt`
effect's `properties` the result is a string.

## Sound

- **A sequence's `effects` act on its mix**: `volume`, `limiter`, `auto_level`, `high_pass`, `eq`,
  `compressor`. The master's are the master stage, such as
  `[{"type":"volume","gain":3.2},{"type":"limiter","ceiling":-2.5}]`.
- **A sound file's entry carries a chain** (`/bin/<id>/effects`): `high_pass`, `eq`, `compressor`, a
  still `volume`, `limiter`, each once, before every clip's own. The entry's own `volume` acts at the
  chain's `volume` (else first), always before the limiter. `normalize_audio {bin, target}` sets it to
  reach `target` LUFS; put the chain on first, with a `volume` after any compressor.
- **A mic recorded apart**: `sync_audio {pairs: [{clip, audio}]}`, the camera clip whole and at speed 1.
  The mic lands under its clip, the clip is muted, both are grouped. Read `confidence` (2.5 or more is
  usual; under 1.5 is refused) and `error_ms`. Sync before cutting. `dry_run` only measures.
- **`measure_audio`** meters a sequence through the real graph: LUFS, range, true peak, overall and per
  part (each placed sequence, or your `sections`), the loudest moments, silences of a second or more. `solo` and `mute` take track ids and never
  touch the project. Gain to reach a target: `10^((target − measured)/20)`.
- **`measure_media`** meters one source (`bin` or `path`, `range`): the same figures, a loudness `curve`
  every `step` s, and quiet stretches (under `silence_db`, -35, for `silence_min`, 0.15 s). Use 1 s for
  gaps between takes, -50 dB for where an effect starts.

## Looking

- `sample_frames` returns composited frames: a range (`t0`, `t1`), or `times`, with an optional
  `rect` crop. `tile: true` makes one captioned sheet. One frame is 960 px wide, several 480; `width`
  overrides.
- `overlay: "<bin id>"` (or `entries`) shows an overlay entry alone, times from its own start, over
  `backdrop` and at `frame: [1080, 1920]` if you ask. Nothing needs to place it.
- `before` returns pairs, before on the left: `{"revision": N}`,
  `{"without": {"kinds": ["grade"], "clips"?: […]}}`, or `{"without": {"clips": [id], "effects": [i]}}`
  for some effects of one clip.
- A changed overlay is baked for its whole clip before the frame comes back, about 0.1 s a frame at
  1080p. Unchanged ones are cached. **Compose many short overlays, not one long one.**

**Long jobs** return after `wait_seconds` still running, with an id. Keep waiting with `job_status` (`id`,
`wait_seconds` about 100), with `job` on `sample_frames`, or with `kuma -p <project file> wait <id>` in a background shell.
Asking for the same sample again does not bake it twice.

## Markers

A person leaves notes on moments with P. `list_markers` lists every sequence's: `id`
(`<sequence>@<t>`), `author`, and `waiting`, which are the requests nobody has answered. Sample the
moment first (pass the marker's `sequence`), then edit with the ids in `apply_edits`' `answers`. Leave
markers in place unless asked to clear them. Ones you add are yours and never `waiting`; never write
`origin`.

## Overlays

- `new_overlay`, edit, `check_overlay`, `import_overlay`: writing a folder does not add it to the bin.
  Or `add_blueprint`, with a `folder` name that says what the copy is for. `overlay_guide` is the
  contract.
- Entries may share a folder: `make_overlay_unique` before changing one of them. `save_blueprint` only
  when the user asks.
- For a plain title, set the vars of `title` or `title-subtitle` rather than writing markup.
- A `font` var takes a family from `list_fonts`; `add_font` copies one in. Its `scripts` say what it can
  set: other text is drawn by the baking machine's fonts. `validate_project` names missing families and
  characters. Set an entry's `lang` var (`ja`) for CJK text.
- If the project has `design-system/DESIGN.md`, read it before styling anything.
- Told to use a library: `add_library`, read every file in its `docs`, `apply_design_system`, then build
  from its blueprints and presets.

## Subtitles and publishing

- `transcribe` adds `subtitles` entries whose `cues` are `[{start, end, text}, …]`, one per word, in
  source seconds, cut into entries of about `split` s (60; 0 for one). Edges sit on real pauses (`snap`),
  so you can cut in a gap. From a `clip` it places them; from a `bin` you do, each starting at its
  `offset`.
- Fix a word by patching its cue. `replace` redoes one entry and refuses `split`: to redo a split
  transcript, remove its pieces first. `language` forces one. `model` picks another (`large-v3` is much
  better outside English; `health` lists them).
- `export_subtitles` gives the SRT in master seconds, hidden tracks included. `export_chapters` gives
  `M:SS Title` lines, one per clip placing a sequence, titled by its `label`. Read their warnings.
