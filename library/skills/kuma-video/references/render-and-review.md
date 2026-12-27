# Rendering

- `draft` for review; `youtube-1080p` for the final, or `youtube-nvenc` when `available`: much faster,
  about a third larger.
- Renders queue. Editing during one is safe; overwriting media it reads is not. `cancel_job` stops it.
- For scale: 52 minutes of 1080p30 on a 12-core laptop baked in 10–15 minutes, measured in 6 and
  encoded with NVENC in 17.

Before:
```
validate_project                       # no issues, no font warnings
apply_plan path=build/project.json     # 0 ops, if you work as code
measure_audio                          # -14…-16 LUFS, peak ≤ -1.5 dBTP, only the silences you meant
sample_frames times=[…] tile=true      # every cut ±0.3 s
python3 <skill>/scripts/reading_audit.py
```

After, keeping the previous render under another name:
```
render result `warnings`               # none
ffprobe -v error -show_entries format=duration -of csv=p=0 out.mp4
ffmpeg -i out.mp4 -vn -af ebur128=peak=true -f null - 2>&1 | tail -12
python3 <skill>/scripts/contact_sheet.py out.mp4 sheet.png 3.5 41.7 42.3 …    # then look at it
```

For YouTube, after the last edit:
```
export_subtitles write=true words_per_line=10
export_chapters                        # titled by each clip's `label`; pass on the warnings
```
