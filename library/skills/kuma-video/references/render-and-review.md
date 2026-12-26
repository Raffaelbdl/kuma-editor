# Rendering and reviewing

## What things cost

- **Bakes.** A changed overlay bakes its whole clip before a sample or render shows it.
  Several bake side by side, but a change to `_vendor/`, to a font file, or to a component
  used everywhere re-bakes everything: ~400 overlays took about 20 minutes. Unchanged
  overlays come from the cache.
- **Sampling bakes every changed overlay the sampled frames show.** While iterating, sample
  the overlay entry or its part's sequence over a short range, or chosen `times`.
- **Encoding.**
  - `draft`: x264 ultrafast, CRF 26. For review.
  - `youtube-1080p`: x264 slow, CRF 18. The final.
  - `youtube-nvenc`: NVENC p6, CQ 21, when `list_export_presets` says it is `available`. Much
    faster than x264 slow, for about a third more bytes at matching quality.
  - `threads`, `quality` and `speed` override the preset for one render.
- Renders queue one at a time. Editing the project while one encodes is safe: it compiled
  its graph when it started. Overwriting a media file it reads is not.
- A long `render`, `measure_audio` or `transcribe` comes back with its job id when the wait
  runs out (Claude Code also moves any call past 120 s to the background, where it still
  finishes). `job_status` without an id lists the jobs.

- **At length**, on a 12-core laptop with an NVIDIA GPU, 52 minutes of 1080p30: a
  whole-project bake 10 to 15 minutes, `measure_audio` about 6, `youtube-nvenc` about 17
  (some 90 frames a second). Render a short `range` first to learn your own figures.
- **Waiting on a long job**: start it from the shell in the background (`kuma render …`,
  `kuma transcribe …` run on the daemon, in the editor's queue), or `kuma wait <id>` for one
  an MCP tool started; `job_status` with `wait_seconds` (about 100) is for a short wait.
  Never a tight polling loop.
  `cancel_job` stops a render, a bake or a sample; killing the renderer by hand does not,
  the job starts its next bake.

## Versions and environment

- The MCP server is a separate process from the daemon. After kuma is rebuilt, every tool
  result starts with a note saying the MCP server is the old build, whose tools lack what
  the rebuild added. Say so and ask for the MCP server to be restarted. Don't work around
  it silently.
- A font an entry names that the daemon cannot find renders as a fallback. `validate_project`
  and a render's `warnings` list each one; `health`'s `blueprint_dirs` say which libraries
  the daemon reads. `kuma library` installs the starter fonts into the user library.

## The checklist

Before the final render:
```
review_cut                                        # and what it found, judged and fixed → review.md
validate_project                                  # no issues, no font warnings
apply_plan path=build/project.json               # 0 ops, if you work as code
measure_audio                                     # ≈ -14…-16 LUFS, peak ≤ -1.5 dBTP, only the silences you meant
sample_frames times=[…] tile=true                 # every cut ±0.3 s, each key moment, one sheet
python3 <skill>/scripts/reading_audit.py          # if it shows text: none too short, few long holds
```

After it:
```
render result `warnings`                          # none
ffprobe -v error -show_entries format=duration -of csv=p=0 out.mp4
ffmpeg -i out.mp4 -vn -af ebur128=peak=true -f null - 2>&1 | tail -12        # integrated, true peak
python3 <skill>/scripts/contact_sheet.py out.mp4 sheet.png 3.5 41.7 42.3 …   # the same moments, from the file
```

Then **look at the sheet**, and keep the previous render under another name before
rendering to the same path again (`…-v1.mp4`), so the two can be compared.

For a YouTube upload, the text that goes with the file:
```
export_subtitles write=true words_per_line=10     # renders/<name>.srt, the captions, in master seconds
export_chapters                                   # `0:00 Title` lines for the description; read its warnings
```
Run them after the last edit; give each chapter clip the `label` viewers should read, and
pass on the warnings.
