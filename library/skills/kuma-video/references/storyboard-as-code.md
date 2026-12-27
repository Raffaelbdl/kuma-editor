# Storyboard as code

Past a few dozen clips, a script writes the whole project to a file and kuma applies the difference.

```
assets/dsl.py         one helper per component, bands, build()
assets/storyboard.py  the video, scene by scene; writes build/project.json
```

## The script

- Set a length per chapter first. Keep the texts apart from the mechanism.
- `ov(overlay, band, start, end, name, **vars)` makes one entry and one clip; each component and each
  kind of footage gets a thin helper.
- Times are absolute chapter seconds; convert to clip time in one place.
- `build()` puts each clip in the first free lane of its band.
- **Ids from content**: clips `<entry>_<start ms>`, explicit ids for entries added later. A counter
  renames everything after an insertion and re-bakes it.
- **Retime with cuts**: `cut(a, b)` moves everything after `b` up when the script builds. No clip may
  start inside a cut. Derived lengths use the warped time.
- Compute facts about the video (counts, progress marks) last.

## Applying

`apply_plan` with `path: "build/project.json"`, one undoable edit, three-way against the last plan from
that path.

- What a person changed stays, and `kept` lists the conflicts: fold them into the script, or ask. The
  first plan has no base and replaces everything; `exact` forces that.
- Entries the script does not write are `removed`; `keep` leaves them.
- `meta` and `revision` are kuma's. Add media once with `add_media`.
- **Apply again: it must answer 0 ops.**
- Round times (`round(t, 6)`), and keep clips and music inside their sources.
- Put your own `apply_edits` fixes into the script too.
- `kuma -p <project file> diff --base <document> build/project.json` prints the patch without applying it.
