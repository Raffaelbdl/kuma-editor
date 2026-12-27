---
name: kuma-video
description: Make or edit a video in kuma-editor through its MCP — screen recordings and tutorials, talking heads, vlogs and montages, shorts, explainers and motion graphics — from footage, titles and overlays, subtitles, music and effects. Use when planning, assembling or editing a kuma project, cutting footage, authoring overlays, adding subtitles, fixing fonts or CJK text, mixing loudness, tightening pacing, or rendering and reviewing a kuma video.
---

# Making a video with kuma

`timeline_guide` and `overlay_guide` are the contract. This is the craft around them. `kuma init` and
`kuma mcp-config` overwrite these files, so keep project notes elsewhere.

## First

1. Read both guides. If a tool result says kuma was rebuilt after the MCP server started, say so and ask
   for a restart.
2. `health`, `list_export_presets`, `list_blueprints`, `list_fonts`, `validate_project`.
3. Told to use a library: `add_library`, read its `docs`, `apply_design_system`, read `DESIGN.md`.

| Video | Read |
|---|---|
| Screen recording, tutorial, talking head | `footage.md`, `audio.md` |
| Vlog, travel, montage | `footage.md`, `pacing.md` |
| Short (9:16) | `footage.md` |
| Explainer, motion graphics | `overlays.md`, `storyboard-as-code.md` |
| Essay, documentary | `narration.md`, `footage.md`, `audio.md` |
| Generated course, no footage | `narration.md`, `overlays.md`, `storyboard-as-code.md` |

## Shape

- **A sequence per part**, and a master that places them. Each sequence clip on the master is a chapter:
  start the first at 0:00, and keep insets inside a part.
- **Tracks by band**, bottom to top. Video: backgrounds, footage, cutaways. Overlays: panels, titles,
  captions, transitions. Audio: voice, music, effects.
- **Media for what is cut or moved; overlays for text and graphics.** A still is image media.
- **One overlay, one job.** Start from a blueprint.
- **Set a length before the script.**
- Past about 50 clips, let a script write the project and `apply_plan` it: `storyboard-as-code.md`.

## Traps

| Symptom | Rule |
|---|---|
| A clip reads past its source | `in + (end − start) × speed ≤` the source's duration |
| A dissolve has "no handle" | leave half its length of source on each side of the cut |
| "keyframe beyond clip end" | compute key times from the clip's length |
| A small fix re-bakes for minutes | short overlays; settle `_vendor/` and fonts early |
| Blank overlay, no error | read the `warnings`: the page's script threw |
| A new scene re-bakes the others | an overlay knows only its own scene |
| Slow bakes | no shadows, blur or full-frame gradients: `overlays.md` |
| Kanji look Chinese | `lang` var `ja` and a Japanese font: `japanese-type.md` |
| `<!--` drawn as an arrow | `font-feature-settings: "liga" 0, "calt" 0` on code |
| The mix is too quiet | `measure_audio`, then the master's `volume` and `limiter`: `audio.md` |
| A cut clips a word | cut in a real pause: `narration.md` |
| Overlays lost their helpers | no copy of `kuma.js` in `overlays/_vendor/` |
| A map or sketch is unreadable | a white colour clip under it |
| A graphic must sit under a picture | draw the picture in the overlay |
| Two shots look like different days | a `grade` per clip: `footage.md` |
| It drags though every shot is fine | `pacing.md` |

## Review

- **Before anyone sees a cut**, review a draft with a fresh agent: `review.md`.
- **Markers are the person's requests.** `list_markers`, sample each `waiting` one, edit, pass its id in
  `answers`, and leave it in place.
- Judge a frame at full width, and a scene near its end.
- **Before the final render and after it**, run the checklist in `render-and-review.md`.
- Run long jobs in a background shell (`kuma -p <project file> render …`, or `wait <id>`),
  never a tight poll.
- Final preset: `youtube-1080p`, or `youtube-nvenc` where available.

## Habits

- A new version gets a new file name. Never overwrite an original or a file a render may be reading.
- Say what was measured, what was only computed, and what needs a person's ears or eyes.

## Scripts

`python3 .claude/skills/kuma-video/scripts/<name>`, needing numpy, Pillow and fontTools:
`reading_audit.py` (is there time to read each text), `contact_sheet.py` (frames of a rendered file),
`pixel_footage_template.py` (generated footage), `subset_jp_fonts.py` (shrink Japanese fonts).
