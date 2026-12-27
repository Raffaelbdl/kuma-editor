# kuma-editor

Video is MLT, overlays are HTML baked with alpha by hyperframes, and one JSON project file drives
both. The daemon holds all state; the UI and the MCP server are thin clients.

```
crates/kuma-core      model, schema, validation, patches, format upgrades
crates/kuma-mlt       JSON → MLT XML (every MLT rule lives in compile.rs), melt driver, presets
crates/kuma-overlay   bakes, bake cache, lint, fonts, ffprobe
crates/kuma-daemon    HTTP/WS API, undo, jobs, preview, history, markers
crates/kuma-mcp       MCP server; crates/kuma-cli: the `kuma` binary
engine/ ui/ app/      C++ preview engine, TypeScript editor, Electron shell
library/              starter blueprints, presets, fonts, and the skill `kuma init` installs
```

## Commands

```
npm run rebuild                     # everything, then `kuma doctor`
cargo build && cargo test           # tests skip without melt/ffmpeg/hyperframes
npm test                            # Rust, shell and UI; says what skipped
(cd ui && npm run build)            # the daemon serves ui/dist, not ui/src
UPDATE_GOLDEN=1 cargo test -p kuma-mlt    # then read the diff of reference.mlt
```

To look at the UI, use `startDaemon`, `openProject` and `driver` from `ui/test/harness.mjs` on a copy of a
project: every edit is saved. Stop a daemon by PID; `pkill -f` matches its own shell.

## Rules

**Model**
- Times are seconds, `end` is exclusive, fps is rational. Seconds become frames only in `Fps::frame`.
- The `bin` holds everything placeable, timelines included; a clip places one entry and has no
  source of its own. `master` names the sequence that renders. Clip and track ids are unique
  project-wide. A clip's `group` is for editing only; the compiler ignores it.
- Changing the format means bumping `PROJECT_VERSION`, and a step in `upgrade` when an older
  document has to change to mean the same.
- Every mutation is a revision-checked JSON Patch, validated whole and undoable.
- Session state (open sequence, history, jobs, marker answers) never goes in the project file.

**Compiler and preview**
- The compiler must be deterministic: `preview::reload` compares its output to decide on a reload.
  Never decide that in a client.
- A new effect goes in the reference project, where a test checks it renders the same in parallel.
  Not every MLT service is thread-safe.
- Render and sample mean the master unless a sequence is named.
- Proxies feed only the picture of the ½ preview.
- MLT's `freeze` filter deadlocks on a still and reads the wrong producer for a sequence, and
  `arnndn`/`afftdn` fail in its avfilter wrapper.

**Overlays**
- An entry names a folder inside the project. Using a blueprint copies it, so a library edit never
  changes a finished video. Nothing deletes an overlay folder.
- `_vendor/` is append-only in behaviour: it is in every bake key. Add a helper, keep the old one.
- Bakes use one hyperframes worker: more is not deterministic. Separate processes side by side are.
- Alpha is PNG sequences. Assert `pix_fmt` on any encode.
- A new contract rule needs a rule in `lint.rs`. Fonts resolve only in `Baker::fonts`; a bake
  request is built only in `jobs::bake_request`.
- `.kuma/` readers hold `cache_users` shared; writers use `.tmp-…` names until renamed.

**UI and shell**
- One daemon per project. The shell attaches to one already running.
- The UI must work in a browser: what the shell adds is behind `desktop()`. Electron has no
  `prompt`, `alert` or `confirm`; use `askText`.
- A panel never knows where it is docked. The frame is not re-parented: that reloads its iframes.
- Who made an edit, a job or a marker is stamped by the daemon from its `origin`.

**Scope**
- Before adding a tool or a panel, say what the agent cannot already do with a shell or
  `apply_edits`. Do not remove the inspector's editing tools.
- No `mlt-sys`, `ffmpeg-next` or `wgpu` without a strong reason: melt and ffmpeg are subprocesses.
- Keep prose short: a comment says what the code cannot, in a line or two.

Known slow spots: every overlay iframe on the open sequence stays mounted, and `Timeline.render`
rebuilds the whole panel on each edit.
