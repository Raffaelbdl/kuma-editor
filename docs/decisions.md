# kuma-editor — decision record

Decisions taken during the review and bin refactor on `claude/happy-davinci-tspnqo`
(commits `eede385` and `25849c1`), and during nested sequences on
`claude/fervent-hypatia-cpx7e6`. `docs/plan.md` is the original plan and predates both;
where they disagree, this file is later.

Status key: **adopted** is in the code, unless the entry says otherwise; **rejected** was
considered and turned down; **superseded** was adopted earlier and has since been
replaced, and the entry says by what; **deferred** is agreed direction, not yet built. Where a decision was to
*not* build something, the entry says so rather than implying an implementation.

---

## Nested sequences

**Adopted.** A sequence is a timeline that can be placed on another timeline, so parts of
a video are edited separately and juxtaposed in the final render. It was the priority for
whoever picked the project up, and it is now in the code.

**Shape.** A sequence is a bin entry, which is how Kdenlive does it — its file format
documentation describes `main_bin` as listing clips *and* timeline sequences as entries.
It is a fourth source variant rather than a new concept:

```rust
pub enum BinSource {
    File { path, kind, proxy },
    Overlay { template, vars },
    Color { color },
    Sequence(Sequence),          // { tracks, markers }
}
```

`Project.tracks` and `Project.markers` are gone; the project keeps `master`, the id of the
entry that is the master timeline. Everything a clip already did applies to a sequence
unchanged — naming, trim, `in`, effects, transitions — because a clip is a placement and
does not care what it places. This was the payoff of the bin refactor.

`tracks` is **required** on the sequence variant rather than defaulted. The enum is
untagged, so without that an entry whose source matched nothing would quietly deserialize
as an empty timeline instead of being rejected.

**The format stays version 1, with no migration** — decided rather than inherited. This
supersedes nothing: the earlier "no upgrade path" entry below said changing the format
means bumping `PROJECT_VERSION` and writing one, and the answer here was that there is
nothing to migrate, so neither happened. A `*.kuma.json` written before this change does
not open; `kuma init` writes the new shape.

### What the spike settled

The previous version of this entry said to settle speed on a sequence clip with `melt`
before writing any Rust, because `timewarp` takes a resource path and it was unconfirmed
that it accepts a tractor. It does not, and four other things came out of the same
afternoon. Measurements used a 120-frame source whose frame *i* is a solid grey of level
*i*×2, so a decoded frame names its own source index.

1. **`timewarp` cannot take a tractor.** `resource="0.5:seq"` makes MLT resolve `seq` as a
   file path: `[producer_xml] failed to load producer "0.5:<root>/seq"`, and the output is
   one frozen frame rather than an error. **`timewarp` on a `.mlt` *file* does work** —
   60 output frames spanning source 0..30 at 0.5×. So the file route is available, and
   what shipped is the other option: **speed ≠ 1 on a sequence clip is a validation
   error** naming the workaround (render the part out, place it as media). Doing it
   properly means writing each sped-up sequence to its own `.mlt` in the cache and
   regenerating it per compile and per size, which is a side-file lifecycle the compiler
   does not otherwise have. Left for when someone wants it; it is known to work.
2. **Trimming into a nested tractor is exact**, so `in` on a sequence clip needed no
   special mechanism.
3. **One tractor can back several placements.** Three entries into one tractor with
   different `in`/`out` gave three different ranges. So a sequence is emitted **once**,
   and the alternative — a tractor per placement — was rejected: it duplicates the whole
   subtree, multiplicatively once sequences nest.
4. **A filter on a `<playlist>` is attached to that playlist and honours its frame
   range.** This is what makes one shared tractor workable: each placement is a wrapper
   playlist carrying the cut and *that placement's* effects, which do not reach the other
   placements. Verified twice — a `brightness` filter dimmed one of two placements and
   not the other, and with `in="10" out="19"` on a two-entry wrapper it dimmed only the
   second entry. The MLT DTD does not allow it, and the DTD is what is wrong: Kdenlive
   carries track effects the same way. Our local copy of the DTD was relaxed, with the
   evidence written next to it.
5. **A nested sequence's background track must be transparent** (`0x00000000`), not
   `black`. With an opaque base a sequence painted over everything under it (a gap read 5
   instead of the 128 underneath). Only the master, which is the bottom of the render,
   gets an opaque base. This was a bug that would have shipped: nothing about the master's
   own compile hints at it.

Audio needed nothing: a nested tractor plus wrapper measured identical to the flat path
(−24.1 dB mean, −18.0 dB max both ways). Neither did the C++ preview engine, which loads
the document through a plain `Mlt::Producer(profile, "xml", path)`.

### The three parts that were real work

1. *Cycle detection*, landed with the model as agreed. `Project::compile_order` is one
   depth-first walk that both orders the compile and reports a ring, so the validator and
   the compiler cannot disagree about what is cyclic. It runs over **every** sequence, not
   only what the master reaches, so a ring is refused as it is built rather than when it
   is first placed, and it reports one issue rather than one per entry on the ring.
   `seq_has_audio` carries its own visited set as well, because the daemon keeps calling
   these on documents the validator has already refused.
2. *Topological compile order*, innermost first, so an outer sequence only ever references
   a tractor already written. `compile` emits one block per sequence and the root becomes
   `main_tractor`.
3. *Preview scope*. The daemon holds one open sequence as **session state** — not in the
   document, so it never bumps the revision, never lands in the undo stack and never
   causes a `base_revision` conflict; a project reopened tomorrow starts on its master.
   `GET`/`POST /api/sequence` read and set it, and setting it recompiles the preview. A
   chosen sequence that is deleted (undo, an agent edit) falls back to the master on both
   sides rather than failing every compile until someone notices.

`bake_all` walks every sequence, as the old entry warned. `sample_frames` and `render`
take an optional `sequence` and default to the master, which keeps MCP stateless: the
agent says which timeline it means instead of depending on what the human has open.

### What broke, and how it was found

Four defects shipped in the first cut and were caught by a correctness review afterwards.
Recorded because two of them came from the *cleanup* passes, and because the shape of the
mistake repeats.

1. **A hidden track's overlays stopped being baked, so those projects would not render.**
   A `!t.hidden` filter was added to the bake selection as an optimisation. Hiding is per
   track and applied on the tractor, so the compiler still emits the clips, and under
   `UnbakedPolicy::Error` a render died with "overlay clip has no bake". *The compiler
   decides what needs a bake; the daemon does not get to decide it is unnecessary* — now
   pinned by a test in `tests/golden.rs`.
2. **`muted` did nothing on a sequence clip.** A media clip mutes by not decoding its
   audio (`audio_index=-1`); a wrapper playlist has no decoder to switch off, so the sound
   came through whenever another clip kept the track's mix alive. It now carries a
   `volume` filter at `MUTE_DB`. That constant is -200, not the `db()` floor of -60,
   because -60 dB measures -87 out of the encoder against -91 for a silent file; the floor
   itself stays at -60, since volume *ramps* interpolate through it.
3. **`sample_frames` baked every overlay the sequence reaches**, having lost the
   "intersecting the sampled range" filter in a refactor — so one frame paid for the whole
   timeline, and because that path is strict, one broken template anywhere failed a sample
   that would never have shown it.
4. **A deleted open sequence was remembered.** The fallback to the master did not clear
   the stored id, so re-creating that id — an undo, an agent adding it back — silently
   reopened it on the daemon while every client still showed the master.

The process lesson is worth more than the four fixes. Both quality passes explicitly left
bugs aside ("that is what a correctness review is for"), and one of them introduced a
regression that stopped renders working. *A refactor is not verified by the refactor
passing review; run the correctness pass after it.* None of these four announced itself —
a silent overlay and a stale preview both look exactly like working software, which is why
they are worth tests rather than care.

**Track and clip ids stay unique across the whole project**, not per sequence. They are
MLT element ids in one compiled document and URL segments in one daemon, and keeping them
global means `find_clip(id)`, the overlay preview routes and the bake map all work
unchanged.

**Overlays are live where you are editing and baked where you are not** — adopted, after
the first cut shipped without it and an overlay inside a nested sequence was simply absent
from the preview.

The preview compile skips unbaked overlays, and the editor drives the open sequence's own
overlay clips as live DOM. A nested sequence's overlays fell between the two: nothing
drove them, because their clip times are their own sequence's rather than the playhead's,
and nothing baked them either. The fix is to bake exactly those and leave the rest skipped
— the two sets are disjoint, so no overlay is ever drawn twice.

The split is not a compromise, it is the distinction the editor already draws. An overlay
on the sequence you have open is being edited, so it must be live: that is why live DOM
exists. An overlay inside a sequence you have merely placed is finished content, and a
bake is the honest picture of it — it is what the render will show. Because bake keys are
content hashes, it is a cache hit on every reload after the first (7 ms against 200 ms in
a project with one nested overlay), and it warms the very entry the render then reuses.

Two things this had to not break. Baking is **best effort**: a template that will not bake,
or no hyperframes installed at all, costs that one overlay in the preview and never the
preview itself, which was free before. And the baked set is narrowed to the sequences the
open one actually reaches, so a bin full of unplaced sequences does not buy a bake on every
reload. Narrowing it by *visibility* as well was tried and was a mistake — see "What broke"
above: the compiler then emitted a hidden track's clips, so skipping their bakes broke
renders. Both now follow one rule (*A track that gives nothing is left out*, under MLT
compiler).

The UI's engine key had to follow: overlay bin entries and overlay tracks used to be
stripped from it wholesale, on the grounds that no overlay could change the engine's
picture. Now the nested ones can, so only the *open* sequence's overlay tracks are
stripped, and an overlay entry is dropped only when nothing outside the open sequence
uses it.

**The daemon decides whether the engine needs a new timeline; the client never guesses** —
adopted, after the client's guess was wrong twice.

Reloading the engine means rebuilding its MLT graph, which is the visible hiccup, so an
edit that cannot change the picture must not cause one. That decision used to live in the
browser: `engineKey` hashed "everything the preview compile depends on" and only sent
`reload` when it changed. Which meant restating, in TypeScript, what the Rust compiler
reads — the root sequence, reachability through `compile_order`, that the open sequence's
overlays are skipped while nested ones are baked, the profile fields, the entries those
tracks place. Every one of those is a fact that lives in the compiler.

It drifted as fast as it was written. Baking nested overlays made the key wrong (nested
overlay edits would not reload); the fix after that excluded an overlay entry placed both
on the open sequence and inside a nested one (its baked copy is in the picture, so it must
reload). Two of three versions shipped wrong, and neither failure was visible — a stale
preview looks like a preview.

So the client stopped predicting and the daemon started comparing. `preview::reload`
hashes the compiled XML — which already names every input, including the bake directories,
whose names are themselves content hashes — and skips the `load` when it matches what the
engine holds. `engineKey` is deleted. The guard is unchanged in effect; it moved to the
side that is holding the answer.

Measured before committing to it: a warm reload (bake-cache probe, compile, write, send)
is ~2 ms against the ~0.5 ms every revision already spends serving `GET /api/project`, so
asking on every edit is not a cost worth optimising. It is also *sharper* than the key
was: `engineKey` serialized whole clip objects, so renaming a clip forced a rebuild; the
document comparison does not, because a label never reaches the XML.

Two things this needs to stay correct, both of them tested. Compiling must be
deterministic, or the hash never matches and the guard silently does nothing — `bakes` and
the transition-extension map are both `HashMap`s, so `compile.rs` has a test that the same
project compiles byte-identically eight times running. And a restarted engine holds
nothing, so the stored hash is cleared whenever one starts; `changed` is reported by
counting loads rather than comparing hashes, because a fresh engine has to be handed the
same document again.

`crates/kuma-daemon/tests/preview.rs` is where those live, and it is the daemon's first
test: it drives a real `AppState` and a real engine process, and skips with a message when
the engine is not built, the way the render tests skip without melt. Its project is one
colour clip, so it needs no media, ffmpeg, melt or hyperframes. The tests were
mutation-checked rather than trusted for being green — making the reload never skip fails
two of the three, which is the only evidence that a passing test is worth anything.

**Reloads are coalesced, not debounced** — adopted.
A caller arriving while a compile is running sets a flag instead of queuing, and the
running pass goes round once more; the extra pass re-reads the project, so the last thing
compiled is always a state observed after the last edit. Thirty-two simultaneous reloads
cost two compiles — the pass that was running, plus one for everything that queued behind
it, which is the whole of what the mechanism can collapse to. (Over HTTP the same burst
measured ten, because the requests arrive spread out rather than together; that is arrival
spread, not the coalescing falling short.)

Debouncing was considered and turned down. The UI already commits rather than streams —
fields patch on `onchange`, drags patch on `pointerup` — so a human editing produces one
patch per deliberate edit and there is no burst to collapse; a delay would only put
latency between an edit and seeing it, which is the one thing a preview must not do.
Bursts come from agents and from held-down undo, and those overlap in time, which is
exactly what coalescing collapses. Cancelling an in-flight compile was also rejected:
there is nothing to save in 2 ms of compiling, and mid-bake it would throw away a headless
browser run that is seconds deep and probably still wanted.

**Rejected: mapping a nested overlay's time up to the playhead and driving it live.** It
is what "live everywhere" would need, and each step costs something. One sequence can be
placed twice, so one overlay clip becomes two iframes and the view map stops being keyed
by clip id. The placement's own trim and effects would have to compose with the inner
clip's. And it would still be an approximation, since every overlay iframe is drawn above
the engine's canvas regardless of what the timeline stacks above it. Baking is less code
and is exactly right by construction.

---

## Subtitles and vertical

**Subtitles are an overlay entry, not a model concept** — adopted.

A transcript is the `cues` var (`[{start, end, text}]`, source seconds) of the `subtitles`
template, so it is a bin entry like any configured overlay: placed on an overlay track,
edited in the inspector (one row per cue, so a misheard word is fixed in place and the live
preview follows), hashed into the bake key, undone as one step. The only model change is a
`cues` var *type* — a list has no CSS custom property, so it reaches the template through
`window.kuma.vars` alone, which the contract already allowed for arrays. The alternative, a
fifth `BinSource` variant, would have touched the compiler, the validator, the bake, the
thumbnail job and the UI for something that "HTML templates subsume title clips" already
covers: a subtitle is a title with timing.

**Listed under the media, aligned from a clip** — adopted, replacing a first cut where
the job took only a bin entry and left placement to the user. Cues stay in source seconds
and the entry carries an `offset` var. From a *clip*, the job places the subtitles over
it in the same patch, copying the clip's start, end and speed and setting `offset` to its
`in`: at every timeline instant the template's own time is then `source − in`, so the
cues line up exactly, speed included, with no per-cue arithmetic. It goes on the first
overlay track with room at that range, else on a new one — alignment is the point, so a
clip is never pushed along a busy track the way an ordinary drop is. From a bin entry the
job makes the entry alone.

**`parent` on a bin entry, not path-shaped ids** — adopted, and it is the ground for
folders. A transcript is listed under its media through `parent: Option<BinId>`,
meaning only "shown under this entry in the browser"; nothing about rendering reads it.
Path-shaped ids (`speech/audio.mp3/subtitles`) were rejected: the id would become the
location, so moving or renaming a folder would rename every descendant and rewrite every
clip that references one, and a `/` breaks the id rule that keeps bin ids usable as XML
ids, URL segments, cache file names and pointer segments. Kdenlive stores a folder id per
clip for the same reason. Not `children` lists on the parent either: two-way lists drift.
A folder is exactly that: `BinSource::Folder { folder: true }`, an entry with a name and
children, refused on a track by the validator and by the compiler, folded in the browser
behind a caret. The tree is drawn from `parent` alone, and the fold state is the panel's
own, never the document's.

**Manual order is an optional `order` per entry** — adopted. The bin is a map keyed by
id, so its own order is alphabetical, and JSON Patch cannot move a key within an object;
an ordered map was rejected for that reason. Entries with an `order` come first, by it,
then the rest by id, so a new entry lands at the bottom and only a drag ever writes the
field: a move renumbers the siblings 0..n in one patch with the `parent` change, one undo
step. The validator refuses a dangling or circular parent, which is also what
stops removing a media entry while its transcript is listed under it.

**Cues are words; lines are the template's** — adopted, replacing a first cut that asked
whisper for 24-character lines. Grouping is presentation, and at transcription time it is
baked in at the one moment that cannot be revisited without re-running the model: from
words any line length follows, from lines the words are gone. The text is identical either
way (`-ml` is post-processing on the decoded tokens), and so is a line's timing, since any
`-ml` above 0 already places its cuts with whisper's token-level timestamps; only a
per-word highlight exposes their jitter, which is inherent to karaoke from any transcriber.
So the job defaults to `-ml 1 -sow`, the template takes `words_per_line` and a `stress`
mode, and `max_chars` stays for whoever wants whisper's own grouping. The cost is a longer
cue list in the inspector, one row per word.

**Where the words go is decided when they exist, not before** — adopted, after both
failures were reproduced against a running daemon. The job used to snapshot the project,
check the id, run the model for minutes, then patch from that snapshot. With a
`base_revision` — what the editor sent — any unrelated edit meanwhile refused the patch
and threw the transcription away (renaming one entry three seconds in was enough). Without
one, the id check was minutes stale and a JSON Patch `add` on a name taken in the meantime
*replaces* that member, so someone else's entry was silently overwritten and the job
reported success.

So the model still runs outside every lock, but nothing about where its words land is
settled until they are in hand: `AppState::apply_built` composes the patch against the
live project under the edit lock, and the id, the entry to replace, the overlay track and
the clip id are all resolved there. An unnamed transcript *mints* its name then
(`<bin>-subs`, then `<bin>-subs-2`…), which is why a second run now adds a second
transcript rather than colliding; naming an `id` is how you mean one entry, and `replace`
is the only way to overwrite it. `base_revision` is gone from this job: over minutes it
only ever meant "nobody touched anything", and a transcript depends on nothing in the
document but the entry it lands on.

**Re-running replaces the words, not the entry** — adopted. A second transcript of the
same media used to be refused outright ("bin id already exists"), which is right by
default — it would overwrite work — but it left correcting a bad language or a bad model
with no move but deleting the entry, and with it the styling, the placement and any
template an agent had pointed it at. So `replace` patches `cues` (and `offset`, which
follows the clip it is aligned to) and nothing else, and places a clip only when the entry
is on no timeline yet. The editor asks before doing it, and offers a second entry beside
the first as the alternative; the language sits in the same dialog, since forcing it is
the other thing only a person can answer, and it is remembered because a person's videos
are usually in one language.

**whisper.cpp as a subprocess** — adopted, the way melt and ffmpeg are. `whisper-cli` on
`PATH` (`KUMA_WHISPER_BIN`) and a ggml model in `~/.local/share/kuma/models`
(`KUMA_WHISPER_MODEL`), discovered at daemon start like the baker; absent is a job error
naming what to install, never a daemon that fails to start. ffmpeg extracts 16 kHz mono
WAV first, `-oj` gives JSON with millisecond offsets, `-ml N -sow` splits segments on
words to the short lines shorts use. Python `openai-whisper` and hosted APIs were passed
over for now: whisper.cpp is the model people run on a laptop, and its JSON is the only
shape the parser knows. The daemon test stands a shell script in for the binary, so the
argument plumbing, the WAV step and the patch are exercised without a model.

**Vertical is `width`/`height` and nothing else** — adopted. The compiler already read the
profile off the project, presets carry no size, templates size in `vh`, and the stage
letterboxes from the project size — so "switch orientation" is one button that swaps the
two fields in a patch. A portrait *flag* was rejected: a second source of truth for the
frame size that every reader would have to reconcile. The one thing a swap does not move
is a pixel-valued `transform` offset, and that is documented rather than guessed at.

---

## Desktop shell

The editor became an application: a launcher that opens or creates a project, and a window
per project, with the daemon's lifetime tied to the window. `app/` is an Electron main
process; the editor page inside the window is the existing UI, served by the daemon,
unchanged.

**Electron rather than Tauri** — adopted, against the grain of a Rust workspace.

Tauri was the obvious choice and lost on one point. Its Linux webview is WebKitGTK, and
the overlay baker drives **Chromium** (hyperframes on Playwright's
`chromium_headless_shell`). The premise in the manual (`docs/manual.md`) is "same HTML, two consumers": live
DOM while you scrub, baked alpha at export. Previewing in one engine and baking in another
breaks that quietly — a blend mode, a font metric or a filter that differs shows up only
after a bake, which is the slowest possible feedback loop. Electron is Chromium, so the
scrub and the export agree by construction.

What that cost: Tauri would have been ~10 MB against Electron's ~200 MB, and — the part
that actually stings — `kuma-app` could have been a Rust binary calling
`kuma_daemon::serve()` in-process, with no subprocess to supervise at all. The shell
supervises `kuma serve` instead. Judged worth it, because overlay fidelity is the product
and the binary size is not.

Also weighed and rejected: **Chromium in `--app=` mode** driven by a `kuma app`
subcommand. Right engine, almost no new machinery, but no native menus or dialogs, and a
launcher window that spawns editor windows is awkward without a process that owns them.
**Wry, Neutralino, Photino** are all system-webview, so they lose for Tauri's reason
without Tauri's compensations.

**One daemon per project, owned by the shell** — adopted.

The alternative was one daemon taught to switch projects, which is what a "launcher plus
editor" shape suggests. It was rejected: `AppState` is loaded from a project file and
handed to the router as an `Arc`, and the preview engine, job list and undo stack all hang
off it, so switching means making every handler read through an indirection and tearing
down the engine on each swap. More importantly `kuma mcp` resolves a daemon *by the
project it serves* — a daemon that changes projects underneath that check is a race with
no good answer. A daemon per project needs no daemon change at all, and multiple open
projects fall out of it.

So the shell starts one, waits for `/api/health`, and stops it when the window closes;
quitting stops all of them. A daemon that dies on its own raises a dialog with the tail of
its output and an offer to restart, rather than leaving a blank window.

**Attaching to a daemon already serving that project** — adopted, and it is the one
exception to the rule above.

Two daemons on one `.kuma.json` would both believe they are its single owner, which is the
invariant everything else rests on. And a daemon already on that file is most likely a
`kuma mcp` with a Claude Code session behind it. So the shell joins it, shares its state,
and does **not** stop it when the window closes — it did not start it. Every daemon the
shell started, it owns completely.

**The first project takes 7455** — adopted.
That is where `kuma mcp`, and so the `.mcp.json` that `kuma init` writes, looks. Opening a
project there means an agent attaches to the window you have open with no configuration.
Later projects take an ephemeral port; their agents get a private daemon, which `kuma mcp`
already explains when it happens.

**The launcher is a page in the shell, not a route in the editor UI** — adopted.
The editor UI is served *by a daemon*, and a daemon always has exactly one project. There
is no point in that page where "no project is open" is a reachable state, so a launcher
route there would have to be served by something else anyway. It lives on a `kuma-app://`
scheme rather than `file://`, so ES modules load and the CSP has a real origin to name.

**Menu accelerators for the editor's own shortcuts** — rejected.
Space, `S` and Ctrl+Z are bound in the page, where the handler can tell whether a text
field has focus. An Electron menu accelerator fires regardless, so `S` would be stolen
from every input in the inspector and Ctrl+Z would run a project undo while you are typing
a label. The Project menu therefore carries those items with **no** accelerator, and the
Edit menu keeps the native `undo`/`redo` roles, which are text editing and should stay
that way.

**Desktop features degrade rather than gate** — adopted.
`ui/src/desktop.ts` exports `desktop()`, which returns the preload's bridge or `null`. The
native file picker and the menu commands are behind it; in a browser tab the UI is exactly
what it was. `kuma serve` plus a browser has to keep working — it is what CI, a remote
machine and `kuma mcp` all use.

**The shell distrusts the binary it runs** — adopted, after it bit someone.

`kuma init` is an external program, and the shell can be pointed at a `kuma` older than
the checkout — a stale `target/release/kuma`, or one `cargo install`ed months ago. A
binary from before the bin refactor writes a project with `tracks` on it and no `bin`,
which nothing here can open. The first report of this was a new project that created its
folder, failed to open, and then refused to be created again because the folder was in the
way: three confusing symptoms for one cause.

So `create` reads back what `kuma init` wrote and, if it cannot be opened, **removes the
directory it made** — a folder that blocks a retry while being useless is worse than no
folder — and says the binary is the problem. `checkOpenable` names the old format when it
sees one rather than reporting "not a kuma project", which sends people to inspect a file
that is fine for the version that wrote it. And the launcher's footer shows which binary
was resolved and whether its commit is an ancestor of HEAD, which is what `build.rs`
stamps the commit into `--version` for in the first place. Only a strict ancestor is
reported, so a binary built from another branch or a non-git install stays quiet.

**Nothing the daemon serves may be reused without revalidating** — adopted, after this
turned out to be the real bug behind two rounds of misdiagnosis.

`ServeDir` sent no `Cache-Control` and no `ETag`, only `Last-Modified`. A browser then
falls back to *heuristic* freshness: it invents a lifetime from the file's age and serves
the response without asking again. So an editor window that had cached `ui/dist` kept
running that bundle after a correct rebuild — the files on disk were new, the daemon was
new, and the window was executing month-old JavaScript. It reported `t.tracks is not
iterable`, which reads exactly like a stale build, so the first two fixes chased staleness
on disk and found nothing wrong with it.

The router now adds `Cache-Control: no-cache` to every response, `if_not_present` so the
handlers that chose `no-store` keep it. `no-cache` permits storing and requires
revalidating, which on loopback is a 304. It covers more than the editor: a template being
authored is reloaded constantly, a regenerated thumbnail keeps its URL, and API JSON is
live state that was never safe to cache.

A cache entry stored *before* this keeps its invented freshness, so the shell also clears
its session cache at startup. Everything it loads is on loopback and worth nothing between
runs.

The lesson worth keeping: "the artifact on disk is current" and "the running program is
that artifact" are different claims, and only the second one matters. Both earlier fixes
checked the first.

The same reasoning covers `ui/dist`, which is not in git either and which the *daemon*
serves. A build from before sequences became bin entries reads `project.tracks`, spreads
it, and dies with `t.tracks is not iterable` before the editor draws anything — a message
that names nothing a user could act on. That one is not a footer warning: the window is
certain to be broken, so opening a project checks whether `ui/dist` is older than `ui/src`
and asks first, with "Open anyway" kept because the check is an mtime heuristic and must
never be a hard no.

Three stale-artifact traps in a row (`app/dist`, the `kuma` binary, `ui/dist`) is a
pattern, not bad luck: the shell is the one component that runs all three and is therefore
the only place that can see the skew. `app/dist` it simply builds, since it owns it. The
other two it refuses to paper over, because rebuilding a Rust binary or the daemon's own
assets behind the user's back is not the shell's call.

**Running daemons leave a note, and `kuma servers` reads them** — adopted. Only the
daemon on 7455 could be found from outside; every other project the shell opens gets an
ephemeral port, as does a `kuma mcp`'s private daemon, and the way into one of those in a
browser was reading the shell's log. So `kuma_daemon::serve` writes
`$XDG_STATE_HOME/kuma/daemons/<addr>.json` (`running.rs`: url, project, pid, start time)
for as long as its server task lives, and `kuma servers` (`ps`) lists them, `--json` for a
script. Not `$XDG_RUNTIME_DIR`, which would be the textbook home for runtime state: a
desktop session sets it and an ssh shell, cron or `sudo -u` often does not, so the app's
daemons and a CLI asking about them would look in two places. `KUMA_DAEMONS_DIR`
overrides it, which is how the daemon's integration tests keep out of the real one.

The shell stops its daemons with `SIGTERM`, so `kuma serve` catches it, removes its note
and calls `process::exit` — not a return from `main`, which drops the runtime and so waits
for blocking work such as a render, where the signal's default stopped at once. A note is
still a claim, not a fact: a process killed with `SIGKILL`, or crashed, cannot take its note
away. So readers check. `running::notes` deletes a note whose process has gone (`/proc`,
where there is one) or whose port refuses connections — refuses, not times out: a slow
handshake is a busy machine — so every reader agrees on that much; `kuma servers` then asks
the rest what they serve, all at once, deletes a note whose port answers for another
project, and lists one that does not answer as *not answering* and keeps it, because a busy
daemon is still a daemon. Notes are keyed by address, so a daemon that
takes over a killed one's port replaces its note, and the old guard, if it ever drops,
removes only a note that still carries its own pid. A daemon on `--bind` that left no note
— a kuma from before notes — is still listed, found the old way.

Not done with it, and worth doing next: `kuma mcp` and the shell look for a daemon serving
their project on 7455 alone, so a second project open in the app gets an agent with a
private daemon on the same file — two writers. The notes are what would let both find the
one already serving it, on any port.

Still open here: packaging (there is no `electron-builder` config, so the app runs from the
checkout), remembering window size and position, and opening a second project from an
editor window rather than going back to the launcher.

---

## Project model

**One bin holds everything placeable** — adopted.
Media files, configured overlays and colours all live in `Project.bin`, keyed by a short
id, each with a name, a source and optional probed metadata. Previously media sat in
`assets` while overlays and colours existed only inside a clip's `src`, which meant an
HTML animation had nowhere to live that a video file did. Real editors do not make that
split: Kdenlive's Project Bin holds title clips and colour clips next to footage.
*Lands in `crates/kuma-core/src/model.rs`: `BinItem`, `BinSource`.*

**A clip is a placement, not a thing** — adopted.
A clip carries `bin`, `start`, `end`, `in`, `speed` and `effects`, and never a source.
What is shown lives on the bin entry; when it is shown lives on the clip. The
`ClipSource` enum is deleted, so the compiler, validator and UI each lost a match arm
rather than gaining one.
*Lands in `crates/kuma-core/src/model.rs`: `Clip`.*

**Overlay vars live on the bin entry** — adopted.
Editing an overlay's text edits its entry, and every placement follows. A second wording
is a second entry. This is the behaviour of a title clip in any NLE, and it is what makes
a named, thumbnailed row in the browser mean something. The cost is that varying one
placement takes two operations instead of one, which JSON Patch absorbs into a single
atomic call.

**A two-tier model: reusable templates inline, one-offs in the bin** — rejected. (A
different split was made later; see *Overlays and blueprints*.)
Considered making the split by intent, so a location tag stayed a template plus vars on
the clip while a bespoke animation became a bin entry. Dropped because the distinction is
about expected reuse rather than about the content, and because the argument for it
rested on an agent cost that does not exist: adding an entry and a clip is two operations
in one patch, one revision, one undo entry. One mechanism is also less code than two.

**HTML overlays subsume title clips** — adopted.
Kdenlive needs a separate title-clip producer. kuma does not, because an overlay with a
text var is a title. `BinSource` therefore has three variants, not four.

**Transitions stay out of the bin** — adopted.
A transition is a relationship between two adjacent clips on one track, not something
that occupies time on its own, so it has no entry to own. Kdenlive agrees by placing
Compositions and Effects in tabs beside the Project Bin rather than inside it.

**`in` applies only to video and audio entries** — adopted.
A still, a colour and an overlay are generated to fit the clip and have no timeline to
offset into, so a non-zero `in` on one is a validation error rather than a silent no-op.
*Lands in `crates/kuma-core/src/validate.rs`, via `BinItem::is_timed_media`.*

**Probed metadata tolerates unknown keys** — adopted.
`MediaMeta` drops `deny_unknown_fields`. It is written by the probe, and probe output
evolves, so a document written by another build must still open. This was found the hard
way: a stale `codec` key made the daemon refuse to start.

**No upgrade path; the format stays version 1** — adopted, superseding a v2 migration.
A `migrate` function with v1 fixtures and tests was written and then removed once it was
established that nothing is using kuma yet. About ninety lines that could only ever have
run against documents that do not exist. Changing the format later means bumping
`PROJECT_VERSION` and writing one.

## Naming

**One meaning per word** — adopted.
"Asset" had come to mean both a media file in the project and a reusable template in the
user's library. It now means neither: the project has a **bin**, the user has a
**library**. Model types renamed `MediaKind` and `MediaMeta`; tools renamed `add_media`
and `probe_media`; routes `POST /api/bin` and `GET /api/media/probe`; the command is
`kuma add-media`.

**Call it `bin`, not `media` or `assets`** — adopted.
`bin` is the film-editing term of art, inherited from the cloth-lined bin that trims hung
into between the rack and the splice, and kept deliberately by Avid so film editors would
recognise what they were looking at. `media` was the plainer alternative and was passed
over because the map holds overlays and colours too, which are not media.

## MLT compiler

**Producers start at `in="0"`; the playlist entry does the cut** — adopted.
Putting the clip's source in-point on the producer element clamps its playtime, so every
trimmed clip played its first frame and froze for the rest of its length. This was the
showstopper of the review. The cut belongs to `<entry in out>` alone.
*Lands in `crates/kuma-mlt/src/compile.rs`: `emit_clip_producer`.*

**A track that gives nothing is left out of the graph** — adopted. A hidden track's picture
and a muted track's sound were hidden on the tractor (`hide="both"`), its clips still
compiled, so a hidden subtitles track — how captions reach the SRT without being burned in
— baked every frame of a long video for a picture nobody sees. Now a track contributes its
picture unless hidden and its sound unless muted (`Project::track_streams`), and one that
gives neither is not compiled, as the half graphs already did. A hidden track with sound
keeps its sound (`hide="video"`). The daemon's bake set reads the same function, so the
compiler and the daemon cannot disagree again (see "What broke" under *Nested sequences*).
Not done: a sequence placed only on a left-out track is still compiled, and its overlays
baked — a cost, not a failure.

**The golden MLT file is the regression oracle** — adopted.
`tests/fixtures/reference.mlt` is regenerated with `UPDATE_GOLDEN=1` and the diff is read
by hand. It earned its keep during the bin refactor: the compiled XML came out
byte-identical, which is the proof that restructuring the model changed no pixels. It did
so again through nested sequences — the emitted document for the pre-existing tracks did
not move by a byte while the compiler was restructured around them, and stayed still
through two later refactors of the same code.

**The DTD is a local copy with two fixes** — adopted.
`tests/fixtures/mlt-xml.dtd` is not what MLT 7.22 ships. `properties` was declared as
exactly one `property`, which no real document obeys, and `playlist` did not allow
`filter` — although MLT attaches one to a playlist and honours its frame range, which is
how Kdenlive carries track effects and how a nested sequence's placements carry their own.
Both were measured before the DTD was relaxed, and the evidence is written beside the
declarations. Prefer fixing the copy over emitting worse XML to satisfy it.

**A baked overlay is read at the project's rate, `force_fps`** — adopted, then superseded
by `qimage` (the next entry), after subtitles
rendered later and later behind the preview. A bake is one PNG per timeline frame, but an
image sequence carries no rate, and ffmpeg's image2 demuxer reads one at 25 fps: in a 30 fps
project every animated overlay played at five sixths speed, a fifth of a second late per
second into the clip. The preview never showed it because the open sequence's overlays are
live DOM, and the render test's bake was a box that does not move. The compiler now sets
`force_fps` to the project rate on every animated bake, and
`a_baked_overlay_plays_at_the_project_rate` reads a bake whose frame k is grey level 4k.
MLT's own sequence readers (`pixbuf`/`qimage` with a `%06d` resource) were measured frame
exact too, by seek and in sequence; `force_fps` was kept as the one-line change.

**Animated bakes are read with `qimage`, in the preview and the render alike** — adopted,
replacing `avformat` and `force_fps`, after a nested sequence's overlays played once in the
preview and were gone the second time. ffmpeg's image2 demuxer cannot seek backwards in a
sequence (MLT 7.22, FFmpeg 6.1): after one backward seek the `avformat` producer serves the
frame it had reached for every position, paused or playing, and a finished overlay's last
frame is transparent. Nothing on the producer helps — `force_fps` or not, `seekable=0`,
`seek_threshold`, `noimagecache`. `qimage` (`ttl=1`, `begin=1`) reads one file per frame, so
it has no rate to force and seeks anywhere; `pixbuf` does too, but came within 57 dB of
`avformat`'s pixels where `qimage` matched them exactly.
- **Preview-only was tried first and dropped.** Only the engine seeks backwards, so a first
  version kept `avformat` for renders, which decode a 1080p PNG about twice as fast with it.
  A full render of the runwiththewind master (26 574 frames, `youtube-1080p`, six threads)
  took 1399 s with `qimage` against 1172 s with `avformat`, the `qimage` run first and so
  reading the footage cold: at most 19% slower. The two films were identical except for 130
  frames, and in those `avformat` showed a map one frame ahead of where the timeline was
  (bake file 23 for 22) while `qimage` was exact; read alone from its start, the same bake
  was exact through either. So one reader is also the more accurate one, and the preview
  reads bakes exactly as the render does. Not measured with `youtube-nvenc`, where a
  cheaper encode leaves decoding a larger share of the frame.
- `qimage` reads each file on its own, so a timeline can no longer lose an overlay's alpha
  to an RGB first frame. The repair (`first_frame_rgba`, in the field report below) is
  kept: the moving WebP preview (`Baker::preview`) still reads the sequence through ffmpeg.
- `begin=1` is a contract with the baker's `frame_name`, which numbers from 1.
- `a_baked_overlay_seeks_backwards` (kuma-daemon `tests/engine.rs`) fails on `avformat` at
  the first backward seek.

The frame cache of `sample_frames` is keyed on the compiled document, like the preview,
rather than on the project revision and the bake paths: under the old key, a kuma that
compiles differently kept serving frames an older one had sampled, which is how this bug
first looked unfixed after it was fixed.

## Overlays and blueprints

**An overlay belongs to its project; a blueprint belongs to the user** — adopted, format
version 7. "Template" meant two things: the library's reusable overlays, and every one-off
an agent wrote into a project's `overlays/`, which the search path loaded as a template too.
An entry named a template id, so a library edit re-styled finished videos and a project
rendered differently on another machine.

- An **overlay** is a project folder, `overlays/<name>/` (`overlay.json` + `index.html`);
  an entry names it, `{ "overlay": "overlays/<name>", "vars" }`, relative and inside the
  project. The folder is the identity: the manifest has no `id`.
- A **blueprint** is the same shape in `<library>/blueprints/`, read only from libraries,
  never through an entry.
- Every move is a copy (`crates/kuma-daemon/src/overlays.rs`): using a blueprint copies it
  in; a folder reaches the bin only by `import_overlay`; entries may share a folder and
  **Make unique** copies it for one; **Save as blueprint** copies an entry back to the
  library with its vars as defaults. Undo leaves copied folders on disk.
- `kumaTemplate()` in `_vendor/kuma.js` keeps its name: every blueprint calls it.
- **No migration**: a v6 project with template entries is refused on open, saying how to
  convert it; one without is stamped.

**Import copies from anywhere** — adopted, reversing a first cut that refused folders
outside the project. Dragging an `overlay.json` in from any folder is the natural gesture;
it is copied into `overlays/` first, so the project still owns what it plays.

**Every library's `_vendor/` is a layer** — adopted. `_vendor/<file>` resolves file by file:
the overlay's own `_vendor/`, the one beside it, then every library's, highest precedence first
(`Baker::vendor_layers`). Replaced: the one `_vendor/` of the highest library that had one — a
library shipping only its helpers (`mat.js`) hid kuma's `kuma.js` when listed last, and its
helpers were never found when listed first. The key hashes what is staged, so adding a library
with a `_vendor/` re-bakes every overlay once. `vendor_shadowed` compares a project copy with
the first library that has the name.

**A project names the libraries it uses** — adopted, format version 10. A series' house
library (blueprints, `_vendor/`, presets, fonts, design system) lives beside its videos, and
`KUMA_LIBRARY` had to be set in every shell, launch and `.mcp.json`. The document's
`libraries`, relative to the project when possible (`../overlays-mat`, so the two move
together), are read after the user library and before `KUMA_LIBRARY`'s. As a field it is an
edit — undoable, in the history, an agent's patch — and the project file says what its renders
need. The daemon follows it wherever a document lands (`AppState::commit`, so undo and restore
too), re-reading blueprints, `_vendor/` layers and fonts and sending them as a `libraries`
event before the edit's `project_changed`. A missing library (drive unmounted) warns and
reads empty.

Rejected: **a machine-wide list** (`libraries.json`, tried first) — one series' library
appeared in every project's New menu, and removing it for one removed it for all; projects
must stay independent. **Importing a library** (copying every blueprint in) — dozens of unused
overlays, when blueprints are already copied one by one on use. **A file beside the project**
(like `.mcp.json`) — no undo or history, and the project file would not say what it needs.

**An agent sets a library up from its path** — adopted: "use the library in `/path`" is
enough. `add_library` (answering with what the library holds and the docs at its top),
`list_libraries`, `list_design_systems`, `apply_design_system`, `list_effect_presets`; the guide
and skill give the order. Presets are listed raw, `$expr` and all: expanding them in the daemon
would copy the editor's `expandPreset` — **deferred** until both can share one.

**Named vaults** — superseded by a project's libraries, above.

**Blueprints and presets live outside the codebase** — adopted. kuma reads
`$XDG_DATA_HOME/kuma`, then every `KUMA_LIBRARY` directory, later winning; presets also
come from the project's `presets/`, blueprints never do.

**`library/` in the repo is a starter set, not a runtime path** — adopted.
`kuma library` installs it into the user library. Tests point `KUMA_LIBRARY` or the baker
at the repo copy.

**A matching search path for media** — deferred.
Templates got a library; media did not, so a shared animation or sting folder has no
first-class home and each project relinks it by hand. Absolute paths already work, so
this is about browsing and organisation rather than capability.

## Classic titles and fonts

**A title is a blueprint whose every look is a var** — adopted. Kdenlive has a title
producer and a title editor; kuma already decided that HTML overlays subsume title clips,
so a "classic" title is `library/blueprints/title` (and `title-subtitle`): typography
(`font`, weight, italic, size, colour, case, spacing, line height, alignment), layout
(position, anchor, max width), outline, shadow, a box, and an entrance and exit by name.
Size is a percent of the frame's short side, so a title reads the same in portrait.

**The bin's New menu is manifests saying `create`** — adopted. *+ New* in the bin (and a
right-click, which creates inside the folder under the pointer) lists every blueprint with
a `create` label, then *Overlay from a blueprint…*, *Sequence…* and *Folder…*; the desktop
menu has *New Title*. Rejected: a list of classic kinds in the UI, which a user's own
blueprint could never join, and a separate "title" source variant, which the overlay
already is.

**Created without a dialog, one folder each** — adopted. The entry is named "Title",
"Title 2"…, opened on the workbench with its vars in the inspector; renaming is the bin's.
Considered: every title sharing one `overlays/title` folder, since the vars carry
everything. Rejected by the user: nobody should have to look in `overlays/`, and a shared
folder makes an edit to one title's markup an edit to all of them. The bin's folders are
how titles are organised.

**The workbench opens an entry at the middle of its length** — adopted. It opened at 0,
where every overlay with an entrance is invisible, so a title made from the bin appeared
as a blank stage. Where it was left still wins after the first look.

**Vars are shown in the order the manifest writes them** — adopted. `vars` is an
`IndexMap` (with `serde_json`'s `preserve_order`, already on); it was a `BTreeMap`, which
showed every blueprint's controls alphabetically. The resolved vars are in the bake key, so
every cached bake misses once.

**`group` and `when` are presentation** — adopted. `group` folds vars into sections of the
inspector; `when` hides a control while other vars do not hold the given values (an outline
colour with the outline off). A hidden var keeps its value and still reaches the overlay,
and the manifest check refuses a `when` naming a var that is not there or a value it
cannot take. Rejected: a `groups` array at the manifest's top level, which says the same
thing twice once vars keep their order.

**Entrances and exits are named, in `_vendor/kuma-motion.js`** — adopted. The same nine
entrances and seven exits for every classic blueprint, so an enum means the same thing in
each. Shared like `kuma.js`, not copied into projects, which means changing what a name
does re-animates finished videos: the names are a contract, keep them stable and add
rather than change.

**A `font` var is a family name, resolved against folders of font files** — adopted.
The search path is every library's `fonts/`, then the project's `fonts/`, which wins
whole: a project carrying a family renders that one. The family, weight range (a variable
font's `wght` axis) and italic are read from the files' own tables (`ttf-parser`), so a
file dropped in under any name is found under the name a person types. kuma writes the
`@font-face` rules into the contract; each face has one name in its family,
`<family>/<i>.<ext>`, which the bake stages under `_kuma/fonts/` and the daemon serves
under `/fonts/` (to the preview and to the editor's font picker alike), and the bake key
hashes the font bytes — a digest taken when the file is read, not on every bake. The
starter set is twelve open-licence families (`library/fonts/`, licence beside each:
OFL, Apache, and the Ubuntu Font Licence), 9.4 MB. Rejected:
- **System fonts.** A project would render differently on another machine — the problem
  copying blueprints exists to avoid.
- **Fonts inside each overlay folder.** Choosing a family from a list would have to copy
  files into the folder, so a var edit would have a filesystem side effect.
- **Google Fonts.** Network in a bake; the lint already refuses it.

`.ttf`/`.otf` only: WOFF and WOFF2 are compressed and would need decoding to read a name.
Adding a font is a file, not an edit, like an overlay folder: it is copied into the
project's `fonts/` or, for every project, the user library's.

**A file that also names a family its folder has joins that family** — adopted. A family is
name id 16, else id 1 (Windows English first, as FreeType); that id's other names — localized,
and Macintosh Roman ones when ASCII, which kuma now reads — are aliases. `MPLUSRounded1c-Bold.ttf` has no id
16, a Windows "Rounded Mplus 1c Bold" and a Macintosh "Rounded Mplus 1c", so "Rounded Mplus 1c"
lacked its 700. A face whose aliases name another family in the same folder now joins it at its
OS/2 weight, as fontconfig (and so Chrome's `local()`) does; it still answers to its own name
(`Face::family`), so existing vars draw the same, and leaves the picker. Limits keep families
distinct: only aliases of the id read (id-16 "Inter Display" never joins "Inter"), only within
one folder, only into a family that joins no other. Bake keys move only for families that gain
a face (the starter set and 228 system families wrote identical CSS). Rejected: stripping weight
words ("Bold", …), a guess about language; taking the Macintosh name as the family, which
renames fonts whose Macintosh records are the legacy ones.

**Fonts are added by path** — adopted, as media and overlays are. `POST /api/fonts
{ path, shared }` (the **+** by a font picker, MCP `add_font`): the desktop app's picker
gives the path, a browser tab types it, and the daemon reads and copies the file. A first
cut uploaded the bytes instead, which works from a browser that cannot say where a file is
and from an editor on another machine than the daemon; it was the one upload-shaped route
in an API that otherwise takes paths, and a CLI or an agent had no way in. **Deferred: the
byte upload**, for the day the daemon runs apart from the editor. It is a fallback beside
the path, not a replacement, and it is not only for fonts — adding media and importing an
overlay from anywhere have the same limit then.

**A library font is not copied into the project** — adopted, for now. A project names a
family that lives in the library the way it references `_vendor/`, so opened on a machine
without the family it renders in the overlay's fallback stack, and `check_overlay` warns
`font_missing`. *Collect fonts into the project* is the obvious follow-up, **deferred**.
Save as blueprint has the mirror gap: a blueprint saved from an entry that uses a project
font names a family the library may not have.

**`kuma library` always refreshes `_vendor/`, and adds new faces to installed fonts** —
adopted. It skipped any folder that existed, so a new or changed file in `_vendor/`
(`kuma-motion.js`) never reached an existing install without `--force`, which also
overwrites blueprints someone edited. `_vendor/` is kuma's runtime rather than a user
asset — the blueprints installed beside it need the one shipped with them — so it is always
replaced; a font family already installed takes the faces it lacks; everything else there
is left alone. Considered: merging missing files into every folder, which would also bring
back a file someone deleted from their own copy of a blueprint.

**What `_vendor/` reads is not the overlay's** — adopted. The lint counts the stylesheets
an overlay links as part of what it reads, so `kuma.css`'s `var(--var-size, 1)` made every
overlay linking it read `size`, and the titles, which have none, were told they read an
undeclared var. A read in a `_vendor/` stylesheet now counts toward a var being used (so
`size` is not reported unused where `--u` is how it is read), never toward one being
unknown. Rejected: excusing every read that has a fallback, which would also have hidden a
typo like `var(--var-colr, red)` in the overlay's own CSS.

**The older text blueprints take a `font` and a `lang` var, defaulting to what they drew** —
adopted. `section-title`, `lower-third` and `location-tag` hard-coded `"Segoe UI", system-ui,
sans-serif` with no `lang`, so a Japanese name meant copying the folder. Each now declares
`font` and `lang` (ungrouped, as in `subtitles`), the old stack kept as fallback. Default
**Roboto**: hyperframes maps `"Segoe UI"` to its bundled Roboto, so that is what every bake drew
(measured: two pixel-identical, `lower-third` 78.8 dB PSNR); the live preview, which lacked the
mapping, now matches the bake. Rejected: **Inter**, the titles' default (re-styles new copies,
33.7 dB); **a system family** — `font_missing` where not installed, and the machine dependence
the font path exists to avoid.

**More classic blueprints** — deferred. Shapes, rolling credits and crawls, a quote card,
a progress bar, a spotlight, a timer, a checklist, a typed code block: the same pattern,
each with `create` once it exists.

## Preview

**Engine reload is keyed on non-overlay state** — superseded, by "the daemon decides when
the engine needs a new timeline" under *Nested sequences*.
The rule itself still holds — an overlay-only edit on the open sequence must not reload
the engine — but the client no longer works it out. The daemon compares the compiled
document instead, which covers this case and the ones a client-side key kept getting
wrong.

**Overlay iframes are driven through the hyperframes player** — adopted.
When the runtime's player is up, seeking goes through it, which is the same scrub path
the bake uses. Driving GSAP timelines and Web Animations directly is the fallback for
before it loads.

**A compile error does not mark the engine dead** — adopted.
The preview socket distinguishes "no engine" from "this timeline failed to compile"; only
the first disables playback.

**No wall clock in the engine** — adopted.
Without an audio device, SDL's dummy driver still paces the callback in real time, so
playback is always audio-paced and the alternate clock path was dead code.

**Picture and sound as two graphs** — adopted, and built end to end. Today one graph carries both, so an audio edit changes the compiled document and
the engine rebuilds every producer and re-sends a picture that did not change, pausing
playback to do it. That will not survive audio effects, where dragging a knob is an edit
per step. The split: `CompileOptions::streams` (`Both`, `Video`, `Audio`) compiles a half
graph from the same document. The video half drops tracks that only sound, decodes no audio
(`audio_index=-1`) and keeps only the video half of each transition; the audio half drops
tracks that make no sound, overlays included (so it needs no bake), decodes no video
(`video_index=-1`) and keeps only `mix`. A render is always `Both`, so the golden file and
melt are untouched. `each_half_graph_matches_the_full_graph` in `kuma-mlt/tests/render.rs`
is what makes this an optimisation and not a second renderer: per-frame MD5s of each half
must equal the full graph's, and it was checked to fail when either half drops a filter.

The engine holds the two graphs on two threads. The sound's thread is the clock: samples
actually handed to the device, counted from the frame playback started on. The picture's
thread shows the frame that count has reached, dropping frames when late, and a frame it
finishes after a pause or seek is dropped rather than shown over the seek's. Both threads
seek by frame index into graphs of the same document, which is why speed and nested
sequences need nothing of their own here: the compiler already put them in both.
`load-video` and `load-audio` swap a graph between frames without pausing, and open it
on a thread of their own (see *Play answers at once* below).
`kuma-daemon/tests/engine.rs` pins the pacing, frame by frame, and was checked to fail
with a picture that runs free.

`preview::reload` compiles both and stamps each, and sends the engine only the graph whose
document changed: a colour reloads the picture, a volume the sound, a cut both. Clients
still ask on every edit and never say which half; `/api/preview/reload` reports it, and
`an_edit_reloads_only_the_graph_it_changes` pins it. Audio-reactive visuals do not
couple the halves again: they are meant to be prebaked from an analysis of the sound into
an overlay, the way subtitles are, not drawn by MLT's audio filters in the video graph.

Not built, recorded for when the video half is too slow:

- **Frames in parallel.** MLT's own consumers render several frames at once
  (`real_time` above 1; Shotcut's and Kdenlive's "parallel processing"). The engine pulls
  frames itself, so it would be a worker pool rendering and encoding ahead of the playhead,
  reordered before sending. It raises playback throughput, not single-seek latency, and not
  every MLT service is thread-safe: compare parallel against serial output first. Only
  sensible once sound is its own graph, since audio has to be pulled in order and on time.
  Renders now do this through melt, and `parallel_frames_render_what_serial_frames_do` is
  the comparison (see *Bake and render speed*).
- **Tracks in parallel within a frame.** Not possible with MLT as it is: a tractor pulls its
  tracks in turn. It would mean an upstream change or the engine blending tracks itself,
  which is a second compositor and refused as such. It is the one thing that would help
  scrubbing.
- **Cheaper, available now:** decoder threads (the avformat producer's `threads`
  property, which changes speed and not output), JPEG encoding off the pull thread, and
  caching heavy nested sequences the way bakes cache overlays.

**Play answers at once, and says so** — adopted, after "the play button toggles, but
nothing starts" (issue 35). Measured on a 45-clip, two-track 1080p timeline: opening the
picture's graph took 1.6 s and the sound's 1.3 s, and the engine did it on the thread
that reads commands, so a play sent after an edit — every edit reloads a graph, and so
does every finished `preview-bake` — waited behind both: 3.5 s from the press to `ok
play`. Meanwhile the UI had flipped the button to "pause" over a still picture and heard
nothing back, because the daemon logged the engine's `ok play` and `err` lines and
forwarded neither. Two changes:

- **Graphs open on a loader thread**; the command thread only swaps the opened graph in.
  A play or seek after an edit is answered on the graph already held (2 ms to `ok play`,
  measured), and the new graph lands between two frames as before. Loads of one graph
  queued behind each other open only the newest, so a burst of edits opens one graph,
  and the graph swapped out is closed there too. MLT's Qt module makes its
  `QApplication` with the first Qt service, so the engine makes a `qtblend` on the main
  thread first. A play before any timeline is open is held (`ok waiting …`) rather than
  refused, and a seek before it is kept rather than clamped to frame 0.
  `a_play_never_waits_behind_a_load` pins both, with a graph of 300 producers; it fails
  on the old engine.
- **The socket says what became of a play**: `playing`, `waiting` (why), `refused` (why),
  and `engine` for its other errors, at most one every 5 s since a broken frame repeats.
  Between the press and the first frame the button pulses and the stage badge says what
  it waits on — the engine, the timeline loading, the first frame — and after 3 s a toast
  says it again; a refusal turns the button back off with the reason. This is the half
  that matters whatever the cause: the first frame after a seek into long-GOP footage
  still costs about a second (decoding from the keyframe), and an engine starved by
  bakes is slow too, but neither is silent any more.

Not done: the first frame of a play still renders behind the producers a load is
opening (MLT serialises avformat opens and seeks), about a second in the measurement
above; and a seek's frame is still rendered on the command thread, so a play sent behind
a slow seek waits for it.

**Proxies, and ½ means them** — adopted, after "even the clips start black; moving the
cursor does not show the frame I want" on phone footage. Long-GOP footage keeps a whole
picture only every few seconds, so a seek decodes from the last one: measured on 4K 10-bit
HEVC with a keyframe every 4 s, 2.6–3.8 s to a clip's first frame, and playback froze 2.7 s
at every cut, because each clip has a decoder of its own that starts cold. The preview
resolution did not help: MLT decodes at the file's size and scales after.

- **What a proxy is.** The file's first video stream at half the project's frame, fitted as
  the preview fits the file, constant rate (phones record a variable one), every frame a
  keyframe and no B-frames, x264 quality 28, no sound. Measured on grainy 1080p at about
  49 Mbit/s: 4 Mbit/s at 540p (1.8 GB an hour, 8% of the original) and 14.6 Mbit/s at
  1080p (6.5 GB, a 4K project's). A keyframe every 15 frames was 40% smaller at 540p but
  makes a seek decode up to 15 frames (≈150 ms at 1080p); every frame a keyframe is what
  makes a seek one decode. End to end on the HEVC timeline, a seek went from 0.6–2.9 s to
  20–33 ms.
- **Which files.** Only footage slow to seek: not a codec that is all keyframes already
  (ProRes, DNxHR, MJPEG, PNG…), not 720p or smaller, not one with alpha (a proxy would
  lose it), not one no bigger than the proxy. The verdict is a `.none` marker, so a file is
  probed once. An entry's own `proxy` (the document field, for a proxy the camera made)
  still wins over a generated one.
- **½ means proxies, full means originals** — one setting instead of Kdenlive's two
  (monitor resolution and a proxy switch, independent there). ½ shows a proxy made for
  exactly that size, so nothing is stretched; full is for judging the real thing. ¾ is
  gone: it decoded the originals and still was not exact. The daemon snaps any scale it
  is sent to one of the two (`PreviewHandle::set_scale`), so no client can ask for a
  size proxies were not made for.
- **Cache, not document**, like a bake: `.kuma/proxies/<key>.mp4`, the key a hash of the
  file's path (within the project when it is there, so moving the project keeps its
  proxies), length and modification time (not its bytes: gigabytes), the size it is
  made for and a version. A replaced file, or a project resized, makes new ones; a prune
  drops the old. Written under a `.tmp-` name and renamed, so a crash leaves nothing a
  later compile would read — Kdenlive writes the final name directly and reuses any
  non-empty file there.
- **Made behind the compile**, as nested overlays are baked: a compile at ½ uses the
  proxies the cache has, and the rest play as they are while one `proxy` job at a time
  makes the next, entries placed in a sequence first. Each job starts the next as it ends,
  so the cache fills with no editor open; clients reload when one ends. ffmpeg runs under
  `nice`: the preview engine is what the person is waiting on. A file whose proxy fails or
  is cancelled is not tried again until a forced reload; a cancel also stops the chain.
- **Only the picture's graph reads a proxy.** The sound is cheap to seek and keeps its
  exact timing from the file, so proxies carry none.

Also from that report: the engine now **skips a seek another one has overtaken** — it was
drawing every position a drag passed, seconds behind the pointer on slow footage.
`a_seek_overtaken_by_another_shows_nothing` was checked to fail without it.

Not done, in order of what is next: encode proxies on the graphics card when there is one
(VAAPI, NVENC, VideoToolbox — Kdenlive's default where available); MLT's own hardware
decoding (`hwaccel`, present in 7.22) to make full tolerable; one decoder per file rather
than per clip, so a cut within one file starts warm.

**An overlay off the playhead is hidden by `visibility`, never `display`** — adopted, after
a template rendered one size in the editor and another in the render. `display: none` gives
an iframe a **0×0 viewport**, and a template is allowed to measure itself — fitting a line
of text to its column is the ordinary way. The stage created every overlay wrapper hidden,
so those scripts ran against nothing, read `0` and kept whatever they had; the bake loads
the same page full-size and got it right. It only bites when the clip is not under the
playhead as the iframe loads, which is the ordinary case and is why it survived so long:
a clip you are looking at gets shown by a stray update before its scripts run.
`visibility: hidden` keeps the box, so the page always sees the project frame; it costs the
layout and skips the paint, which is the half that matters. The wrappers are absolutely
positioned, so laying them all out moves nothing.

**The preview mixes in float too** — fixed. The engine asked MLT for 16-bit sound, and the
format asked for reaches the master's own filters, between a gain and the limiter after it:
whatever the gain took over full scale was cut off before the limiter saw it, so a hot
master sounded distorted. It asks for `f32le` now, and `AudioOut::push` makes the 16 bits
SDL plays, held at full scale. Measured on a tone taken to twice full scale into a −6 dB
limiter: the old engine played, sample for sample, what melt renders with
`mlt_audio_format=s16` (third harmonic at −12.9 dB, up to 8,211 steps of 16-bit sound from
the float render); the new one plays what melt renders with `f32le` (−117.6 dB, 0 steps).
`a_hot_master_previews_as_it_renders` compares the two through SDL's `disk` audio driver,
which writes down what the device is handed.

The SDL device stays 16-bit rather than float: a mix over full scale has to be held there
before it leaves, or a system volume below 100% would play it clean where the exported file
clips.

## Editor tabs and the overlay workbench

**The centre of the window is tabbed** — adopted. One tab is the sequence being edited
(the engine's picture with that sequence's overlays live on top); every other tab is one
overlay entry open in a workbench. Kdenlive tabs its monitors for the same reason: a
timeline is not the only thing worth looking at, and the thing you are making is not
always in it yet.

The occasion was overlays. An overlay entry could only be seen by placing a clip of it and
scrubbing the timeline to where that clip happened to be — so *creating* an overlay was
stuck behind *deciding where it plays*, two decisions that have nothing to do with each
other. Worse, iterating on one meant leaving a placement lying around in the middle of a
cut you were not editing.

**A tab is an editor, not a document** — adopted. `state.tab` is the empty string for the
sequence monitor and a bin id otherwise; ids must match `[A-Za-z_][A-Za-z0-9_-]*`, so the
sentinel cannot collide with an entry. `state.overlays` is which workbench tabs are open,
pruned on every refresh exactly as the open sequence is, because an agent edit or an undo
can remove the entry a tab is showing.

**One tab per open sequence, Kdenlive's timeline tabs** — adopted, superseding this
entry's own earlier reading that it should not be built. That reading conflated two
things: several sequences *running* at once, which would indeed be a second engine and is
still not built, and several sequences *one click away*, which is all a tab strip has to
be. Kdenlive's timeline tabs show one timeline at a time too.

So `state.sequences` is the list of tabs and `state.sequence` — the daemon's — is which of
them is being edited. Clicking one is the round trip the topbar picker already made, and
the strip is honest about the cost: switching recompiles. The picker stays, because it is
how a sequence that has no tab is found; opening from it adds one.

The last sequence tab cannot be closed. The daemon always has a sequence open, so a strip
with none would misrepresent what the preview is showing; closing the one being edited
falls back to a neighbour, which is another round trip.

**Render means the master, and says so** — adopted. `render` (and `sample_frames`) take a
sequence and default to the master on every surface; the editor's button sent no sequence
at all, so it rendered the master whatever you had open. That was right and unsaid: the
button's tooltip was empty, and with sequence tabs you can now spend an hour inside a
sub-sequence before pressing it.

So the button's tooltip names what it will render, and a second picker appears beside the
preset **only when the open sequence is not the master** — until then there is nothing to
choose and a dropdown saying so is noise. It offers "master" (the default, as in the
daemon) or "open"; the choice is one of those two words rather than a sequence id, so it
survives switching tabs and relabels itself. The daemon is unchanged: leaving `sequence`
out still means the master, so the client never has to know which entry that is.

A dedicated render view — queue, range, per-sequence outputs — is the obvious next step
and is not built.

**The workbench edits the entry, never a placement** — adopted. It creates no clip, moves
no playhead and reads none: the length under the stage and the frame beside it are view
state, not document values, and the entry model has no field for either (a clip is what
gives an overlay a length). `Place at playhead` is the one thing that writes, and it uses
that length so what you were looking at is what lands.

**Vars stay in the inspector** — adopted; a properties panel inside the workbench was
rejected. A bin entry has one editor for what it is, and duplicating the var controls
would mean keeping two generated forms in step for no new ability. Opening an entry
selects it, which is what puts its vars on the right.

**Previewing an unplaced entry is a route, not a synthetic clip** — adopted.
`/overlay-entry/{id}` renders the same contract as `/overlay-preview/{clip}` with the
length from the query and no clip id. The alternative — minting a hidden clip so the
existing route would work — would have put a placement in the document that the user never
asked for, and undo would have had to know it was not real.

`?width=`/`?height=` render it into another frame. The template contract *requires* a
template to look right at 1920×1080 and 1080×1920 alike, and before this the only way to
check was to flip the whole project. Clamped rather than validated, because nothing is
stored: a silly number costs one render.

**Playing an overlay here is `requestAnimationFrame`, not MLT** — adopted. The document is
already loaded and an overlay is a pure function of time, so playback is a seek per
animation frame and needs no engine — which also means it works on a machine where the
preview engine does not build. It loops, because deciding whether an animation is right
never happens on one viewing.

**The monitor you are not looking at stops playing** — adopted. Leaving the sequence tab
while the engine is streaming pauses it rather than decoding JPEGs into a hidden canvas.

**The timeline stays visible under the workbench** — adopted. The tabs are over the centre
only, as Kdenlive's monitor tabs are, so `Place at playhead` has somewhere visible to land
and the tracks do not disappear and reappear as you flip.

**An agent can look at an unplaced entry too** — adopted, and the reason it is not a
footnote: the editor gained a way to iterate on an overlay that the agent half of the
product could not see. `sample_frames` took a sequence and a time, so checking an animation
meant placing a clip, sampling, and removing it — an edit, an undo entry and a revision
bump for a *look*.

It now takes `overlay` (a bin id), with `duration` and `backdrop`. What that builds is a
throwaway project whose master is one overlay clip over a colour, compiled and sampled
through the ordinary path — a mechanism that wants generalising to every bin entry, which
is its own item under *Still open* — same bake, same compiler, same melt — so the frames are the
composite the render would produce rather than a second rendering path that could disagree
with the first. It is never stored and never validated: it is well formed by construction
and lives for one compile. The alternative, patching a hidden clip in and out around the
sample, would have put a placement in the document nobody asked for and made undo answer
for it.

The synthetic sequence's id carries a hash of the length and backdrop because it is part
of the frame cache's key: the same entry at the same frame over black and over white are
two pictures, and one must not be served for the other. `overlay` and `sequence` together
are refused rather than ranked — the times would mean different things — and so is an
entry that is not an overlay.

Still open here: the workbench shows the overlay as the template renders it, not as the
compiler will composite it — there is no clip, so there are no clip effects to approximate.
The exact answer is a sample, which is now available for an unplaced entry as well.
Template *markup* is still edited outside the editor; `Reload` is the loop, not an editor.

**Media opens in a viewer of its own** — adopted, Kdenlive's clip monitor. A picture, a
video or a sound in the bin could be seen only by placing it and scrubbing to the clip:
looking at a take cost an edit, the trap the workbench was made to get out of for
overlays. So a media entry opens in a tab as an overlay does, and the viewer keeps the
workbench's rules — no clip, no playhead, the time under the picture is view state, and
`Place at playhead` is the one write. The tab list became one list of open entries
(`state.entries`, overlays and media alike), which is the tab-strip half of the subject
work under *Still open* without its session-state half.

**The browser plays the file, not MLT** — adopted, and deliberately not the "one pipeline
for every bin entry" that *Still open* describes. That pipeline would give the viewer the
engine and frames exactly as the render composites them; it is also a reshaping of the
daemon's session state, and a viewer of an *unplaced source* has nothing to composite —
no clip, no effects, no neighbours. A `<video>` on `/api/bin/{id}/source` (Range requests
from `ServeFile`, so it seeks) needs no compile and no engine, and works where the engine
does not build. It is an optimisation of one subject kind, as the workbench's iframe is,
not a second rendering path: nothing shown there is a composite anyone could compare
with a render. The proxy is served when the entry has one, as the preview compile takes
it, since a proxy is usually made because the source is too heavy or too exotic to scrub.
Only a file named like media is served (`is_media_name`): an entry's path may be absolute
and an edit can set it, and probing such a path never handed its bytes back, so serving
whatever it names would have made "add an entry, then GET it" a way to read any file the
daemon's user can.

What it costs is Chromium's codec list: ProRes and friends do not play. The viewer says so
and shows the timeline's filmstrip rather than a black box, and says too that the
timeline, the preview and renders are MLT's and unaffected — the first thing someone
seeing that message would otherwise wonder. A colour-grading or keyed-effect editor on an
entry is still the use that would justify the engine path; it is not this one.

Still open here: marking an in and out in the viewer and placing that range (`Place at
playhead` places the whole file, as the inspector's `Add at playhead` does), and a
waveform under a video that has sound.

## The timeline clipboard

Copy, cut and paste for clips, the first of the quality-of-life gestures the editor was
missing. The interesting part is not the copy; it is where a paste *lands* — which has two
answers, one for a single clip and one for a group, and they are not the same answer.

**The clipboard is UI state, not document state** — adopted.
Everything else in the editor is a revision-checked patch against the daemon's document,
so a clipboard living in `store.ts` looks like the exception it is not: copying is not an
edit. "This clip is on my clipboard" is nothing another process needs to see, and putting
it in the document would spend a revision, an undo step and a line in every agent's view
of the project on an act that changed nothing. The paste is the edit, and it is one patch
like any other. The price is that the clipboard is per window and dies with it — already
true of the selection, the playhead and which tab is open.

**One clip needs a *where*, and clicking a track is it** — adopted.
The playhead answers *when*, and nothing answered *where*: the first sketch pasted back
onto the track the clip came from, which is no use for the thing actually wanted ("this
clip, but on Video 2"). So the timeline remembers the track last clicked — the head, an
empty lane, or a clip, all of which are ways of pointing at a track — and marks it in the
head. It is remembered by **id** rather than by index, because indices shift the moment a
track is added. A track of the wrong kind cannot take the clip, so a paste aimed at one
falls back to the first track of the right kind, which is the rule a drop from the bin
already follows; refusing would be correct and useless.

**An occupied slot pushes the clip forward; it does not refuse** — adopted.
A paste names a position, so the answer to "that one is taken" that keeps the gesture
usable is *the next position that is free*: the paste walks the target tracks' clips and
pushes its offset past whatever it lands in, looking again each time, because clearing one
clip can walk into the next. Two consequences worth
having: pasting twice in a row lays two clips end to end, and pasting onto the track a clip
was copied from never lands on top of what is already there. Kdenlive refuses instead, and
`place` (what a drop from the bin uses) sends the clip to the end of the track; neither
answers the question the gesture asked.

**The track travels with the clip — its kind, and its id** — adopted.
`trackFor` would answer "video" for a video file, but a video file can be sitting on an
audio track, and a paste of it belongs where it was copied from. So the clipboard holds the
*kind* of the track each copy came off, and compatibility is that kind rather than the bin
entry's. It holds the track's *id* as well, which is what lets a group of clips be put back
on their own tracks (below).

**What travels is the placement, and only the placement** — adopted, and it is the model's
own split. The pasted clip carries `in`, speed, volume, label and effects; it does not copy
the bin entry, because both clips play the same entry and that is what an entry is for.
A transition stays behind: it names two clips on one track, and a copy of one of them has
nothing to attach to. This is also what makes pasting into *another sequence* free — the
entry is already project-wide — so the only check a cross-sequence paste needs is the
recursion one `placeBinItem` already makes.

**A selection is a list of clips; a bin selection is one entry** — adopted.
`Selection` became `{ kind: "clip"; ids: string[] } | { kind: "bin"; id: string }`, which is
not symmetry for its own sake: copying, deleting and splitting are all things you want to
do to several clips at once, while every bin-entry action — rename, vars, delete — is
about *that* entry. The list is in click order, so its last member is "the clip" a
single-clip action means, and `store.selectedClip` still answers that; the panels that
edit one thing did not have to change. Ctrl/Cmd- or Shift-click builds the list, and a
plain click collapses it, which is also what makes a drag unambiguous.

**Several clips are a shape, not a position** — adopted.
A group paste keeps the spacing between the clips and the tracks they came off, so the
clicked track does not come into it: there is no one track a group belongs on, and the
answer for a single clip ("the one you clicked") does not generalise. Each source track is
matched by id in the sequence being pasted into, else by kind, and a track is added when
there is nothing left to match — two source tracks never collapse onto one, because that
is the one way the shape could be lost without anyone noticing. The whole group then takes
**one** offset, pushed forward until every clip in it fits; per-clip pushes would preserve
the position and destroy the shape, which is the wrong half to keep.

**What a multiple selection does *not* do** — the deliberate edges.
The inspector still edits the last clip clicked and says so, rather than showing fields
that look like they apply to all of them. And there is no marquee: a drag on an empty lane
scrubs, which is older and more useful than a rubber band. (A drag *did* move one clip
whatever was selected, until [Clip groups](#clip-groups) made the selection a block.)

**Deleting a clip takes its transitions with it** — adopted, and it was a latent bug.
A transition names two clips and the validator refuses one that names a clip that has
gone, so deleting an end of a dissolve was already rejected — a 422 toast and nothing
deleted. Multiple selection made it likely enough to fix: `deleteSelectedClips` drops
every transition naming a clip it removes, in the same patch, the way a clip dragged to
another track already did. Removals go highest index first, because removing a clip
renumbers the ones after it on its track.

**Buttons for copy, cut and paste in the transport strip** — tried, removed.
They were there to say the editor had a clipboard at all, which is a real problem for a
gesture with no menu bar of its own. But three buttons for the three key combinations
every editor already uses is a lot of strip to spend on being told, and the strip is a
*transport*. What survives is the part a person cannot work out by looking: how many clips
are selected, which the outlines make you count. The keys, the inspector's shortcut list
and the app's Project menu carry the actions.

**Ctrl+C/X/V are bound off the workbench only** — adopted.
The workbench edits a bin entry and has no track to paste onto, so a paste there would
edit a timeline nobody is looking at. The bindings sit in `shortcuts.ts` with the rest,
which is what keeps a text field's own copy and paste working (the handler ignores events
from fields), and the desktop app carries the same three actions in the Project menu with
**no** accelerator — the Edit menu's `cut`/`copy`/`paste` roles are text editing and stay
that way, for the reason recorded under *Desktop shell*.

## Track lanes: drawn by kind, stored by composite

**Overlays on top, then video, then audio at the bottom** — adopted.
The timeline used to draw the track array reversed, which put audio at the top of the
window for no better reason than that a new project appends it last. Tracks are now grouped
by kind for drawing — overlays, video, audio — and within a kind the later track is drawn
higher, because that is the one compositing over the other.

**The drawing is grouped; the document is not** — adopted, and it is the point.
Array order *is* the composite: a video track after an overlay track composites over it.
Reordering the document to match the screen would silently change every project it was
applied to, so nothing is reordered — `render` sorts a copy, each row still carries its
document index in `data-ti`, and every track edit (mute, hide, remove, a clip dragged onto
another track) is addressed by that index as before. `ui/test/timeline.test.mjs` pins both
halves at once: the screen says one order, the document still says the other.

## Moving the playhead

**The arrows are frames, Alt is cuts** — adopted.
A frame is the fine move and was already what an arrow did; the coarse move people
actually reach for is not "ten frames" but "the next place something changes", so Alt+←/→
walks the **cuts**: every clip start and end on the sequence on screen, whichever track it
is on, plus 0. Shift keeps the second it always was. Nothing that way means staying put,
rather than sliding to an end that is not there, and the search ignores anything within
half a frame of where the playhead already is — `seek` rounds to the frame grid, so an
edge closer than that would round straight back and look like a key that did nothing.

**Every seek takes the key away from the browser** — adopted, after it looked like a bug in
the timeline. The arrows had no `preventDefault`, so the browser also scrolled — and what
it scrolls is the nearest scrollable box around whatever has focus, which after clicking a
track's mute button is the timeline. Pressing an arrow appeared to make the whole timeline
run sideways. Two halves to the fix: the seeks are all `preventDefault` now, and the
"a field owns its keys" guard stopped counting **buttons** as fields for every key — a
button owns Space and Enter, which press it, and nothing else. Before that, the last thing
you clicked could swallow the arrows entirely.

## Clip groups

A subtitle belongs over the audio it transcribes, and two clips that overlap do so on
purpose. Both are relations the timeline had no way to say, so moving one half of a pair
was a silent way to break it.

**A group is a field on the clip, not a list on the sequence** — adopted.
`clip.group` is an id; the members are whichever clips carry it. The alternative — a
`groups: [[id, id], …]` beside `tracks` — makes the set explicit and then needs every
member validated to exist and rewritten on every delete, which is exactly the upkeep
`transitions` already costs (see `deleteSelectedClips`). The field goes with the clip, so
deleting one leaves nothing dangling and splitting one gives both halves the group. It is
the same shape as a clip naming its bin entry rather than the entry listing its clips.

**A group is an editing relation; the compiler never reads it** — adopted, and it is what
keeps the feature cheap. A grouped timeline and the same timeline ungrouped produce
byte-identical MLT, so `compile.rs` needed no change and the golden file did not move. The
model's whole side of this is one optional string and two validation rules.

**A group lives on one timeline** — adopted, and the validator says so.
A block that spans two sequences could never move as one, so the same id on two of them is
refused rather than silently half-ignored by a UI that looks in the sequence it has open.

**Selecting a member selects the group, in the store** — adopted.
`selectClips` expands, so no gesture can forget: a click, a Ctrl-click, a paste and an
agent edit all get the same answer. The group joins *in front of* the ids asked for, which
keeps "the last one clicked" last — the inspector still edits the clip you pointed at, and
says so when several are selected.

**A drag moves a block, and two things make one** — the selection when the dragged clip is
part of a multi-selection, else the dragged clip's group, else just it. Groups came first
and a selection borrowed the same machinery a day later, once it was obvious that
Ctrl-clicking three clips and dragging one of them moving only that one was not a rule
anyone would defend. Multi-select had been wired for copy, cut, delete and split since it
landed, and never for the drag.

The two differ in exactly one way, which is the reason to have both: a group is in the
document and outlives everything, a selection lasts until you click elsewhere. So
**pressing a clip that is already one of several selected keeps the selection** rather than
collapsing to the clip pressed — otherwise the press that begins the drag would destroy the
thing being dragged. A press that turns out to be a click, not a drag, collapses on release
instead, or there would be no way back to a single clip except by clicking empty space
first.

Three rules follow from the block being real. It travels **one delta**, so the shape
survives; it stops when its **earliest** member reaches 0, not when the dragged one does,
or the daemon would refuse the whole patch for a negative start; and it never snaps to its
own members, or it would stick to itself. It is **one patch** — half a group having moved
is not a state anyone asked for.

**Tracks are an offset, not a destination** — adopted, after the first cut of this said a
block simply could not change track. The reasoning there was that a block spans the tracks
its clips are on, so there is no one track to drop it onto; that much is true, and it was
the wrong conclusion. "Which track does this land on" has no answer for two clips, but
"how many tracks has it come" has exactly one. So the row under the pointer says how far
the **pressed** clip has travelled, and every member travels that far — which is the same
rule time already followed, one row up. A block of one is a clip, so picking a track for a
single clip is that rule too, and there is no longer a special case for it.

The offset is taken only when **every member lands on a track of its own kind**, so a
block cannot come apart on the way, and an overlay clip cannot arrive on a video track for
the daemon to refuse. A block that straddles kinds (a subtitle over its audio) therefore
stays put unless the tracks happen to line up — which is the honest answer rather than a
half-move. Off the tracks entirely, over the ruler or past the edge, the drag keeps the
offset it had rather than springing back.

A move across tracks rewrites each affected track's `clips` **whole** instead of removing
and adding one clip at a time: a remove renumbers the clips after it, and two members of a
block can trade tracks, so a sequence of removes and adds would depend on its own order to
come out right. It is built from where the drag found the clips, so a document that moved
under it is a drag to abandon rather than one to guess at.

**Trimming stays a clip's own** — adopted. "Move by block" is what was asked for and what
is coherent; a group is not a claim that its clips are the same length, and resizing four
clips from one handle is a different gesture with a different name.

**A pasted copy gets a new group** — adopted, and it is the one place the id has to be
re-minted. Keeping the old one would put the copy in the original's group, and the two
would move together forever. A group only one of whose clips was copied arrives loose,
because a group of one is not a group.

**Ctrl+G and Ctrl+Shift+G**, the pair every editor and drawing program uses, off the
workbench like the clipboard. Grouped clips carry a chain before the name and a brighter
edge — not the selection's outline, which is what you have hold of rather than what these
clips *are*.

## The shortcut list

**The list is the bindings** — adopted, and it is the whole point.
`shortcuts.ts` already held every key in one table; a binding now carries how it is written
and what it does, and the list (`?`, or the button in the top bar) is built from that table.
A hand-written list beside it would be a second copy of the same facts and would disagree
within a week — which is exactly what the inspector's help paragraphs had become, so they
are gone and point at this instead. A binding that is the mirror of the one above it — `→`
of `←` — carries no text and is not listed twice.

**Gestures are in the list too, and written as sentences** — adopted.
Half of what this editor can do is done with the pointer, so a list of keys alone would be
a lie by omission; they are the one part that cannot be derived, since a pointer handler is
not a table. They render as the phrases they are rather than as key caps: "Drag a clip" is
three words, not three keys to press, and the first draft drew it as `Drag` `a` `clip`.

## The inspector's property fields

The effects panel was a column of `<input type="number">`: correct, and nothing you would
want to *use*. Godot's inspector is the reference — not for looks, but because a parameter
you can drag is a parameter you explore rather than guess at.

**A number is a slider you can type in** — adopted.
Press and drag sideways to change it, click without moving to put a caret in it. Shift is
fine (a tenth of a step), Alt is coarse (ten), and the arrow keys step it while it has
focus. The dead zone before a press counts as a drag is taken *off* the travel rather than
added to it, or the value jumps three steps the moment the drag is recognised — thirty
with Alt. A coarse drag snaps to the grid it is dragging on, which is what makes Alt the
way back to round numbers.

**A drag commits once, on release** — adopted, and it is the only honest option here.
Every value in this panel is a revision-checked patch to the daemon: committing per
pointermove would be a round trip per pixel and an undo history made of them. So the field
shows the number moving and sends one edit when the pointer comes up — the same bargain
`ui/src/panels/timeline.ts` already makes for dragging a clip, and the reason both of them
keep a local "what it reads now" separate from "what the document says".

**A vector is one row wearing its axis colours** — adopted.
X red, Y green, Z blue, W amber, as a chip at the left of each field; a pair that is not
spatial takes its own letters instead (a fade's In/Out). Reading `x` off a row of identical
boxes is exactly the thing the colours remove. Past two fields the row takes the width
under its label: four boxes beside a label in a 300px panel leave about twenty pixels of
number each, which is how `0.05` came to read as `0` — found by screenshotting the panel
rather than by reasoning about it.

**The shapes live in `props.ts`; which shape a thing is lives with the thing** — adopted.
`numberField`, `vectorField` and `sliderField` know nothing about effects. The effects
table in the inspector says that a transform is a position vector, a scale, a rotation, an
opacity slider and its keyframes; a template var's `spec.type` says the same for a var; a
clip's own start, end, speed and volume say it inline. One control per shape, so `x` is
dragged the same way wherever you meet it, and a new effect kind is still one row in one
table.

**The bounds in that table are the model's** — adopted, after the first draft shipped a
field that could compose a refused patch. `scale` may not be 0 (the validator says `> 0`),
so the field stops one step above it; `opacity` and a crop's edges are 0..1 there and
0..1 here. Where the useful range and the legal one differ — a contrast, a gamma, a clip's
gain — the slider covers the useful one and the field is `soft`: it will take a typed value
past either end, because clamping to a range the model does not have would be the panel
lying about the document. The rules a field cannot express (a crop's left + right < 1, a
speed's ±[0.01, 20] with a hole in the middle) stay the daemon's to refuse.

**An effect folds away, and open is the default** — adopted.
A clip carrying a transform, a crop, a colour and a blur is taller than the panel, and the
two controls that are not an effect — `+ add effect…` and the preset picker — are the ones
that fall off the bottom. So the head is a disclosure: it reads as the heading it replaced
rather than as a button, and the chevron turns to point at what it opens. *Closed* is what
is stored (`closedEffects`, by `clip/effect`, the key the curve view already uses), so a
new effect and a newly selected clip both open — a panel that says what it has beats one
that makes you open three boxes to find out. Like the curve, the fold is view state: it
survives the rebuild every edit causes, it costs no revision, and nothing saves it to the
document, because what you are looking at is not part of the video.

Two things follow from folding rather than from the fold. A closed effect **follows
nothing** — its keyed fields are not on screen, and the playhead ticks 25 times a second,
so the panel's per-field followers are collected per effect behind one check and the
fields catch up on the way open. And a closed effect **says that it is keyframed**, with a
◆ in its head: the strip that would otherwise tell you is the first thing the fold hides.

## Keyframes you can point at

Keyframes were a `<textarea>` of JSON, which is not an editor, it is a hole in one. The
model needed nothing: times in clip-local seconds, linear between them, already shared by
the compiler and the live preview. What was missing was the pointing.

**The playhead is the clock, and the fields are the editor** — adopted, from Kdenlive.
A keyed field shows what its value *is at the playhead*, and writing it writes the key
under the playhead — making one there when there is none. There is no "which keyframe am I
editing" to hold in your head, because the answer is always "the one you are looking at",
and the drag-to-scrub fields from the previous change work on animation unmodified.

**Animation is opt-in, per effect** — adopted, from Godot's key button, and it is what the
model's own agreed direction already says ("a parameter stays a plain number field until
asked to animate"). An effect with no keys shows an outlined diamond in its head (once a
**◆ Animate** button on a row of its own; see *Effects: offered where they act, static until
keyed*); pressing it writes one key holding what the effect already does, so turning
animation on changes nothing. The filled diamond turns it off by writing the values at the
playhead back into the static fields — anything
else snaps the picture back to whatever the statics were before the first key, which is
never what was meant.

**A key is a full sample** — forced by the model, and worth writing down because it looks
like a limitation. A keyframe that omits a field does not mean "leave that field alone", it
means "use the effect's static value" (`k.x.unwrap_or(*x)` in the compiler, the same
fallback in `transformAt`). So inserting a key writes *every* animated field at that
moment, which is exactly what makes inserting one a no-op until you move something. Real
per-property tracks would be a different model, and MLT packs x, y, scale and opacity into
one `rect` property anyway, so they would have to be resampled into full keys to be
emitted. Not worth it.

**The panel gets a strip; the clip gets dots** — adopted, and this is the answer to "does
this belong in a separate panel". Godot keeps properties in the inspector and puts keys in
a separate bottom **Animation** panel, with its own timeline and its own playhead; Kdenlive
keeps them together in the effect stack, on a ruler the width of the clip. kuma has no room
for Godot's split — the bottom of the window is already a timeline, with the same clock and
the same clip — so the keys live in two places by *role*: a compact strip in the panel,
where the values are and where editing happens, and read-only diamonds along the bottom of
the clip in the timeline, where time is and where you scrub past them. One place to edit,
one glance to see. A curve editor, keys draggable in the timeline itself, and per-key
easing are all deliberately not here yet.

**Per-key easing, and the upgrade path that came with it** — adopted, format version 2.
A key now carries `ease`: `linear`, `hold` or `smooth`, mapping onto MLT's three animation
operators (`=`, `|=`, `~=`). The rule is MLT's, and it is the part worth remembering: the
key that **opens** a segment decides that segment's shape, so the last key's ease never
means anything. The UI reads it the same way, Catmull-Rom and all, so the live overlay
preview curves the way the render will; `shiftEffect`/`trimEffect` carry the segment's ease
onto the key a split inserts, and a key added inside a hold inherits the hold — otherwise
"adding a key changes nothing" would be a lie exactly where it matters most.

`linear` is the default and is not serialized, so a project that does not ease is
byte-identical to the version 1 file it was. The version still went to 2, because an older
kuma reading `"ease": "hold"` would say "unknown field" rather than "unsupported version",
and that is what the field is for. Which brought back the thing **No upgrade path; the
format stays version 1** (above) deleted: `kuma_core::parse_project`, one step per bump,
applied to the JSON before it is deserialized. That entry's reasoning was that nothing was
using kuma yet; projects exist now, and breaking them to add a defaulted field would be
absurd. The step itself is four lines — 1 → 2 is a stamp, since a version 1 keyframe always
did what `linear` means — and the golden test now reads its version 1 fixture through it,
so "the upgrade changes nothing about what is rendered" is checked rather than asserted.

*Not verified by rendering here*: this machine has no melt, so the `~=` on `qtblend`'s
`rect` is pinned by a compiler test on the string and by Kdenlive driving the same filter
with the same operator — not by frames. The check to run where melt exists is the one the
blur ramp got: render a smooth scale ramp over sixty frames and look at them.

**Every keyframed effect uses one `Keyframe` type; crop, blur and colour take it too** —
adopted, format version 3, superseding the shape agreed under *Still open* below.
That entry agreed a parameter should be "a number or a list of keyed values"
(`radius: [ { "t": 0, "v": 0 } ]`), one track per parameter. Building the transform's
editor first (A and B above) turned up the two things that decide against it:

- **MLT packs parameters.** A transform's x, y, scale and opacity are one `rect`
  property, and so are a crop's four edges. Independent per-parameter tracks would have to
  be resampled into full keys at the union of their times before either could be emitted —
  machinery that exists only to undo a shape the model chose.
- **The two keyframe shapes that already existed were the same shape.** A transform's
  `{ t, x?, scale?, … }` and a volume's `{ t, gain }` are both "a time, plus whichever of
  the effect's parameters this key sets". Name that and there is nothing left to design.

So `Keyframe { t, ease, values }`, with the values `#[serde(flatten)]`ed under the
parameter's own names, replaces both, reads every existing document unchanged, and is what
crop, blur and colour now carry as an optional, unwritten-when-empty `keyframes`. The
goals the earlier entry set are all met by it — one type, one validator path, a bare
number keeps meaning what it means, seconds and numbers only, not exposed until asked — and
one is met better: a key that leaves a parameter out means the effect's static value, so a
hand-written key can set one thing, while a key the editor writes carries every animatable
parameter of its kind (`Effect::animatable`, mirrored by `ANIMATABLE` in the UI), which is
what keeps "adding a key changes nothing" true for every kind at once.

The parameters are a keyframe's unknown fields, so the type cannot `deny_unknown_fields`;
the validator checks the names instead and, unlike serde, says which ones the kind has.
It also holds a key to the same bounds as the static value — on what the key *means*, with
the statics filling in what it leaves out — so a keyframe cannot smuggle in a crop that
leaves nothing visible. The compiler writes every animated property through one `anim`
helper; the golden file is unchanged; a compiler test pins the crop, blur and colour
strings. The UI's `paramAt` is the one place a parameter is read at a time, and the live
preview, the inspector and a split all ask it. Volume keeps its `min: 1` and gains a
meaning for a key without `gain`: 1, the clip as recorded.

Not rendered here, as with B: `avfilter.eq` and `qtcrop` taking animation strings is
pinned by the compiler test and by the record's own earlier note (blur's `sigma` ramp
was rendered and looked at; colour "should be checked rather than assumed"). Still should.

**The rest of the keyframe editor: keys dragged on the clip, record mode, a curve view** —
adopted, and each stopped where the model stops.

*Keys on the clip take the pointer now.* The dots the timeline draws along a clip were
read-only first, to keep one place to edit; that lasted until the first time someone
reached for one. They drag in time and click to seek, through the same `Animation` the
panel uses (`animationOf` builds it for both), so a key moved on the clip and a key moved
in the strip go through one set of rules. Values stay the panel's — the clip has no room
to say what a key is worth, and the strip and the graph do.

*Auto-key is Godot's record button, and it lives in the transport strip.* While it is on,
a change to any animatable value writes a key at the playhead, starting the animation if
the effect had none; the statics are left alone. It is in the strip rather than the
inspector because it is about every edit that follows, not about one panel, and it is read
at the moment of the write rather than when the row is built, so switching it needs no
re-render. The button goes red and so does the top edge of the inspector: the whole page
should say it is recording, not one control.

*Superseded in part:* the button left the strip in the timeline usability pass (below) and
auto-key is on `R` until it has a better home — see *Still open*.

*The curve view is a graph you can drag points on, not a curve editor.* It draws one
parameter over the clip with the same sampler the preview and the compiler agree on, so
what it shows is the shape the render will have — a hold's step, a Catmull-Rom's overshoot
— and its points move in two axes at once, one edit. What it does *not* offer is bezier
handles, because the model has three eases and MLT's animation strings have no bezier;
drawing one would be drawing a promise the render cannot keep. It is off until asked, per
effect, and remembers being open across the re-render every edit causes, so the panel
grows a graph only where someone put one.

It earned its keep twice on screenshots. Once for a pixel: the playhead in the strip sat
a pixel to the right of the key it was on, and the curve and the timeline were out too, by
different amounts and each for its own accidental reason — a 2px line drawn *from* a
position rather than across it, a 9px diamond given an 5px offset, a key lane whose origin
was inside the clip's 1px border. One rule now, stated in `style.css` where the first
marker is defined: **a marker at a moment is centred on it**. A test asserts the three
surfaces agree to the pixel for one instant, because this is the kind of wrong that is
seen long before it can be named.

And once for the sampler: a key sat a sample to the left of the curve's
corner, and the reason was the sampler, not the drawing. At exactly a key's time
`sampleTrack` stayed in the segment that *ends* there rather than the one the key opens —
invisible with linear keys, since both segments meet at the same value, and wrong after a
hold, where the field, the preview and the curve all read the held value at the instant
the key should have taken over. A `>` that should have been `>=`; now pinned by a test at
that instant, and the curve samples at every key time as well as on its grid.

**The panel does not re-render as the playhead moves** — adopted, and it took a bug to get
right. A keyed field follows the playhead through one `store.select` per effect that sets
values in place; rebuilding the inspector 25 times a second is exactly what that helper
exists to prevent. But *whether the playhead is inside the clip* is a different question —
outside it there is no "now" to write to, so the fields are read-only — and that is in the
panel's subscription as a flag. Without it, selecting a clip while the playhead was
elsewhere left the fields frozen after scrubbing into it.

## Icons

**Shapes, not characters** — adopted, after `⏮` gave the game away.
The transport's buttons were glyphs, and one of them never matched the others: U+23EE has
*emoji* presentation, so the browser reached past the UI font for the colour emoji one and
drew a bigger, differently weighted picture beside a monochrome triangle — and drew a
different one on each machine. CSS cannot reach that, because which font rendered a
character is not the page's to choose. `ui/src/icons.ts` holds the three the editor uses
as SVG shapes in `currentColor`, built as nodes rather than markup (`dom.ts` uses no
`innerHTML`, and static icon data is not a reason to start).

**An icon pack, not yet** — deferred, deliberately.
Lucide, Feather, Phosphor and Tabler are all plain SVG and all usable without a framework,
which is the question worth recording: nothing about this editor's no-framework UI rules
one out. Three icons do not pay for a dependency and a build step that has none, and every
caller goes through `icon(name)`, so the day this wants a dozen the pack goes in behind
that function and no panel changes.

## Themes

**A theme is the editor's chrome, in this browser's storage** — built, with one alternative
theme to prove the mechanism is a mechanism.

The palette was 20 tokens in one `:root` block and every other colour was a literal spread
through `style.css`, so "another theme" meant a second stylesheet or a sweep. It is now one
block of tokens per theme in `ui/src/themes.css`, selected by a `data-theme` on the root;
`style.css` names tokens and nothing else. Switching is one attribute write — no reload, no
second sheet, no rebuild — and `ui/src/theme.ts` holds the list the picker shows, the top
bar's button and the shell's *View → Theme…*, which are the same command.

**Which theme is not a project value.** It goes in `localStorage` beside the transcribe
language, never into the document: two people opening one file may want different answers,
and an editor's appearance is not an edit. Putting it in the project would also make
choosing a theme a revision-checked, undoable patch that saves the file and hands an agent
a `409` — the same argument that keeps the open sequence out of the document.

The cost is that storage is per origin and a daemon's origin is its port: a project opened
on 7456 starts at the default while the one on 7455 is themed. The transcribe language has
always had this, and the fix — if it becomes annoying — is the desktop shell carrying the
choice across its windows through the bridge, not a value in the project file.

**A theme is not a design system, and the distinction is the whole point.** A design system
is a document copied into the project and applied by editing a template or an entry's vars;
it is about the *video*. A theme is about the *window*, and it stops at the editor's chrome
— it reaches no template, no bake and no render, so the video looks identical whichever one
is on. The section above records why a project-level theme injected into overlays was turned
down; this is not that returning by another door.

**Tokyo Night, and what a second theme is for.** The default is unchanged, and proven so: a
screenshot of the editor before and after the token sweep differs in zero pixels below the
top bar, where the only difference is the new button. The second is retro neon on deep
indigo — hot pink playhead, violet overlay clips, teal audio — and it earns its place by
being far enough from the default to catch anything the sweep missed. It also carries the
one token that is not a colour, `--glow`, which is `none` in the default and a soft neon on
the playhead and the Render button in Tokyo Night: the two things you look *for* rather than
at. A theme that could only change hues would be a palette, not a theme; one that can change
anything is a second stylesheet by instalments.

**What holds the two halves together** is `ui/test/theme.test.mjs`, which reads the CSS and
the TypeScript as text and needs no browser, daemon or build — so unlike its neighbours in
`ui/test/`, it never skips. It fails if a palette has no entry in `THEMES` (a theme nobody
can choose) or an entry has no palette (a picker that appears to do nothing), if a theme
leaves a token out — the silent one, where that theme quietly keeps one of the default's
colours — if a colour literal comes back into `style.css`, or if any palette sets
`color-scheme`, which is the one property that would take the overlay-compositing bug out
of retirement.

## Overlay authoring: checked, scaffolded, and shown moving

Three changes made after reading through [OpenDesign](https://github.com/nexu-io/open-design),
whose four-axis split — functional skills, rendering templates, brand `DESIGN.md`
packages, and universal `craft/` rules injected into the prompt — is the same problem kuma
has with one asset kind instead of four.

**The contract is enforced, not just written** — adopted. `library/overlays/CLAUDE.md`
described rules nothing checked, and every one of them fails far from its cause: no
`data-no-timeline` waits 45 s for a timeline that never registers, `Date.now()` renders a
wrong frame with no error, an undeclared var arrives as `undefined`. `Baker::lint` reads
the staged document — the same staging the bake uses, extracted so the two cannot drift —
and adds hyperframes' own linter, which was installed all along and never called.

Two of its findings are suppressed rather than shown: it looks for a literal
`window.__timelines` assignment, which kuma templates reach through `timeline()` in
`_vendor/kuma.js` (every shipped template tripped it), and it reports `Math.random()` a
second time in its own words. A report full of false positives is a report nobody reads.
Comments are stripped before the behaviour rules run, because the scaffold *warns* about
`Date.now()` in one and failed its own check.

**A scaffold, not a blank file** — adopted, straight from OpenDesign's "use the
deterministic scaffold and edit only what the prompt changes". `kuma new-template` writes
a skeleton that passes the check; a test pins that, so the example an agent copies cannot
drift from the contract it illustrates.

**A preview that moves** — adopted. Every overlay is an animation and both places that
showed one picked a single frame about a second in, which is the settled pose: the least
informative moment. The `thumbs` job now also writes an animated WebP with alpha, and
`preview.webp` joins `thumb.png` as a file that is neither staged nor hashed — without
that, generating a preview would change the template's content hash and invalidate every
bake of it.

**Motion discipline in the contract** — adopted, as documentation. OpenDesign's
`craft/animation-discipline.md` and its `review-animations` skill are written for
interfaces: interruptibility, hover frequency, GPU-only properties, reduced-motion. Almost
none of that survives the move to baked video, where nobody hovers, nothing can be
interrupted and every frame is rendered offline. What does survive — animate arrival,
departure and change; out-curves for entrances; never scale from zero — is now in
`library/overlays/CLAUDE.md` with numbers, beside the thing that has no UI equivalent at
all: how long a line must stay on screen to be read.

**`cjk_lang` reads the language of the element the text lands in** — adopted. Chromium picks
glyph forms and fallback by the nearest `lang` (checked: `lang="ja"` on a span under `lang="fr"`
draws 直/骨 in Japanese forms), so reading only `<html lang>` flagged `<span lang="ja">秋葉原</span>`
in a French page and pushed the whole page to `ja`. Where var text lands is read off the
overlay's scripts (`lint/landing.rs`): through the contract's setter, `text("id", vars.x)`, into
`#id` under its nearest markup `lang`; any other write is judged by the page's `lang`, so the
check errs towards warning. A first cut also followed DOM writes by id, templates with their own
`lang` and `lang`s set by scripts — about 400 lines for patterns no blueprint, starter or a
user's library of 34, wrote, and it still missed the one that did (text through a local); cut.
Rejected: a declarative binding attribute, a new contract for one check; a check in the browser
(exact, but a browser launch per entry on every validate and render).

## Design systems

**A design system is a document copied into the project** — adopted, and deliberately not
a project field or a runtime cascade.

OpenDesign ships 154 brand packages, each a `DESIGN.md` plus a compiled `tokens.css`, and
its agents paste the `:root` block into the artifact they generate; there is no global
stylesheet at runtime. kuma takes the same shape at 1/77th the scale: `kuma design-system
<id>` copies one into `<project>/design-system/`, an agent reads it there, and applying it
is an ordinary edit to a template or to an entry's vars.

The alternative — a `theme` on the project, injected into every overlay document beside
the per-entry `--var-…` — was considered and turned down. It would re-style finished
videos the moment the theme changed, which is the same objection already recorded against
shared overlay configurations under *Still open*: vars are project-owned editing
decisions, and they must stay a revision-checked, undoable patch rather than a value that
arrives from elsewhere. Injection also hides where a colour came from, and a template that
only looks right inside kuma has stopped being a plain HTML file.

What this costs: changing the system does not propagate, so a video already made keeps
what it had. That is the intended trade, not an oversight.

**No starter set ships** — decided after writing one. Two were written (`studio`, dark and
accent-led; `broadcast`, light and editorial) and removed before merge: the mechanism is
what the change is for, and an opinionated pair of design systems is *content*, which
wants its own review rather than riding in on a mechanism change. What stays is the way in
and the guide — `library/design-systems/CLAUDE.md` says what belongs in one, and it is
video-specific where a web design system would not be: lengths in kuma's `--u` so they
survive both orientations, safe margins, when a scrim is required, and how long a line
must stay on screen to be read.

**A starter set is owed before any public release.** A feature whose first run lists
nothing teaches nobody what it is for: the guide describes a shape, and a shape is not an
example. At least two, far enough apart to show that the system is a choice rather than a
default — the removed pair is a reasonable starting point, in a change that is about them
and nothing else.

## Thumbnails

**A thumbnail belongs to the configured entry** — adopted.
Previously the thumbnail belonged to the template, so every location tag in the browser
showed the same picture of the manifest defaults. Entries now render with their own vars
and are served from `/api/bin/{id}/thumb.png`; the `thumbs` job does templates and
entries in one pass.

## Validation

**Overlay vars are checked once per entry, not once per clip** — adopted.
Less work and a clearer error path: a bad var is reported at `/bin/<id>/source/vars`
rather than repeated for every placement.

**Bin ids are validated like clip and track ids** — adopted.
They appear in URLs and are used to name cached thumbnails, so they take the same
`[A-Za-z_][A-Za-z0-9_-]*` rule.

## Plugins and generated content

**Plugins call generic endpoints; kuma gains no plugin API** — adopted as direction; no
code was added for it. Two seams already exist. Anything that terminates in a file goes
through the bin: write it into the project directory, call `add_media`, place it with
`apply_edits`. Anything that terminates in a filter goes through the `mlt` effect, which
takes any MLT service by name with raw properties. The MCP server is already a client of
exactly this shape, which is the evidence the seams work.

**An upload endpoint** — rejected.
Proposed so a browser plugin could hand kuma bytes. Turned down because a desktop plugin
has filesystem access and the filesystem is already kuma's interchange layer: media,
templates, libraries and presets are all directories. A blob path would add a second
answer to "where is my image" and break the round trip through other tools, where editing
a generated PNG in an image editor is picked up by the next render with no export step.

**A free-form attribute map on bin entries** — rejected.
Proposed so a generation plugin could record the prompt behind an image, since entries
deny unknown fields and unknown keys inside probed metadata are dropped on the next save.
Turned down because kuma neither produces nor consumes that data, and a field nothing
validates becomes a dumping ground. A plugin that wants provenance can put it in the file
it writes, as a PNG text chunk, the way ComfyUI and AUTOMATIC1111's web UI do; that
survives copying and keeps kuma out of it, at the cost of image editors sometimes
stripping unknown chunks. **Nothing here is implemented**: kuma does not read or write
image metadata, and this entry exists only so the attribute map is not proposed again.

## Stale probed metadata

**Periodic re-probe** — rejected.
Probed metadata lives inside the project document, so refreshing it is a patch: it bumps
the revision, rewrites the file and broadcasts to clients. A timer doing that produces
revisions nobody asked for, lands them in the undo stack, and causes spurious conflicts
when an agent's `base_revision` goes stale while it is thinking. That is the exact failure
the revision counter exists to prevent, fired by noise.

**Cheap drift detection, explicit correction** — deferred.
The direction taken from Kdenlive, which stores `kdenlive:file_size` and
`kdenlive:file_hash` per clip, raises a Clip Problems dialog for missing files on open,
and otherwise makes you pick Reload Clip by hand. Detection can be frequent because a
stat costs no subprocess; correction stays a user action that writes one revision.

**Moving metadata out of the document into a cache** — deferred.
The structural fix, since probed metadata is derived data sitting in the source of truth.
Keyed by path, size and mtime the way the bake cache already works, staleness becomes
impossible and the revision is never touched. Held back until flag-and-reload proves
annoying, because the validator and the agent both read metadata today.


## Files dropped from the desktop

**Anywhere in the window, into the bin** — or into the folder row it lands on, in one edit
(`add_media` takes a `parent`). A drop on the bin panel alone was hard to find, so the bin
is framed as soon as a file is over the window. Placing it where it was dropped is to do.
Only the shell can: the daemon adds by path, and only `webUtils.getPathForFile` knows it.

**GNOME on Wayland loses about two drags in three from Nautilus.** They carry no types
and no files, the drop included; native Wayland (`ELECTRON_OZONE_PLATFORM_HINT=wayland`)
and waiting longer do not help. It is a known Chromium-on-Wayland bug. So a drag with no
types is accepted, and the frame stays grey until one says it carries files — a drag that
will fail shows before the drop. Pasting files copied in the file manager would avoid drag
and drop; it was left for now, since Ctrl+V pastes clips.

## Regression tests for the things that are not Rust

**Built.** The suite covered the model, the compiler and the daemon well, and covered
nothing that only goes wrong in a browser or in the shell. Three bugs reached the user in
one sitting, all of them in that gap, none of them the kind a Rust test would have seen —
and each is now pinned by one of the tiers below:

- **Overlay transparency.** A `color-scheme: dark` on the editor's root stopped Chromium
  compositing the overlay iframes: a template declares no colour scheme, so it is a
  light-scheme document, and a light document is not allowed to show through a dark-scheme
  embedder. The preview painted the template's white canvas where the video should be,
  while the render stayed correct — the preview/render gap the live-DOM preview exists to
  close. Nothing failed; it just looked wrong.
- **Stale assets served from cache.** `ServeDir` sent no `Cache-Control` and no `ETag`, so
  a browser invented a freshness lifetime and kept running a bundle from weeks earlier
  after everything on disk had been rebuilt.
- **The shell's own logic** — daemon lifecycle, attach-versus-spawn, stale-binary and
  stale-`ui/dist` detection, the library fallback. All verified during development with
  throwaway Node scripts that were never committed, which is the same as not being tested.

Three tiers, cheapest first. **All three are built.**

1. **Response headers, in Rust — done** (`crates/kuma-daemon/tests/http.rs`). That
   everything the daemon serves carries `Cache-Control`, and that a handler asking for
   `no-store` keeps it, against a daemon on a loopback port with a stand-in `ui/dist` and
   a one-template library, so it needs nothing built and nothing installed. The request is
   hand-rolled rather than adding a client crate for a test. Confirmed to fail with the
   header removed. The cache bug was the most expensive of the three to find and is the
   cheapest to catch.
2. **The shell, in `app/` — done** (`app/test/`, `node --test`, no new dependency and no
   Electron: those modules avoid importing it precisely so they can be driven directly).
   18 cases over the library fallback's precedence, the staleness checks, and what happens
   when `kuma init` writes something unreadable — including that the folder is rolled back
   so the name is free to retry, which is the bug as it was reported. A shell script
   stands in for a stale `kuma`, so no Rust build is involved.
3. **The browser — done** (`ui/test/`, over a shared `harness.mjs`: finding the browser
   and the binary, a daemon on a loopback port, and a CDP driver over Node's own
   WebSocket, which needs no automation library). Two suites.

   **The tab strip** (`ui/test/tabs.test.mjs`) drives the tabs and asserts against
   `/api/sequence`, because which sequence the daemon has open is the state a sequence tab
   switches, and a strip that disagrees with it shows a timeline nobody is editing. It
   exists because a × inside a tab, whose click also reached the tab, closed and
   immediately reopened it — which the screenshot-only harness could never have caught,
   since it cannot click.

   **The composite** (`ui/test/composite.test.mjs`). A fixture
   project with a half-red, half-transparent overlay, the editor screenshotted by the
   browser the baker already uses, and two assertions: the red reaches the page, and
   nothing on it is white. Reintroducing the dark root turns the second into 106,323
   near-white pixels against a threshold of 2,000, so it catches the bug with fifty times
   the margin it needs.

   Both assertions are **position-independent on purpose**. Where the stage sits depends
   on the window, the letterboxing and the panel widths, and a test that had to know would
   break on every layout change without ever finding a compositing fault. Counting colours
   over the whole page does not care. The pair matters too: "nothing is white" alone would
   also pass on a page where the overlay never loaded.

   Pixels are read by a ~60-line PNG decoder (`ui/test/png.mjs`) over Node's `zlib`, which
   is cheaper than depending on an image library or on ImageMagick being installed. It
   skips when the browser or `ui/dist` is missing, the way the render tests skip without
   melt.

The pixel assertions stay coarse on purpose — "this region is not white", "this region is
the colour of the clip under it" — because the point is compositing, not appearance. A
screenshot-diff suite over the whole editor would fail on every font and theme change and
be turned off within a month.

Worth saying plainly: tier 3 is the one that matters and the one most likely to be
skipped, because the bug it catches is invisible rather than loud. The preview looking
right *is* the product.

## Effects: offered where they act, static until keyed

Three entries from *Still open* (offering a clip only the effects that can act on it, what
`fade` does to sound, and every effect animatable the same way) were done together, with
the blur defect, because they are one question: what an effect is to the clip it sits on.

**What a clip carries is a capability, decided in kuma-core** — adopted.
`Project::clip_streams(track, clip)` says whether a clip can show and whether it can sound;
`Effect::acts_on` is `streams().meets(…)` against that. Picture is the track's to allow (an
audio track draws none) and the source's to have (an audio file has none); sound is the
source's alone — a file by the probe's `has_audio`, "yes" for a file not yet probed (the
daemon's rule when it transcribes), a sequence when anything in it sounds, and never a
colour, a still or an overlay. It deliberately ignores mutes: muting a clip must not make its
volume effect invalid, nor take the Muted box away. The editor mirrors it in `types.ts`
(`clipStreams`, `actsOn`, a `Record` of every kind's streams, so a new kind is a compile
error) the way `ANIMATABLE` mirrors `animatable()`; `+ add effect` lists only what acts, and
the clip's own Volume and Muted appear only on a clip that sounds.

An effect already placed that cannot act is **kept, dimmed, and says so** ("no effect here"),
and the validator **warns** rather than errors. An error would refuse every unrelated edit to
a document an agent wrote, or one whose clip was moved to an audio track; it renders, as
nothing, so a warning is the honest weight. The MCP instructions state the split so an agent
does not have to discover it from warnings.

**The sound gets its own fade: `audio_fade`** — adopted, the second of the three shapes on
the table. Making `fade` ramp the gain whenever the clip sounds would change the sound of
every finished video that carries a picture fade. One `fade` with picture and sound switches
would be one kind that is offered to every clip and means something different on each, and
the one-effect-per-kind rule would force the picture and the sound to fade for the same
length. Two kinds keep the old meaning without a migration, let each clip be offered exactly
its own, and give Kdenlive's shape, which is what a user coming from it expects. It compiles
to MLT's `volume` with `gain`/`end` over the clip's own first and last frames: a linear
amplitude ramp to true silence, where a `level` ramp in dB would stop at the -60 dB floor and
still be heard. Checked on a render: a sine averages -42 dB over the first quarter second,
reaches its full -24 dB at one second, and falls symmetrically at the end.

**`volume` is static until keyed, like the rest** — adopted. It has a `gain` (default 1)
and optional `keyframes`, where it used to *be* its keyframes and refuse none. The clip's
own `volume` stays: it is the placement's fader, and the effect is a gain stage on top that
can move, multiplying it as before — Kdenlive has the same two. Folding the clip's value into
the effect instead would be the same number in two places or a field removed by a version
step; neither buys anything. A key without `gain` used to mean 1 and now means the static,
which defaults to 1, so every existing volume reads exactly as it did: version 5 is a stamp.

**Not animatable, on purpose: `fade`, `audio_fade`, `blend`, `mlt`.** A fade's numbers are
lengths of time, so a fade *is* an animation; keying its length has no meaning. A blend mode
is a choice, not a quantity: the only key it could take is a hold, and changing mode
mid-clip is what a cut is for. `mlt` properties are strings MLT reads, where an animation
string can already be written directly — the reason an animation string never enters the
model. `Effect::animatable()` says so, and stays the one table.

**The animate control is a diamond in the effect's head** — adopted, replacing the
**◆ Animate** row. Every animatable effect used to spend a labelled row and a full-width
button on something most effects never use. Now it is an icon beside ×: outlined and faint
until the effect is keyed, filled in the selection colour once it is, which is also how a
folded effect says it moves (the separate `◆` marker is gone). Pressing the filled one
clears, which is where the keys row's **Clear** went. The keys row itself appears only on
an effect that has keys. Clicking the filled diamond throws the keys away — the stopwatch in
After Effects does the same — and it is one undo.

**Blur is blurred both ways** — adopted. The compiler writes `av.sigmaV` beside
`av.sigma`, the same animation. Measured with melt 7.22 on a 640×360 test pattern (mean
absolute difference between neighbouring rows, lower is blurrier): a static blur was already
blurred vertically here without it (0.34 either way), but a keyframed one was not fully — 0.49
without `sigmaV`, 0.34 with it. So what the wrapper does with an unset `sigmaV` depends on the
path, and possibly on the version; writing it takes the question away. The overlay preview
had its own blur bug: CSS `blur()` takes a standard deviation and the render uses half the
radius, so the live DOM drew every overlay blur twice as strong as the export. It now halves.

---

## Probed frame rate

The probe used to record ffprobe's `r_frame_rate`, which for a variable-rate file is the
smallest rate that can express every timestamp rather than the actual one: frames 100/67/33
ms apart, averaging 15 fps, read as 30. It now reads `avg_frame_rate` as well. When the two
agree to within 0.5% the file is constant-rate and `r` is kept, because it is the clean
rational where an average can come back as `2997/100`; when they diverge, `fps` is the
average and `variable_fps` is set, which the inspector shows as "(variable)". Either value
can be `0/0`, and then the other is used.

**Storing both rates** — rejected. `r_frame_rate` on a variable file is a timestamp grid,
not a rate anyone wants to read, and a flag says the one thing the pair would have said.

No format bump: `MediaMeta` tolerates unknown keys and the flag is omitted when false, so
files load either way. Entries probed before this keep their old rate until re-probed,
the stale-metadata problem above. Rendering was never affected — times are seconds
sampled at the project rate, checked pixel-identical against ffmpeg's own extraction on
a variable-rate file. Audio drift over a long variable-rate recording is still untested.

## Render dialog and queue

Render used to fire straight from the top bar, with the preset and a master/open target as
loose selects beside it, and every render ran at once and to the end. It now opens a
dialog modelled on Kdenlive's: a Render tab (sequence, master first and preselected;
preset; optional output) and a Job queue tab listing every render with its progress and a
Cancel button. The top bar's status line opens the queue.

Renders run **one at a time**, in the order they were asked for. Two melts encoding side by
side each run at half speed, and neither finishes first. A render takes a ticket in
`in_render_lane` and waits on a condvar that a freed lane and a cancel both notify. One
cancelled while queued gives up its place and never starts. A first cut polled a mutex
with `try_lock`, which does not keep waiters in order. Each job has one `state`
(`queued`, `running`, `done`, `failed`, `cancelled`) that the UI reads directly. An early
version inferred "queued" from the message text instead. Progress reaches clients at most
every 250 ms unless the percentage moves, because melt reports every frame. Its sequence and output path are
settled when it is asked for (`render_target`), so the queue shows what will be written
and opening another sequence meanwhile changes nothing. A job is published the moment it
exists; before, a queued one said nothing until it moved, and the queue could not show it.

Cancelling is a flag the job watches. The bake loop checks it between overlays, since
bakes are content-cached and abandoning one costs nothing. During the encode, a watcher
beside the stderr reader kills melt and its children, then the partial file is removed.
**A process group of its own for melt** was rejected. It kills the tree in one signal, but
it also stops a terminal's Ctrl-C from reaching melt, which then outlives a stopped
`kuma render` or daemon. So the children are signalled (`pkill -P`) and then the child
itself, which reaches melt under `xvfb-run`.

Found on the way: melt 7.22 takes `-silent` to suppress `-progress` too. A render had
never reported a frame, so it sat at 50% until done. Renders no longer pass `-silent`, and
the melt render test asserts that progress arrives.

**Advanced render options** — adopted. The Render tab has an **Advanced** section, folded
by default like an effect in the inspector, whose head lists what it changes while folded
("CRF 20 · medium · 2 threads"). It sets three things for one render. Left empty, each is
the preset's own, or the machine's for threads.

- **Threads**: frames melt builds at once (`real_time`, see *Bake and render speed*). The
  placeholder is this machine's default, which `GET /api/render/target` reports, since
  it is the daemon's machine and not the browser's. The file is identical however many.
- **Quality** and **Speed**: the codec's rate factor and speed. A preset declares whether
  it has them (`ExportPreset::quality` and `speed` in `kuma-mlt/src/presets.rs`), with its
  own value as the default and, for speed, the options fastest first. x264 has CRF 0–51 and
  its presets. VP9 has CRF 0–63 and `cpu-used` 0–5: 45 s at its default of 1 for two
  seconds of 1080p, 24 s at 2, 8 s at 4. The VP9 preset now writes `cpu-used=1` out, which
  was checked to encode the same bytes as leaving it to libvpx, so the default the dialog
  shows is the one passed. ProRes has neither: its profile is its quality. A test holds
  each declared default to the preset's own property.
- They are a typed `kuma_mlt::Tuning` on `RenderJob`, so melt's vocabulary stays in
  kuma-mlt. `ExportPreset::check` refuses what the codec does not have, rather than passing
  melt a key it would ignore, and `render_target` calls it, so a bad one is refused when
  the render is asked for. `ExportPreset::tuned` writes each in place of the preset's own
  value, not as a second key. `a_render_encodes_with_the_quality_and_speed_asked_for`
  reads x264's own settings back out of the stream (`crf=`, and `subme=` by preset).
- They are job params, so the queue shows them beside the preset. The dialog keeps what
  was last rendered with for the session, quality and speed only with their own preset.
- On the HTTP API (`threads`, `quality`, `speed` on `POST /api/render`) and the MCP
  `render` tool, whose `list_presets` says what each preset offers. Not on `kuma render`.

## SRT and chapters for YouTube

An SRT to upload as captions and chapter timestamps for the description: text published beside
a render, so **the master unless a sequence is named** on every surface (`/api/export/*`,
`export_subtitles`/`export_chapters`, `kuma export`, the render dialog's **For YouTube**), and no
session state. All in `crates/kuma-daemon/src/export.rs`.

**The SRT is what the picture shows, mapped, not the transcript dumped** — adopted. A transcript
is a `cues` var in source seconds; what puts a word on screen is a clip placing it, possibly
nested, cut by an `in`, sped up. The export walks every placement reaching the root
(`overlay_placements`) with a seconds-to-seconds map and the window each shows: a sequence
placed twice gives its subtitles twice, a cue across a cut is split. Milliseconds are rounded
once, at the end; a cue that rounds to nothing is dropped. Rejected: frame-snapping the edges —
frame math outside `Fps::frame` for a precision a caption cannot show.

**Lines are grouped as the blueprint draws them** — adopted. One cue per word is unusable, so
`Captions::lines` restates the `subtitles` template's grouping (`LINE_GAP` is its `GAP`). The
cost is Rust coupled to one template's script; a grouping of the export's own would disagree
with the burned-in words on the same frame. Pinned: only `cues`, `offset`, `words_per_line` are
read, and `tests/export.rs` runs on the shipped `overlay.json`. `words_per_line` on the export
overrides it (captions read better longer); `uppercase` and `stress` are looks, not text.

**Hidden tracks count** — adopted. Hiding is a property of the picture: a hidden subtitles track
is how a video gets captions on YouTube and none burned in; the export says it included one.
Rejected: a per-entry "export" flag, a second way of saying the same.

**Chapters are the sequence's clips that place a sequence** — adopted, via `jobs::chapters`, so
they are the parts `measure_audio` measures; titled by the clip's label, else the entry's name.
Rejected: **markers as chapters** — a marker is a review note or a request, and would be
published.

**Warn, never refuse, on YouTube's rules** (first at 0:00, at least three, each ≥ 10 s) —
adopted: fixing them is an editing decision. Timestamps are **rounded down** (a link landing
early shows the cut; late misses the first word), and lengths are checked on the rounded times.

**Synchronous, the text unless a file is asked for** — adopted: it takes milliseconds, so a
request, not a queued job. `write`/`output` writes atomically (`renders/<name>[-<seq>].srt`,
`…-chapters.txt`, `jobs::output_stem`) and answers with the `path`, keeping a long transcript out
of an agent's context. An empty SRT is never written.

## Pruning the cache

**Adopted** (`crates/kuma-daemon/src/cache.rs`). Bakes, sampled frames and bin thumbnails
only ever accumulated. One prune on every surface: `kuma cache prune`, `POST
/api/cache/prune` (a job), MCP `prune_cache`, and a button in the job queue beside the
cache's size. It is asked for; a size or age cap could evict a bake a render is about to read.

It deletes bakes whose key is not live, sampled frames older than a minute (a caller may
not have read a younger one) and thumbnails of ids gone from the bin. Live keys are
recomputed, not recorded: every overlay clip in every sequence (the preview bakes nested
ones, `kuma bake` warms unplaced ones) plus each entry's thumbnail bake, through
`jobs::bake_request`, the one definition the bake loop also uses. `Baker::key` splits into
`folder_digest` and `key_with` so each folder is hashed once. `--all` deletes every bake
and frame but keeps the bin's thumbnails, which nothing regenerates until asked.

Work in flight is safe by name and by lock. Every writer names its scratch `….tmp-…`
(`is_in_flight`) until it renames it. Renders (for the whole encode), samples, bakes and
thumbnails hold `AppState::cache_users` shared; the prune takes it exclusively by polling
`try_write`, since std's `RwLock` prefers writers and a blocked prune would stall every
sample behind an hour-long render. Rejected: pruning in the render lane (protects renders
only, and queues later renders behind it). The preview reload is not a holder: its bakes
are live by construction. The lock is per process, so `kuma cache prune` goes through a
running daemon when there is one.

## Drawn overlays: Canvas 2D and Rough.js

**Adopted.** An overlay can paint a `<canvas>` as a pure function of time through
`_vendor/kuma-canvas.js`, with Rough.js vendored for a hand-drawn look; `paint-wipe` is the
first blueprint to use it. Prompted by [ClaudeAnimationBase](https://github.com/JohnHeibel/ClaudeAnimationBase)
(p5.js + p5.brush), whose motion helpers `kuma-canvas.js` adapts (MIT).

- **Not p5.js**: mostly sugar over Canvas 2D, for 1 MB, LGPL, a draw loop to disable and a
  `redraw()` 2.x appears to make asynchronous. **Not p5.brush**: its watercolour needs
  WebGL, and a bake has no GPU.
- **Per-frame JS runs from `onFrame` in `kuma.js`, not `onUpdate`.** It tweens a
  getter/setter, which GSAP writes on every render however the timeline is seeked;
  `tl.seek(t)` suppresses callbacks, and the first cut drew in the bake and stayed blank in
  the preview (`ui/test/drawn-overlay.test.mjs`). It lives in `kuma.js` because any
  non-GSAP drawing has the same trap.
- **`Math.random` is seeded while a frame draws.** Rough.js calls it even when given a seed,
  so seeds alone were not deterministic; they still keep keys independent, through
  Rough.js's own default options. Two bakes give identical pixels in every frame
  (`a_drawn_overlay_bakes_the_same_pixels_twice`; the PNG bytes differ, the image does not).
  Rough.js used directly is a lint error.

## Field report: a seamless loop

An agent built a 10 s seamless loop (a drawn 1986 Tokyo Bay dusk: ten `kuma-canvas.js`
scene layers in a nested sequence placed twice, five titles from one blueprint copy, CRT
and grain textures, a synthesised city-pop track) through MCP alone, and wrote up what
cost it time. Each claim below was checked against the code before it was recorded, and
the blend-mode bug against melt 7.22. Items 1, 2, 4, 5 and 7 are fixed, 3 is half fixed and
6 is built except its model-side part. What the session praised is worth keeping as well:
`base_revision` plus atomic patches with a `note` never lost an edit, nested sequences made
a bloom pass trivial, one overlay folder behind five entries worked as intended, and
`sample_frames` with `overlay` was fast enough to draw with.

**Order of work**, cheapest correctness first:

1. **Blend modes were a silent no-op** — **fixed**. `blend_anim` wrote qtblend's
   `compositing` as discrete keyframes (`0|=0;60|=14;240|=0`), and MLT 7.22 reads
   `compositing` as a plain integer, so the string parsed as `0`, SourceOver, for every mode
   on every track. Reproduced with melt alone: two opaque colour tracks, `compositing=14`
   gives the screen result, `compositing=0|=14` the top colour unchanged. The test
   (`blend_keyframes_are_discrete`) passed because it asserted the string — the *Not
   verified by rendering here* caveat under *Keyframes you can point at*, coming true for a
   different property. Now `blend_spans` cuts the timeline into spans of one mode: a track
   with one mode throughout keeps its single `always_active` transition with a plain
   integer, and a track whose mode changes gets one qtblend per span, each with its own
   `in`/`out` and no `always_active` (which would make every one of them act on every
   frame). The spans tile the timeline, so each frame is composited exactly once, and
   adjacent spans of the same mode merge. `a_blend_mode_changes_the_pixels` renders a
   screen blend for one second of three, then for a whole track, and reads the pixel back
   on both sides of each cut; it fails against the old compiler, and is the test that catches an MLT upgrade
   changing this again.
2. **The MCP instructions were truncated** — **fixed**. They were ~5.4 K characters and
   Claude Code keeps the first 2048, which cut them off after the nested-sequence
   paragraph, losing exactly the rules a user asks agents to respect. Worse, the daemon's
   `note` ("tell the user at the start: …") was appended *after* them, so it had never
   reached an agent at all. Now the instructions are the invariants and a pointer (~1.3 K;
   `instructions_fit_the_client_limit` holds them plus the longest note the CLI writes
   under 2048), the note goes first, and the full text is `timeline_guide` (`kuma-mcp/src/timeline_guide.md`),
   a tool like `overlay_guide`, which a client never truncates.
3. **Looking at a sequence cost full bakes, synchronously** — **half fixed**: the waiting
   is gone, the bake is not smaller. It was the largest wall-clock cost of the session:
   `sample_frames` on a sequence bakes every changed overlay clip for its whole length
   (300 frames, ~0.1 s each at 1080p, measured) before returning one frame, and after most
   edits it passed the MCP call limit with no progress shown. *Melt always* (under *Still
   open*) stands, so the fix could only be in what gets baked or in how the wait is
   handled.

   *Baking only the requested frames was investigated and not built.* hyperframes 0.8.37's
   `render` has no frame-range option. Its `snapshot --at t` does capture chosen instants
   as RGBA at full size, but not the pixels `render` writes: on `location-tag` at 1 s,
   ~12 000 pixels differed from the bake's frame, by up to 57 in alpha, around the text. A
   sample built from it would not be what renders. Rendering a *window* of the clip
   through `render` (the contract telling hyperframes a short composition while the
   overlay keeps its real `duration`) was considered and set aside: hyperframes mounts
   children by its own clock from `data-start`/`data-duration`, so shifting the GSAP
   timeline alone would desynchronise them, and shifting both means depending on
   hyperframes internals. Revisit if hyperframes gains a frame range.

   What was built is the other half. `POST /api/sample/job` is the same sample as a job,
   its progress naming the overlay baking; MCP `sample_frames` runs on it, waits
   `wait_seconds` (90 by default) and then returns the job id and progress instead of
   blocking, and `job: <id>` picks it up again. `/api/sample` stays synchronous for the
   CLI and the snapshot route. And `Baker::bake` claims its key while it renders: a second
   bake of the same key in the same process waits and reads the first's result, so a
   retry, or a preview reload overlapping a sample, never renders the same frames twice
   (`concurrent_bakes_of_one_key_render_once`). The timeline guide now says what a sample
   costs and to sample an entry on its own while drawing it.

   Still open here: baking different overlays of one sample in parallel — since measured,
   see *Bake and render speed* below — and the bake size in *Recorded, not scheduled*.
4. **`kumaCanvas.hash` had no final mix** — **fixed, by addition**. It is bare FNV-1a
   (`_vendor/kuma-canvas.js`), so keys differing in their last character (`s1`, `s2`, …)
   land close together in the high bits that `/ 2^32` keeps. Measured: 400 stars placed at
   `(hash(sx_i), hash(sy_i))` fill 32 cells of a 10×10 grid, and neighbouring keys correlate
   at 0.84; the agent's first star field came out in diagonal lines and every overlay then
   carried its own murmur finaliser. `g.rand`, the per-drawing value, was the same FNV
   unmixed.

   Built: `kumaCanvas.rand(key)` and `g.jitter(key)`, the same two with murmur3's
   finaliser on top (all 100 cells, correlation 0.03). `hash` and `g.rand` are **kept
   unchanged** and documented as the first versions: `_vendor/` is read from the user's
   library and hashed into every bake key, so changing them would re-bake and re-draw
   every drawn overlay that uses them the next time anything re-bakes — exactly what
   copying blueprints into projects exists to prevent. A lint warning
   (`correlated_random`, not an error: they still render deterministically) points at the
   replacements, `paint-wipe` moved to them (projects keep their own copy, so no finished
   video changes), and `ui/test/kuma-canvas.test.mjs` pins the values of all four. That
   rule is general and now in `CLAUDE.md`: a `_vendor/` helper may be added, never changed
   in what it returns.
5. **Lint false positives** — **fixed**.
   - `duration_not_read` fired on overlays that have a timeline but no length to anchor
     to. It now skips a `static` overlay (one frame), and an overlay whose times are its
     own on purpose says so with **`data-fixed-timing`** on its root: a texture that runs
     for as long as its clip, a countdown that takes as long as it counts. That is a
     declaration rather than a guess because a forgotten exit and a deliberate absence of
     one look the same in the markup; it is the same shape as `data-no-timeline`, and
     the warning's fix now names it. `countdown` carries it, and it was the one shipped
     blueprint that warned.
   - hyperframes' `studio_missing_editable_id` (and every `studio_*` rule) is about edit
     targets in hyperframes' Studio, which kuma never opens, and `gsap_infinite_repeat`
     asks for a finite root `data-duration` that the contract always stamps. Both are
     dropped in `not_kumas`, beside the existing filter for its timeline-registry miss.
     `paint-wipe` and `callout-arrow` carried them.
   - The test let all three blueprints through because it asserted no *errors*. It now
     asserts no findings at all, as the scaffold's test does: a blueprint is read as an
     example of the contract, so a warning in one teaches the wrong thing, or is a rule
     that is wrong. Without hyperframes installed it still checks kuma's own rules.
6. **Loops as an idea** — **the cheap pieces built**; the model-side part is not.
   - `kumaCanvas.cycles(duration, period)` (whole cycles, at least one), `phase(t,
     duration, n)` and `loopNoise(x, y, t, duration, n)`, which walks a circle through
     the noise field instead of a line so it returns to its start. `_vendor/` is
     append-only in behaviour, so these are additions and a test pins what they return.
   - `g.still(key, paint)`: a frame-sized canvas painted once and kept. It is seeded by
     its key alone (Math.random and its `rough()`), because which frame asks first differs
     between the bake (frame 0) and the preview (anywhere), and the picture must not.
     Checked in the real renderer: an overlay built on it lints clean and bakes the same
     pixels twice, 24 frames of 24.
   - `kumaCanvas.rgba(hex, a)` and `mix(a, b, k)`, keeping a colour var's own alpha.
   - *Scenes and ambient layers* in `library/blueprints/CLAUDE.md`: no exit
     (`data-fixed-timing` or `static`), whole cycles over `duration`, small slow
     amplitudes, depth as speed, `g.still` for what never moves, grain carrying its own
     alpha, and looking at the seam. The motion table's "Loops" row now says it is about
     overlays over footage.
   - **Not built:** a `repeat` on keyframe lists and a defined tangent at the ends of a
     `smooth` list, so a closed loop is smooth at the seam. Both are model changes and a
     `PROJECT_VERSION` bump, and neither has a shape yet; agreed in direction only.
7. **Smaller, each an afternoon** — **built**.
   - `sample_frames` over a range with no `count` returns `RANGE_COUNT` (5) frames rather
     than one; one time is still one frame. On every surface, since the default moved
     into the daemon's `SampleRequest`.
   - `add_font` takes a `.ttc`/`.otc` and splits it into one file per face
     (`split_collection`: each face's table directory rewritten with its tables copied
     after it, nothing inside a table changed), each under its own family. A collection is
     split on the way in rather than read in place because `@font-face` takes one face per
     file, and "a font is a file" stays true for everything downstream. Checked with
     `wqy-zenhei.ttc` in a bake with the system's CJK fonts hidden from Chrome: the split
     face drew 夕焼け, and Inter drew NO GLYPH boxes.
   - That check found a second fault: a family was read under whichever name record
     decoded first, which for that font was "文泉驛正黑". The US-English record now wins
     when there is one, since that is the name a person types. The other names stay as
     aliases: `resolve` finds the family by any of them and `Family::css` declares its
     faces under each, so a `font` var written when the localized name won still draws
     the same font rather than falling back — a renamed family would re-style a finished
     video at its next bake.
   - Splitting copies the shared tables into every face: `wqy-zenhei.ttc` (16.8 MB, three
     faces) becomes 39 MB. Accepted, because `@font-face` takes one face per file; reading
     collections in place would mean a face index on every `Face` and an extraction on
     every stage and every served font. A `.ttc` dropped straight into a `fonts/` folder
     is still not read, and the lint's `font_missing` fix now names it and says to add it
     with `add_font`. Not built: splitting inside `FontLibrary` into a derived cache, so
     that dropping one in works too. The lint that names the characters of a text var no
     resolved family can set was built later (`glyphs_missing`, the explainer's report).
   - Every face and family reports `scripts` (latin, greek, cyrillic, arabic, hebrew,
     devanagari, thai, han, kana, hangul), each by one character it cannot set without;
     `list_fonts` says what it means and the editor's font picker shows it on hover.
     Scripts rather than a CJK flag, because han without kana is a Chinese font that
     cannot set Japanese.
   - `add_blueprint` takes a `folder` name; the daemon's copy already accepted one and the
     MCP tool never passed it.
   - `kuma compile` includes every overlay the cache has baked (`Baker::cached`, keyed by
     the same `bake_request` as the render) and names the clips it left out; `--bake`
     bakes those first. Its help said "skipped unless baked" but it never looked.

**Recorded, not scheduled** — each is a feature with its own design question:

- **Bake size.** Full-frame RGBA PNGs for a four-letter label (~40 MB per 10 s) and ~250 MB
  for grain; the cache reached ~2.9 GB in an hour of tweaks. Already on the list below as
  *no per-overlay bake region*; this adds a second shape, a short `bake_period` for
  textures that tile in time. Automatic pruning stays rejected (*Pruning the cache*): a
  cap can evict a bake a render is about to read.
- **Adjustment layers or effects on a track.** The bloom was a second placement of the
  scene, so any camera move would have had to be keyed twice, identically.
- **A `glow` effect.** The bloom needed the `mlt` escape hatch and ffmpeg's `lumakey`.
- **`transform` offsets in pixels** do not carry between 1080p, 4K and 9:16, where the
  overlay contract is resolution-independent everywhere. Fractions of frame would be a
  format bump.
- **Audio has no counterpart to `sample_frames`.** Loudness and peak from `probe_media`,
  and a waveform or spectrogram image, would let an agent check what it cannot hear.
  Loudness and peak are built, for a sequence rather than a file: `measure_audio` (the
  explainer's report). A picture of the sound is not.
- **A `history` or diff-since-revision tool**, so an agent that sees the revision move can
  learn what moved instead of re-reading the project.
- **Checking a loop's seam**: comparing the last frame with the first was done by hand in
  ffmpeg. Only worth a tool if loops become a declared property of a project.

## Bake and render speed

A study, prompted by "baking and rendering take a very long time for long videos". Every
number below was measured on one machine: an i7-9750H laptop (6 cores, 12 threads, 16 GB)
with a GTX 1660 Ti, hyperframes 0.8.37 and melt 7.22. The project was a 60 s 1080p30
timeline: one H.264 source clip, a `subtitles` overlay over all of it (141 cues), a 10 s
`lower-third` and a 5 s `title`. Where it says *identical*, frames were compared one by
one: PNG bytes or decoded RGBA for bakes, and per-frame MD5s from melt's `framemd5` output
for renders.

**Where the time goes.**

- **Baking** is the long pole for long videos. The 60 s subtitles (1800 frames) bake in
  77 s, about 23 fps, and one hyperframes process uses about one core of the twelve.
  `bake_clips` baked one clip after another, so the rest of the machine sat idle (the
  first change below). Each captured frame costs 65–80 ms, which is Chrome's PNG
  screenshot over CDP (software raster, then zlib). Each bake also has about 2.3 s of fixed start-up (a 5-frame bake).
  hyperframes skips frames it can prove static (its *static dedup*, armed from the GSAP
  timelines): it reused 885 of 1800 frames (49%), while 1457 of the 1800 (81%) were in
  fact byte-identical to another frame. At this rate, a 20-minute transcript is about 26
  minutes of baking on its own.
- **Rendering** the 60 s timeline takes 69.5 s. Building the frames without encoding takes
  56 s, of which the video track alone is 7.2 s. The subtitles track adds about 25 ms per
  frame: about 12 ms of it is PNG decode of a full 1080p RGBA frame, and the rest is
  `qtblend` converting the frame to RGBA, blending and converting it back. A track's blank
  stretches cost next to nothing. That graph runs on about one core. The encoder is the
  largest CPU cost: x264 `preset=slow` takes 228 of the render's 321 CPU-seconds, on
  threads of its own.

**Bake measurements**, the 60 s subtitles:

| Change | Time | Output |
|---|---|---|
| Today, one process | 77 s | — |
| 4 separate one-worker processes at once | 82 s for 4× the frames (3.75×) | byte-identical to serial, ×4 |
| 8 at once | 105 s for 8× the frames (5.9×) | byte-identical to serial, ×8 |
| hyperframes' distributed API, one clip in 4 chunks | 29 s (2.65×) | 298 of 1800 frames differ: fonts are substituted |
| `--browser-gpu` | 83 s | identical |
| hyperframes 0.8.78 | 79 s | identical |

**Render measurements**, the 60 s timeline with its bakes cached, preset `youtube-1080p`
unless stated:

| Change | Time | Output |
|---|---|---|
| Today, serial | 69.5 s | — |
| `real_time=-6`, `preset=medium` | 44.3 s | file 2.4% larger |
| `real_time=-6`, `h264_nvenc` (`p6`, `cq 19`) | 33.9 s, at 380% CPU rather than 840% | file 118 MB rather than 74 MB; quality not compared |
| The timeline split into 4 ranges, one melt each (frames only, no encode) | 28 s rather than 56 s | identical, the seams included |
| Overlays as `qtrle` `.mov` rather than PNG sequences | frames only: 51.3 s rather than 51.8 s | identical; 20 MB rather than 42 MB |
| Overlay cropped to its alpha box, placed with `qtblend`'s `rect` | frames only: 40.5 s rather than 51.3 s | identical |
| `composite` in place of `qtblend` | frames only: 29.6 s | every frame differs: it blends in YUV |

**Bake different clips in parallel** — adopted. Separate one-worker hyperframes processes
are deterministic. The rule in `CLAUDE.md` is about hyperframes' own multi-worker capture
inside one render, and 12 runs of 1800 frames, 4 and 8 at a time, came out byte-identical
to the serial bake.

- `bake_clips` runs a pool, **longest clip first**, and fetches clips that come to **one
  key once**. Otherwise a clip placed five times would park up to four workers on
  `Baker::claim`. It hands the key it computed to `Baker::bake_keyed`, so each folder is
  hashed once per call.
- **The limit is the baker's, not the loop's.** `Baker::concurrency` caps the hyperframes
  processes across every caller (render, preview, sample, thumbnails), since a pool per call
  would multiply when they overlap. The slots are first come, first served, so the preview's
  one bake waits for at most the renders already running. A cache hit never waits. The
  default is half the hardware threads, at most 8 (about 250 MB each), and `KUMA_BAKE_JOBS`
  overrides it (`1` is serial).
- **Measured in kuma** (`kuma bake`, the same laptop): the 60 s transcript split into four
  15 s entries bakes in 21.8 s rather than 87.2 s (4.0×). The three-clip project goes from
  91 s to 85 s, because its 60 s subtitles are the long pole. Every bake was byte-identical
  to its serial counterpart.
- Tests: `renders_run_side_by_side_up_to_the_limit`,
  `clips_bake_side_by_side_and_a_shared_key_bakes_once` and
  `a_cancelled_bake_starts_nothing`. The first two were checked to fail with the limit
  ignored or the key-sharing removed.

It does nothing for one long clip: see *One long overlay clip* below.

**Melt rendering several frames at once (`real_time=-N`)** — adopted. Every render passes
`real_time=-N` (`command` in `kuma-mlt/src/melt.rs`), N from the job's `Tuning::threads`
or else the machine's default. Below zero, melt builds N frames at once and drops none.

- **It changes no frame.** On the reference timeline (`reference.mlt`: timewarp, luma
  dissolves, blur, `eq`, fades, `qtcrop`, eleven `qtblend`s with a blend mode, `mix`,
  volume, stills, an animated and a still bake, nested sequences), every one of 450 video
  frames and 451 audio packets was identical to a serial render, at 2, 3, 6 and 12
  threads, three runs each. The comparison is not vacuous: 289 of the frames are distinct,
  and a one-frame shift would change 288 of them. *Preview* above records that not every
  MLT service is thread-safe, so this is now a test,
  `parallel_frames_render_what_serial_frames_do` (`kuma-mlt/tests/render.rs`): the
  reference project at preview size with a moving overlay, picture and sound compared
  serial against 4 threads. A new effect belongs in the reference project, so it is checked
  here too. Filters passed through the `mlt` escape hatch are not covered.
- **How many.** The bench render, 60 s with its bakes present, on the laptop:

  | `real_time` | `youtube-1080p` (x264 `slow`) | `draft` (x264 `ultrafast`) |
  |---|---|---|
  | `-1` (before) | 69.9 s | 61.2 s |
  | `-2` | 55.1 s | — |
  | `-3` | 52.5 s | 36.1 s |
  | `-4` | 51.8 s | 35.4 s |
  | `-6` | 51.1 s | 35.1 s |
  | `-12` | — | 37.0 s |

  The default is half the hardware threads, at most 8, the same rule as bakes. Above 6
  it is unmeasured, and 12 was slower on 12 threads. `KUMA_RENDER_THREADS` overrides it. With
  `slow` the gain stops at about 1.37×, because x264 then has the CPU to itself (830% of
  1200%). With `ultrafast` it is 1.74×.
- Samples are one-frame melt runs and gain nothing. The preview engine pulls frames itself
  and is untouched: *Frames in parallel* under *Preview* still applies to it.

Splitting the timeline into ranges and running one melt per range gains about the same,
also exactly, but it has to stitch the encodes and render the sound separately, so
`real_time` was preferred.

**Encoder presets** — built: a render can choose its preset's speed and quality (*Advanced
render options* under *Render dialog and queue*), and there is an NVENC preset. The render
is CPU-bound once its frames are parallel, and x264 `slow` is the largest single cost.
`medium` gains 13% with parallel frames and next to nothing without.

**`youtube-nvenc`** — adopted. H.264 on the NVIDIA GPU: `h264_nvenc`, `p6`, `tune=hq`,
`rc=vbr`, `cq 21`, `vb=0`, 3 B-frames, with CQ 1–51 and p1–p7 as its quality and speed.

- **Calibrated on real footage**, a 1080p screen recording, against `youtube-1080p` (x264
  `slow`, CRF 18), with ffmpeg's SSIM and PSNR against the source (this ffmpeg has no
  VMAF). On its busiest 30 s, x264 made 11.5 MB (SSIM 0.99756, PSNR 51.1 dB), and NVENC
  at CQ 21 made 15.1 MB (0.99791, 52.9 dB). At CQ 22 it made 13.5 MB (0.99748, 52.0 dB),
  just under x264 on SSIM. On a near-still 30 s, CQ 22 was 1.5 MB against x264's 1.4 MB,
  and a hair under it on SSIM. So CQ 21 is the default: as good or better on both
  metrics, for about a third more bytes, which an upload YouTube re-encodes can afford.
  `p7` measured no better than `p6`, and spatial and temporal adaptive quantisation spent
  bytes on what these metrics do not score, so neither is on.
- **Speed.** The 60 s bench with its bakes cached took 33.9 s on NVENC (measured at CQ 19,
  before the calibration) against 51.1 s on x264 (1.5×), at 380% CPU rather than 835%, which leaves the CPU for bakes. Through
  `kuma render` on a machine busy with another render it was 67 s against 100 s, the
  same ratio. Once the encoder is on the GPU, building the frames is the bottleneck (29.9 s
  of the 33.9).
- **Offered only where it works.** `ffmpeg -encoders` lists `h264_nvenc` whether or not
  there is a GPU, and **melt crashes** (a segfault, exit 139) on a render with it where
  there is none. So a preset says what it `needs`, and `presets::available` tries it once
  per process (`melt::try_preset`): five black frames through melt with all the preset's
  properties. It reports the encoder's own last line from stderr as the reason
  (`CUDA_ERROR_NO_DEVICE: no CUDA-capable device is detected`). The trial has to be
  progressive (`atsc_720p_25`). melt's default profile is interlaced PAL, which NVENC
  refuses, so it failed with the GPU present too until that was found. Every kuma profile
  is progressive.
- `GET /api/presets` (and MCP `list_presets`) is `presets::offered()`: each preset with
  `unavailable`, the reason or null. A daemon from before it leaves the field out, which
  reads as usable. The dialog lists an unavailable one greyed, with the reason on hover, and
  never preselects it. `render_target` refuses one with its reason, so a render never reaches
  melt to crash. The first ask costs about a second, off the async threads.
- Tests: `the_nvenc_preset_renders_where_there_is_a_gpu` (skipped, with the reason, where
  there is none), `a_preset_whose_encoder_is_missing_cannot_be_tried` and
  `a_preset_this_machine_cannot_run_is_refused`. Both branches were run here, the second
  with `CUDA_VISIBLE_DEVICES=-1`.
- Not built: VAAPI or QSV on Intel and AMD, HEVC, and a 4K-specific NVENC preset (presets
  do not set a size, so this one renders any size the GPU encodes). Intel's encoders are
  listed on this laptop and unmeasured.

**Baking in the background** — deferred. A render bakes every overlay on the sequence it
renders, and on the open sequence none of them are baked, because the preview draws them
as live DOM. So a render always starts with the whole bake. Baking the open sequence's
overlays while the editor is idle (lowest priority, one or two workers) would take that
wait out of the edit-then-render loop. The costs are CPU while editing and more superseded
bakes to prune. **Not planned unless it proves needed.** Bakes are cached by content. With
overlays kept short (below), an edit rebakes only the clip it touched, so the bake left
before a render is small, and the render itself is the wait.

**One long overlay clip** — avoided by composition, adopted as guidance. Parallel clips do
not help a transcript that spans the whole video, and nothing splits one clip:

- An overlay clip starts at its own time zero (`p_in` is 0 for everything that is not timed
  media), and vars live on the entry, so a razor cut cannot give the second half a
  different start. What works is one `subtitles` entry per minute or so, each with its own
  cues and `offset`, cut at pauses. The pieces bake in parallel, and fixing a typo or
  trimming a piece rebakes only that piece. The cost is a bin full of pieces, and a style
  change that has to reach all of them.
- **Decided:** the agent guidance (`timeline_guide`) says to compose many short overlays
  rather than one long one, and to split a transcript into entries of at most about a
  minute straight after `transcribe`. A long overlay is then a mistake the guide warns
  against, rather than a case the baker must make fast. `transcribe` still writes one
  entry; splitting there instead is possible if agents keep missing the rule.
- *hyperframes' distributed API* (`@hyperframes/producer/distributed`: `plan`,
  `renderChunk`, `assemble`) runs locally and supports PNG sequences. It is rejected as it
  stands: it substitutes its own faces for system fonts, which were 298 frames of the
  subtitles, so the render would not match the preview. It also only takes 24, 30 or
  60 fps, which rules out 29.97 and the effective rate of a sped-up bake.
- hyperframes' in-process capture stage already accepts a frame range and does not expose
  it (`render` has no such option in 0.8.37 or 0.8.78). A `render --frame-range` upstream
  would split one clip across processes with nothing substituted, and is worth asking for.

**`qtrle` intermediates** — deferred. `qtrle` is lossless and stores an unchanged line in
almost nothing, which suits overlays. It is half the size of the PNG sequence and decodes
27× faster (0.8 s rather than 21.9 s for 1800 frames, single-threaded). But melt already
decodes on its own thread, so a render gains only the CPU (about 5% once frames are
parallel), and it would break the rule that alpha intermediates are PNG sequences.
Reconsider if bake size (*Recorded, not scheduled*) becomes the problem.

**Cropping bakes to their alpha box** — deferred, with *no per-overlay bake region* under
*Still open*. The overlays cover 1.5–1.9% of the frame, and blending the cropped box is
exact and 21% faster. `qtblend`'s fixed cost of converting the whole frame stays. The
blend is a per-track transition while the box is per clip, so the compiler change is
larger than the gain.

**Rejected:** `--browser-gpu` (no faster, since PNG encoding is the cost rather than
raster), upgrading hyperframes for speed (0.8.78 is the same speed, same pixels), and
`composite` in place of `qtblend` (faster, but it changes every overlaid frame).

**Found on the way:** a prune never deletes `.tmp-` scratch, however old. A killed bake's
leftover (38 MB in one project, from a week before) stays forever. The name carries the
baking process's id (`<key>.tmp-<pid>-<nanos>`), so a prune could delete the scratch of
processes that are gone.

## The agent skill

The MCP's `timeline_guide` and `overlay_guide` state the contract. What an agent needs to
make a *whole* video well is craft around it: how to organise hundreds of clips, and the
traps that each cost a render to find. That lives in `library/skills/kuma-video/`, a Claude
Code skill (`SKILL.md`, references, scripts that check a project).

- **Copied into the project, not installed globally.** `kuma init` (and so the launcher)
  and `kuma mcp-config` write it to `<project>/.claude/skills/kuma-video/`, beside the
  `.mcp.json` they already write. Claude Code picks up a project's skills there, so nothing
  outside the project is touched, as with `.mcp.json`.
- **Embedded in the binary** (`crates/kuma-cli/src/skill.rs`), so a project gets the
  version that documents the `kuma` it runs with. `kuma mcp-config` refreshes kuma's own
  files, and leaves anything else in the folder alone. A stale copy misleads more than a
  missing one. `kuma doctor` reports current, stale or missing. A test fails if a file in
  the folder is not listed in `FILES`.
- **Written from one video, kept general.** Its first version described the explainer it
  came from (manga page turns, kanji glosses, a pixel-art seascape). It now starts from what
  kind of video is being made (footage-first or overlay-first), and keeps that project's
  lessons as examples: a skill every project receives must not steer a vlog towards
  screentone wipes.
- **Scripts over prose where a check is possible**: reading time per scene
  (`reading_audit.py`), contact sheets of a rendered file, a Japanese font subsetter, and a
  procedural footage template. It shipped with a model of the audio mix (`mixsim.py`) and a
  CJK glyph check (`fontcheck.py`) too; `measure_audio` and the font lint replaced them (the
  explainer's field report below).

## Field report: a ten-minute explainer

An agent made a 9½-minute explainer about kuma in kuma, through MCP alone: 26 overlay
components, ~400 entries, ~590 clips, seven nested sequences, a storyboard kept as code and
diffed into patches. What cost it time is below, each checked against the code before it
was recorded. All seven items are fixed or built, and so are the four things the report
wanted moved into kuma, except where it says otherwise.

1. **A quote in a string var broke the vars after it** — **fixed**. `inject.rs` wrote string
   vars unquoted into one `:root { … }` line, neutralising only `; { } < > \n`, so the `'` in
   "Let's" opened a CSS string that ran to the end of the stylesheet, or to the next var's
   apostrophe. Reproduced both ways: `getComputedStyle` in a headless shell read the title as
   `Let's go; --var-b_color: …` and no colour at all, and a bake drew the colour var's
   fallback.
   - `css_value` keeps a value's tokens as written, since a string var may hold a CSS value
     (a shadow, a quoted string for `content:`). It escapes only what cannot close inside the
     value: an unclosed quote (`\'`), a comment with no end (`/\*`), a backslash at the very
     end. `\r` and form feeds become spaces, as `\n` always did. Quoting every string var
     would have broken the CSS values. The report's other suggestion, a declaration per line,
     still loses one: the bad string stops at the newline, and its declaration runs on to the
     next `;`.
   - **The bake key hashes the vars, not the document they are injected into**, so the fix
     alone would have left the broken bakes cached. The key now also hashes `repaired_css`:
     the declarations the repair writes differently, which is nothing for almost every
     overlay. Every other bake is the same document it was and stays cached; bumping
     `kuma-bake-v5` would have re-baked every finished video to no effect. Hashing the text
     rather than a flag means a later change to `css_value` moves exactly the keys it
     changes, with no salt to remember.
   - Tests: `a_quote_that_never_closes_cannot_swallow_the_vars_after_it`,
     `only_a_repaired_var_needs_a_new_bake`, and a real bake,
     `an_apostrophe_in_a_var_leaves_the_vars_after_it_alone`: blue without the repair, red
     with it.
2. **`sample_frames` with `overlay` refused an entry that has a `parent`** — **fixed**. The
   throwaway project keeps the entry and drops its `parent`: where the bin lists an entry is
   nothing it shows. `an_entry_filed_in_a_folder_can_be_sampled`.
3. **A fade that rounds to one frame covered the whole clip** — **fixed**. On a clip whose
   range starts at frame 0 it was a filter at `in="0" out="0"`, which MLT reads as no range.
   A fade is now at least two frames, clamped by the clip, so only a one-frame clip keeps
   one, and there the whole clip is that frame. Two frames draw the same picture a one-frame
   fade did (frame 0 at 0), and a sound fade gets a ramp. `a_fade_under_two_frames_is_two_frames`
   checks the ranges. The measuring test below renders a 0.02 s fade-in and measures its
   chapter: without the fix the chapter is silent.
4. **Library fonts vanished** — **fixed**, both halves.
   - **Why they vanished.** The desktop shell hands the daemons it starts the checkout's
     `library/` when the user library has no blueprints (`libraryFallback`). `kuma mcp` and
     `kuma serve` did not. On this machine `~/.local/share/kuma` has no `blueprints/` or
     `fonts/`, so a daemon the app started had the starter fonts, and one that `kuma mcp`
     started after the app closed had none. `library_dirs` (`state.rs`) now applies the rule
     to every daemon, whoever starts it: the app no longer sets `KUMA_LIBRARY`, which would
     have made its copy win, and keeps `libraryFallback` only to say so in the launcher.
     `serve` logs it, and `health` lists the folders either way.
     `the_starter_set_stands_in_for_a_missing_library`.
   - **Why nobody noticed.** `Baker::font_findings` is now what `check_overlay`,
     `validate_project`, `kuma validate` and a render's result report. `validate_project`
     checks every overlay entry with its own vars; a render's `warnings` cover the entries it
     drew. `validation_names_text_the_fonts_will_not_draw`.
5. **Kanji fell back to Chinese forms** — **built** as the glyph-coverage lint (3 below).
6. **No audio view** — **built** as `measure_audio` (2 below).
7. **The MCP process outlived a rebuild** — **fixed**. The server stats the executable it
   started from on every call. Once that file has changed (another size or time, or gone
   mid-build), every tool result starts with a note: the tools are the old build's, so tell
   the user and restart the server. An error carries the note too.
   - Rejected: comparing versions with the daemon. The git hash is the same across rebuilds
     of uncommitted work, and what bit was this process being old, whatever the daemon is.
   - Rejected: re-executing itself. The client has initialised the old process, and a new
     one would wait for a handshake that never comes.
   - Tests: `a_rebuilt_binary_is_noticed`, `a_stale_server_says_so_before_the_answer`.

**What moved into kuma**, so the skill's scripts and workarounds shrink, in the report's
order of payoff:

1. **A patch from a file** — **built**. `apply_edits` (and `POST /api/project/patch`) take
   `patch_path`: a JSON Patch array in a file inside the project, which the daemon reads and
   applies as one atomic, revision-checked edit. The answer counts its `ops`. The path is
   relative, or absolute under the project; anything else is refused before it is read.
   `a_patch_is_applied_from_a_file_in_the_project` applies 200 operations as one revision.
   - Not built: a server-side "make these equal". What a storyboard may remove is its own
     to know (its diff removes only entries of its chapter's folder), so the diff stays in
     the storyboard.
   - Not built: `history` / diff-since-revision, still recorded under the loop report.
2. **Measuring audio** — **built**: `measure_audio`, `POST /api/audio/measure`, `kuma
   measure-audio`; a job `cancel_job` can stop, since it is a melt run of the whole length.
   - **How.** The sequence compiles as the preview's audio half graph (`Streams::Audio`,
     checked sample by sample against the full graph), so nothing is baked. melt writes it as
     32-bit float WAV (`presets::AUDIO_ONLY`): float, so a mix over full scale is metered
     rather than clipped. ffmpeg's `ebur128` with `framelog=verbose` then gives every 100 ms
     the momentary and short-term loudness and the true peak. The whole comes from the
     meter's summary. A section's integrated loudness comes from its 400 ms blocks, gated as
     BS.1770 gates them (`kuma-overlay/src/loudness.rs`).
   - **What it returns.** Sections default to the clips that place a sequence, the chapters;
     `sections` names others. `hottest` is the five loudest steps by true peak, at least 2 s
     apart. `silences` are stretches of at least 1 s under the absolute gate (-70 LUFS).
   - **Measured on the explainer** (9½ min, seven chapters): 43 s with the release build,
     430 MB at most. It read -17.3 LUFS, 5.1 LU of range and -1.9 dBTP; the final render's
     file meters -17.3 LUFS, 5.2 LU and -1.9 dBTP. The script it replaces modelled the mix
     within 0.5 LU and could not have seen item 3.
   - Tests: `a_sequence_is_measured_whole_by_chapter_and_where_it_is_silent` (two chapters
     6.0 dB apart, the gap between them found to within 0.15 s), and the parse and gating in
     `loudness.rs`.
   - Not built: a loudness target on render (normalise or limit on the master), still a
     master-bus concept the model does not have.
   - **Found on the way:** a progress callback that panicked hung its job for ever. This
     job's first version overflowed a `u8`; `run_cancellable`'s watcher then waited for a
     `finished` flag the unwinding reader never set, and the scope waited for the watcher. A
     drop guard sets the flag now. `a_panicking_callback_does_not_hang_the_run`.
3. **Glyph coverage in the lint** — **built**. Each face keeps its cmap as code-point ranges
   (`Coverage`, shared between clones). Two warnings, both from `font_findings`:
   - `glyphs_missing` names the characters of each text var (`string`, `text`, the lines of
     `cues`) that none of the overlay's `font` vars' families can set. It checks against the
     union of those families, since which var draws which text is the markup's business, and
     not at all when no family resolved.
   - `cjk_lang` flags kana, hangul or han on a page whose `lang` is not `ja`, `zh` or `ko`,
     and names the language the text suggests.
   - On the explainer's own project there is nothing to report (it had fixed everything by
     hand), and the check takes 3 s for ~400 entries. With one label's fonts switched to
     Inter, `ketsu_label4` is reported showing 五第話.
   - **Decided: no project-level fallback family, for now.** The lint names every
     character, and a `jp` font var in an overlay is two lines. If it is built, the shape is
     `unicode-range`: the fallback's faces declared again under each font var's family,
     restricted to what that family lacks, so `font-family: var(--var-font)` draws kanji
     from it and no overlay changes. It is a project field, so a `PROJECT_VERSION` bump.
     Worth it when a second CJK project asks for it.
4. **`sample_frames` with explicit times and a sheet** — **built**.
   - `times` (up to 32) replaces `t0`/`t1`/`count`. A sample bakes the overlays drawn at
     the frames it renders and nothing else, in frames rather than seconds (`overlay_clips`
     takes the times): frames at 3 s and 400 s bake what those two show and nothing between,
     a range sample stopped baking what falls between its frames, and 41.99 s, which rounds
     to the first frame of a clip starting at 42 s, bakes that clip where a test in seconds
     left it out.
   - `tile` returns the frames as one sheet, each captioned with its time (ffmpeg
     `drawtext`, left off if ffmpeg finds no font). Frames are 480 px wide unless `width`
     says, and `columns` defaults to about square. The MCP tool returns the sheet in place of
     the frames.
   - A sample's frames now render up to four at a time, since each is a melt run that loads
     the whole document, and a frame two times round to renders once.
   - `frames_at_chosen_times_tile_into_one_sheet`. The skill keeps `contact_sheet.py` for a
     rendered file.

**The skill** lost `mixsim.py`, `fontcheck.py`, the three trap rows the fixes removed
(quotes, the one-frame fade, sampling a filed entry) and chunked applying. It points at
`measure_audio`, `validate_project`, `patch_path` and `times`/`tile` instead.

**Better left in the skill:** `reading_audit.py`, which relies on its components' var
names, unless manifests someday declare which vars hold text to be read;
`pixel_footage_template.py`, which is content, not tooling; and `subset_jp_fonts.py`, since
`add_font` of the full collection already gives a complete JP family.

**Also found:** the real-bake tests skip on a machine whose only headless Chrome is
hyperframes' own download, or a Playwright build that lays itself out as
`chrome-headless-shell-linux64/chrome-headless-shell` (1208 and later here), which
`find_playwright_headless_shell` does not know. `KUMA_ALLOW_BROWSER_DOWNLOAD=1` runs them
against hyperframes' own Chrome, the one the daemon's bakes use. Not changed: the browser
path is hashed into every bake key, so finding one where none was found would re-bake every
finished video, and change which Chrome draws it.

## Field report: a pixel-art music video

Six agents made a 90 s pixel-art music video: 21 tracks, 117 clips, 13 overlays drawn as
480×270 canvases scaled up ×4. They worked with a binary from 2026-09-14, eight days older
than the checkout, so the list was checked against the code before anything was recorded.
Its worst item, bakes read at 25 fps whatever the project's rate, had already been fixed
(`force_fps`, 59985a4).

1. **An overlay that opens on an opaque frame lost its alpha for the whole clip** —
   **fixed**. Chrome writes a screenshot with no transparent pixel as an RGB PNG, and
   ffmpeg's image2 demuxer takes the whole sequence's pixel format from its first file, so
   a flash or a wipe that opens full-frame composited as an opaque rectangle to its last
   frame. `mlt_image_format=rgba` on the producer does not help, since the alpha is gone
   before MLT sees the frame. Reproduced with melt: an RGB first frame over purple showed
   the transparent pixels' colour, an RGBA one showed purple. Only the first file decides:
   RGB frames later in an RGBA sequence composite as the opaque frames they are.
   - A bake's first frame is rewritten as RGBA when its header says it has no alpha
     (`first_frame_rgba`), with ffmpeg, pixels unchanged. One frame per bake, so nothing
     is paid for the overlays that already begin transparent.
   - **A cached bake is repaired when it is read**, not re-keyed: bumping `kuma-bake-v5`
     would re-bake every finished video for the few that open opaque. The rewrite is
     scratch (`.tmp-…`) until renamed, since readers may hold the bake.
   - `an_opaque_first_frame_keeps_the_sequence_alpha`: ffprobe reads the sequence as
     `rgba`, for a new bake and for one cached with the frame Chrome wrote.

2. **A clip whose ends fall between frames baked a frame short** — **fixed**. A bake had
   `fps.length(end - start)` frames and the compiler places `frame(end) - frame(start)`:
   0.9 s from 426.0 at 25 fps is 22 frames baked and 23 placed. About a quarter of clips
   timed to the hundredth disagree. The report saw that frame white, which was the missing
   `force_fps`; with it, melt holds the last frame, seeking or playing, so what was left
   was a one-frame freeze.
   - A `BakeRequest` carries the frames its clip is placed on (`clip_frames`, in
     `bake_request`) beside the duration, and bakes that many. The overlay is still told
     its clip's duration, so a document an older kuma baked is the same document.
   - **The key adds the count only when it differs from what the duration rounds to**, so
     only clips between frames re-bake. Snapping the duration to whole frames instead
     would have re-keyed nearly every bake at 29.97: 3.0 s is 90 frames either way, but
     90 frames last 3.003 s.
   - `a_clip_between_frames_bakes_the_frames_it_is_placed_on`, which pins two keys an
     older kuma gave.

3. **`list_blueprints` returned every manifest in full** — **fixed**, in the MCP tool only.
   It lists each blueprint's id, name, description, tags and vars by type, and `id` returns
   one whole manifest. This project's 35 manifests went from 76 KB to 21 KB. Every var's
   default, range, options and description is what the bulk was, and an agent needs them
   for the one or two blueprints it adds, not for picking. The daemon's listing
   (now `GET /api/libraries`) is unchanged: the editor's blueprint browser draws from the manifests.
   `a_blueprint_summary_names_its_vars_by_type`.

**Fixed before the report:** bakes read at 25 fps, `patch_path` for a patch too big to
write inline, `sample_frames` blocking on bakes (now a job), and `kuma compile` leaving
the bakes out.

**Deferred** — true of the current code, and wanted for pixel art or by agents working at
scale rather than for general editing or for a person working with an agent:

- **An overlay cannot distort what is under it.** Blend modes act on the clip; a glitch
  needs the `mlt` escape hatch, whose animation strings are MLT frames, and whose service
  and property names nobody checks. `avfilter.chromashift` rendered black, and
  `avfilter.scroll` keeps state across frames, so it cannot be sampled. A curated set of
  glitch effects in seconds would replace them.
- **Bake cost.** Full-frame PNGs whatever the overlay covers; *Bake and render speed* has
  the measurements. What pixel art asks for, baking at the overlay's own resolution
  (480×270) and scaling up without smoothing, was not measured, and it needs the next
  item. A clip that loops its bake is `bake_period` under *Recorded, not scheduled*.
- **`transform` scales smoothly**, through `qtblend`, which has no filter choice.
- **No 4:4:4 or RGB preset**; every H.264 preset is 4:2:0, so hard pixel edges bleed a pixel of chroma.
- **One clip at a time on a track.** 21 tracks for one video; lanes or stacks would be a
  model change.
- **No limiter or overs warning** (`measure_audio` reports the true peak), audio ins and
  outs on video frames, and no sample rate or channel count from `probe_media`.
- **Smaller:** no batch `add_media`, a `color` var cannot be optional, `sample_frames`
  returns no pixel statistics, no MCP `compile`, `health`'s browser note reads as an
  error, no transform keyframe example in `timeline_guide`, the HTTP API is not documented
  for agents, and nothing compares the binary's commit with the checkout's (`--version`
  has it).

## Timeline usability pass

A round of feedback from using the editor rather than driving it: the strip above the
timeline had grown buttons for things a right-click says better, the panels could not be
sized, and a clip said nothing about what was in it.

**A clip is drawn in two bands, and stays one clip** — adopted. Kdenlive splits a video
file into a video clip and an audio clip on two tracks, which is what lets it draw frames
on one and a waveform on the other. Here a clip is a placement of a file *with* its sound,
and that is what makes it one thing for an agent to move, trim or delete; splitting it
would make every edit two edits and a group to keep them together. So the split is only
drawn: a media clip shows frames along the top and its waveform along the bottom (the whole
height on an audio track), and the model does not change.

**The pictures are the daemon's, made on first sight** — adopted. `GET /api/bin/{id}/peaks.json`
(the loudest sample per 1/100 s, mono, 0–255) and `strip.json` + `strip.jpg` (a frame every
couple of seconds, at most 120, tiled into one JPEG) are made with ffmpeg the first time the
timeline asks and kept in `.kuma/thumbs/` beside the overlay stills, so `cache prune` drops
them with their entry and nothing new has to be taught to it. Each names the file it was
made from, so an entry pointed at another file is made again; one is made at a time, since a
timeline full of new clips asks for all of them at once. A file over two minutes is read
keyframes only — the strip is a sketch, and decoding an hour to draw sixty stamps is the
difference between a second and a minute. Asking for them is looking, not an edit: no
revision, no job. They were not added to the `thumbs` job, which renders overlays and is
asked for; a waveform nobody requested is one you would have to wait for anyway.

**Heights, folds and panel sizes are view state, in `localStorage`** — adopted, as the theme
is. How tall a track is drawn is not something a render or an agent reads, and in the
document it would be an edit, an undo step and a `409` for an agent because someone dragged
a seam. A track's height is keyed by its id (unique across the project), a fold is one
line of kind and name — the minimum Kdenlive also keeps.

**Right-click carries the timeline's actions** — adopted. Split and Marker left the strip:
a clip's right-click splits *at the pointer* (and offers transitions, clipboard, group,
delete), the ruler's adds a marker at the pointer; `S` and `M` still act at the playhead,
and the menus show the key beside the entry so the two stay one idea.

**Transitions are made from the clip that leaves** — adopted. They existed in the model and
the compiler with no way to make one in the editor. "Transition into the next clip" makes a
one-second dissolve, or as long as the handles allow — the one rule about transitions nobody
guesses, so when there is no room the toast says which clip to trim and which end. Kind and
length are the transition's own right-click; a wipe's pattern and softness are left to the
file until someone asks for them in the editor.

**Clips stay butt-joined; the transition draws the overlap** — adopted, after the first
person to use one read two touching clips as "no transition". Kdenlive makes a transition
by overlapping clips on two tracks, so what you see is what renders — and adding one moves
clips, changes the sequence's length and turns "clips on a track never overlap" into "never,
unless a transition covers exactly this overlap", a pair of facts an agent editing JSON
would keep out of step. Here a transition is `{from, to, duration}` on a cut, and the
compiler makes the overlap from the handles (`from` plays on past its out point, `to` starts
before its in point). So the timeline draws those handle frames, ghosted under the hatching —
the incoming clip's left of the cut, the outgoing clip's right of it — and turns the
transition red, with the tail black, when `from` runs out of source: the validator's warning,
shown where it happens.

## Preview bakes run behind the compile

**A preview compile never waits on hyperframes** — adopted, after opening a sequence hung
in a project whose cache had nothing baked: `POST /api/sequence` compiles for the engine,
and that compile baked every overlay of every nested sequence before answering — seconds
each, one after another in the worst case — while every further click queued another
request behind it. The editor looked dead.

The compile now uses the bakes the cache already holds, leaves the missing overlays out of
the picture, and hands them to one background `preview-bake` job, visible in the job queue
like any other. When it ends, the client asks for a reload, exactly as it does after an
edit (`preview.ts`, `watchBakes`), and the overlays appear. An overlay that will not bake
fails that job with its reason, which the editor says once. It is not retried on every
compile, only after an edit or a forced reload. This is the same bargain as before — a
preview bake costs that overlay, never the preview — extended to time: it costs that
overlay *for now*, never the request. Renders and `sample_frames` still bake everything
before they start, because what they produce must be complete.

## Adding media by path

**The bin's "add media by path" button is gone** — adopted. It was the typed-path field
under the bin, then an icon in its toolbar, and its `>_` icon is wanted for an integrated
terminal the toolbar will open. The terminal is the better home for what the field did:
anything a path can say — a file outside the project, a folder of them, a glob — is a
`kuma add-media` away there, and an agent does it over MCP (`add_media`) or the API
(`POST /api/bin`) as before; only the button is gone, not the route.

What it costs: a browser tab now has no way to add media at all — the file picker and
dropped files are the desktop shell's, since only the shell knows a file's path. That is
accepted because the browser tab is the second-class surface (the app is where people
edit), and it lasts until the terminal lands. If a browser-only workflow turns up first,
the answer is the terminal in the browser too, not the field back.

## Field report: a thirteen-minute narrated essay

An agent made a 12:46 essay in French through MCP: ~470 clips over 55 sequences nested three
deep (master → a sequence per chapter → a sequence per paragraph of the script), voice-over
sliced per paragraph, to-camera takes, stills and archive footage, music beds on the master,
two dozen overlay components, a build script generating the project, and a person editing
in the editor between turns. It sent thirty pain points and a playbook. Each point was
checked against the code; what follows is what was done with it. The playbook's
cross-project craft went into the skill (`narration.md` is new; `audio.md` was rewritten;
`footage.md`, `overlays.md`, `storyboard-as-code.md` and `SKILL.md` grew), and nothing
specific to that video did: its colours, fonts, components, house rules and site stay
with it.

### Sound

1. **No master gain or limiter** — **built**, as effects on a sequence (format 8). A
   `Sequence` carries `effects`, and on a sequence only `volume`, `limiter` and `auto_level`
   are allowed (each once; anything else is refused, saying to put it on the clips that place
   it). The master's are the master stage, and because they are in the document the preview
   plays them, `measure_audio` measures after them and `render` renders them — the reason a
   render-time option was turned down.
   - **The root's are filters on its tractor; a nested sequence's are on one playlist per
     placement** spanning the whole tractor (`clip_<id>_seq`), so they keep the sequence's
     clock and each placement its own filter state. Measured: two placements of a limited
     sequence playing at once differ from the two alone and summed by 6e-5 (16-bit
     rounding); with the stage on the shared tractor, by 0.47.
   - **`limiter` is `avfilter.alimiter` with `level=0`**: ffmpeg's default auto level pushed
     the output to 0 dBFS. It holds *sample* peaks (pink noise at limit 0.25 came out at
     exactly −12.0 dBFS and −11.1 dBTP); MLT's avfilter wrapper takes one input and no
     true-peak limiter exists in its set, so the guide says to set the ceiling about a dB
     under the true-peak target. It delays the sound by `attack` (5 ms, 239 samples), and
     `latency=1` does not compensate inside the wrapper, so it is not used.
   - The report's case, measured: a mix at −31.9 LUFS / −17.0 dBTP, master `volume` 7.852
     and `limiter` −2.5 → −14.2 LUFS / −1.7 dBTP in `measure_audio`, and −14.3 / −1.7 in the
     rendered file — what the report's ffmpeg post-pass gave.
   - The inspector shows the open sequence's mix effects when no clip is selected.
   - Tests: `a_limiter_holds_its_ceiling_on_the_master_and_on_each_placement`,
     `a_sequences_effects_are_on_the_root_and_on_each_placement`,
     `a_sequence_carries_only_effects_on_its_mix`; the stage is in the reference project, so
     the half-graph and parallel-frames tests cover it.
   - Open: a `measure_audio` over a range restarts the limiter, so its first 50 ms differ
     from a full render.
2. **No ducking** — **not built**. MLT has no sidechain here: `sidechaincompress` and
   `sidechaingate` need a second input the avfilter wrapper does not give, there are no
   LADSPA plugins, `mix` has no keying, and `audiolevel` writes a frame's level where no
   service reads another track's. The shape that would work is a pre-pass like a bake:
   render the key tracks' sound (as `measure_audio` does), follow its envelope in Rust with
   attack and release, and compile it into `volume` keys on the ducked clip, cached by the
   key subgraph's content (`duck { under: <track>, depth_db, attack, release }`). Until
   then it is keyframes, and the skill gives the numbers that worked.
3. **No auto-level** — **built**: `auto_level { target, window, max_gain, min_gain }`, MLT's
   `dynamic_loudness`, on a clip or a sequence. A source drifting 16 dB over a minute came
   out within 1.6 dB; two renders were byte-identical, four threads matched one, the largest
   gain step at a frame boundary was 0.03 dB. It restarts on a seek and settles in about one
   window (0.7 dB off in the first second, settled by 2 s). `an_auto_level_keeps_a_drifting_source_level`,
   and it is in the reference project.
4. **`measure_audio` could not solo** — **built**: `solo` and `mute` (track ids, nested
   ones too) on the MCP tool, the API and `kuma measure-audio`, applied to the copy that is
   compiled (`jobs::audition`), never to the document. A soloed track plays with all it
   nests; a track that leads to a solo keeps only the clips that lead there; every other
   track on the way is silenced; a sequence holding a solo plays only it wherever it is
   placed, since it is one tractor. Unknown ids, unreachable tracks, overlay tracks, a solo
   the document mutes, an id in both lists and a solo with no unmuted path are refused.
   `a_track_is_heard_alone_wherever_it_is_nested`.
5. **No loudness for a source** and 6. **no silence or onset detection** — **built** as
   `measure_media` (MCP, `POST /api/media/measure` as a cancellable job, `kuma
   measure-media`): integrated, range and true peak, a short-term or momentary `curve`, and
   quiet stretches (`silence_db` −35, `silence_min` 0.15 s by default), whole file or a
   range, in the file's own seconds, in one ffmpeg pass (`ebur128` + `silencedetect`,
   parsed by the existing `loudness.rs`). The curve's step widens to keep about 120 values
   (a 24-minute file: 15 s), at most 1200; at most 500 silences. A silence's end is an onset.
   A 24-minute file takes 19 s, two thirds of it the true peak.
   - **Not stored in `MediaMeta`**: it depends on the range and threshold asked for, costs a
     full decode, and probed metadata in the document is what *Stale probed metadata* wants
     out of it. If it is ever remembered, it is a cache keyed like the bake cache.
   - `a_recording_is_metered_and_its_pauses_found_in_its_own_seconds`,
     `a_source_is_measured_in_its_own_seconds`.
7. **Per-clip mute was invisible** — **fixed**: a muted clip shows a crossed speaker before
   its name, fades its waveform, and its tooltip says the track's M is another thing. `marks
   a clip muted on its own, whose track's M stays off`.

### Transcription

8. **Contiguous word cues, a weak model** — **built**. Cue edges within 0.4 s of a pause
   move onto it (`snap_to_pauses`, on by default; `silence_db` −35, `silence_min` 0.15 s, the names `measure_media` uses), so a
   gap between cues is a real pause: on 150 s of audio whose word boundaries sat 0.3 s past
   each pause, every pause came out within 0.02 s. `model` names a file in the models
   folder or a size (`large-v3`); `health` lists `whisper_models`. The default model is
   unchanged, since making the largest one the default would make every transcript much
   slower without asking. Checked on synthetic audio only: the reach and the pause
   definition come from the report's numbers and want a real French voice-over.
9. **One entry per recording** — **built, on by default**: `split` (60 s) cuts at the best
   pause near every minute (a sentence end preferred), `<id>-1…-n`, each with its own cues
   and `offset`; from a clip, only the pieces it plays, each placed over its stretch. One
   patch, one undo. `replace` overwrites one entry, so it defaults to no split and refuses
   one; so does a reversed clip. The guide's "split it by hand" paragraph is gone.
   `a_long_transcript_has_real_gaps_and_is_cut_into_pieces_of_about_a_minute`.
   - A `language` asked for also sets the new entries' `lang` var (item 23), where their
     folder declares one. A detected language does not: whisper guesses wrong on a short take.

### Timeline and clips

10. **No freeze frame** — **built**: `freeze { t }`, `t` in clip seconds like every
    keyframe. MLT's `freeze` filter held the right frame on a chain, held black on a
    sequence wrapper (it fetches the "original producer") and deadlocked on a still, so the
    compiler builds the clip as a tractor of two tracks: its sound (`hide="video"`) and its
    frame at `t` repeated (`<entry in=F out=F repeat=len>`, `hide="audio"`), the clip's
    filters on the tractor. The local DTD now declares `entry/@repeat`, with the evidence
    beside it. Verified on a grey ramp for a file with `in`, a still, and a sequence placed
    with `in` inside a sequence placed with `in`; the sound is sample-identical; four threads
    match one. A split keeps both halves on the frame. A `t` outside the source is a warning
    and holds the nearest frame. `a_freeze_holds_the_frame_its_clip_shows_at_t`.
11. **No ripple** — **not built**. The report's own answer was its build script, and
    storyboard-as-code is where retiming lives (cuts, not edits); a ripple belongs in the
    editor's UI, which has none yet. Recorded under *Still open*.
12. **Overlay tracks always over video** — **made the rule**. The render stacks tracks in
    document order whatever their kind, so a video track after an overlay track drew over it
    (verified with a bake, top level and nested); but the editor has always put a new video
    track under the first overlay track, and its live preview draws the open sequence's
    overlays above the whole engine picture, so such a stack previewed wrong. The validator
    now refuses a video track after an overlay track. What must sit under a picture draws the
    picture itself: the report's timeline rail becomes one overlay drawing its thumbnails
    and the shrinking still, rather than a rail full of holes over thumbnail clips. No
    migration: no project the editor made has that order.
13. **Overlays cannot use project media** — **answered in the skill, not built**. An
    overlay uses a picture from its own folder; one shared by many can go in
    `overlays/_vendor/` now that it falls through file by file (item 22), at the cost of every
    file there being in every overlay's bake key. A path out of the folder cannot work: the
    bake renders a copy of the folder, the key would not cover the file, and the preview
    refuses `..`. **Rejected**: a `media` var naming a bin entry, staged and hashed like
    fonts. It is a reference into the bin the validator cannot see (it does not load
    manifests), so deleting the picture would silently break every overlay naming it, and
    it would need a format bump or a daemon-side delete check — for what a copy does.
14. **Clip ends against short sources** — **fixed, and a real bug was under the warning**.
    When an entry asks MLT for more frames than its source has, MLT cuts the entry, the lane
    gets shorter and **every later clip on the track slides earlier** (a 10-frame file placed
    for 12 pulled the next clip 2 frames early). The compiler now pads what the source lacks
    with a `<blank>`, on the lane or inside a sequence's wrapper, so those frames show the
    tracks below and are silent and nothing moves. The validator counts in frames, as MLT
    does (`Project::source_frames`, `Clip::source_span`, on `Fps` alone), and warns only
    when a whole frame is missing; the report's 0.366 s sound and the 25.30 s sequence no
    longer warn. `a_clip_past_its_sources_end_leaves_the_clips_after_it_in_place`. Open: the
    dissolve-handle check still compares seconds.
15. **Replaced media kept its old metadata** — **built**, as the explicit correction *Stale
    probed metadata* asked for: `reprobe_media` (MCP), `POST /api/bin/reprobe`, `kuma
    reprobe`, and "Reload from file" on a file entry's menu. One revision-checked, undoable
    patch of what differs (`meta`, and `kind`), nothing when nothing does; a kind change that
    breaks a placement is refused by the validator as any edit is.
    `a_replaced_file_is_probed_again_on_asking_and_only_what_changed_is_written`.
16. **`crop` `radius: 0.5` was not a circle** — **documented**. `qtcrop`'s radius is a
    fraction of *half* the shorter side (1 is a circle on a square), not of the side as the
    model said, and the rectangle is the clip's frame, so a still letterboxed in 16:9 is
    rounded in the empty corners. The doc comment (and so the schema), the guide and the
    inspector say so; the behaviour is unchanged, so finished videos render as they did.
17. **`rotation: -5` had no visible effect** — **fixed, and it changes output**. `qtblend`
    turns about the rect's top-left corner unless `rotate_center` is set, which reads as a
    shift; the editor's live preview turns about the centre. The compiler now writes
    `rotate_center=1` wherever a rotation is ever non-zero, so **a finished video with a
    rotation renders differently on its next render** — the way its preview always showed
    it. `a_rotation_turns_about_the_pictures_centre`.

### Media

18. **SVG rendered blank** — **refused**. ffprobe calls it `svg_pipe` with no duration, so
    the probe filed it as video; as video it rendered an opaque white frame, as an image
    nothing. `add_media` refuses `.svg`/`.svgz` saying how to rasterise it, and the validator
    warns about one already in the bin (a warning, so the project stays editable).
    Rasterising on import was not built: ffmpeg's SVG decoder is optional and Chrome may be
    missing. Noticed: other single-image formats (`bmp_pipe`, `tiff_pipe`) probably probe as
    video too; not checked.
19. **A transparent PNG rendered over black** — **not a bug; documented**. Alpha
    composites over the tracks below; with nothing below, it is the master's black. The
    probe now records `alpha` (from the pix_fmt; not `pal8` PNGs or VP8/9 side alpha), the
    inspector shows it, and the guide says to put a colour under a drawing made for a white
    page.
20. **`add_media` one file per call** — **built**: `paths`, or a folder (its media files by
    extension, `recursive` for subfolders), one edit, ids minted against the project and
    each other, `skipped` with a reason for each file passed over. Adding a folder again adds
    only what is new. A file named outright that cannot be added refuses the whole call. A
    taken default id is now minted free rather than refused. **The editor adds files only**
    (`files_only`): a person dropping a folder is not asking for everything in it, so a
    dropped folder is passed over and said, while a multi-file drop is one edit. Folders stay
    for agents and the CLI.

### Overlays and fonts

21. **`add_font` took ttf/otf only** — **built**: a `.woff`/`.woff2` (decided by its magic,
    not its name) is unwrapped into the `.ttf`/`.otf` it holds, so everything downstream is
    unchanged and no bake key moves. **New dependency `wuff`** (pure Rust, MIT, a port of
    Google's decoder that its README says is byte-identical on google/fonts; brings
    `brotli-decompressor`): no other maintained pure-Rust decoder handles the WOFF2 glyf
    transform, and the alternatives were C++ bindings. Checked against fontTools on Inter and
    a 6886-character Noto Sans JP subset: identical faces. A web font dropped into a font
    folder by hand is still not read (it would duplicate a family that has its `.ttf` too);
    the lint names it.
22. **`overlays/_vendor/` shadowed the library's** — **fixed**: `_vendor/<file>` resolves
    file by file, the overlay's own, then beside it, then the library's, in the bake, the
    lint and the preview alike (`Baker::vendor_file`, `vendor_layers`). The key hashes the
    merged view, which is exactly the old hash with one layer: every blueprint copy keeps its
    key, and keys move only for a hand-made `_vendor/` that lacked library files. A new lint,
    `vendor_shadowed`, names a project file that replaces a library helper with other bytes.
    The append-only rule is untouched: the library still serves every overlay that does not
    shadow it, and a shadowing copy is hashed into its own keys.
23. **Page language per folder** — **built**: a `lang` var type (a BCP 47 shape, or empty
    for the page's own), at most one per manifest, written by the injection to `<html lang>`
    and read by the `cjk_lang` check. `title`, `title-subtitle` and `subtitles` declare one;
    no existing key moves (no manifest could declare one before). A real bake turns a
    `:lang(ja)` rule red only with the injection.
24. **Glyph warnings ignored bundled fonts** — **fixed**: `@font-face` rules in the
    overlay's markup and the stylesheets it links (its own or `_vendor/`) are read for
    coverage; if any rule's source cannot be read, the check says nothing rather than
    claiming the text cannot be set. An overlay with bundled faces and no `font` var is now
    checked against them.

### Tools and workflow

25. **`render` "stopped waiting" at 120 s** — **explained, and made robust**. It is Claude
    Code's auto-background for MCP calls (`getMcpAutoBackgroundMs`, 120000, overridable on
    the client by `CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS`), not rmcp, reqwest or kuma: the call
    is moved to the background and finishes there. A separate idle limit (30 min for stdio)
    *is* reset by progress, so the waiting tools now send MCP progress notifications (the
    job's percent and message, a heartbeat every 20 s) when the call carries a token; an
    unfinished job comes back with `next`, and `job_status` takes `wait_seconds` (and lists
    jobs without an id). `bake_overlay` and `prune_cache` could have hit the idle limit
    before. `a_wait_reports_progress_that_only_rises`, `an_unfinished_job_says_how_to_resume`.
26. **The CLI needed `KUMA_REPO`** — **fixed**: after the flag, the environment and the
    executable's and working directory's ancestors, it reads `KUMA_REPO` from the `.mcp.json`
    beside the project, then the source tree it was built from while that still holds
    `node_modules/hyperframes`. `kuma doctor` says which. `the_repo_root_is_found_in_order`.
27. **`kuma sample` had no "without overlays"** — **built**: `--no-overlays`.
28. **No merge between the editor and a script** — **built, the canonical form**:
    `kuma_core::project_text` is now the one writer of a project file (the daemon's save and
    `kuma init` use it), and `kuma canonical` / `POST /api/project/canonical` put any
    document in that form. A "generated" marker on entries was **rejected**: a person's edits
    land on generated entries, so provenance cannot say what to keep; the merge a script
    needs is three-way against its own last output, which needs no model change.
29. **Nothing listed unused entries** — **built**: `unused_entries` (MCP), `GET
    /api/bin/unused`, `kuma unused`: entries no clip places, and entries placed only in
    sequences the master never reaches. Folders, the master and parents are never listed.
30. **Samples were full size by default** — **changed** in the MCP tool: several untiled
    frames are 480 px each, like a sheet's; one frame stays 960. Tiling by default was turned
    down: it would change the result's shape by the frame count.

**Test status when this was merged:** everything passes except, in this container,
`a_preset_whose_encoder_is_missing_cannot_be_tried` (its melt does not name a missing
encoder), `renders_reference_project_with_melt` ("melt reported no progress"), the UI's
`the render queue` (which waits for the same missing progress) and `titles from the bin`'s
font picker, all of which fail the same way on the commit before this work.

## Den and power: the editor around the agent

The editor was redesigned from a design handoff (a written spec and a mock-up, not kept in
the repository) around the agent that edits beside you over MCP. Two modes over
one set of panels: **power**, every panel docked, styled as an IDE (a rail of letters, ⌘K, a
status line); and **den**, the frame full-bleed with what the agent did and where it looked
on it, and panels summoned over it.

**A panel is a module; the container is view state** — adopted. `panelhost.ts` holds the
panels (bin, blueprints, fonts, markers, history, render queue, inspector, timeline, agent) as
elements that move between containers — a dock slot, the floating layer, the parking lot —
and are never rebuilt, so their subscriptions and scroll positions live on. A panel never
knows where it is. Mode, which panels are summoned and where they float are `localStorage`,
per mode, beside the theme: a layout is not an edit and no agent or render reads it.

**Power is a dock, not slots** — adopted, superseding the first cut, which docked the side
panels, the inspector and the timeline into three fixed slots of a grid (with the rail choosing
which side panel the side slot showed). Power is now a tree (`ui/src/dock.ts`) of **splits**
(a row or a column) and **groups** (panels as tabs, one in front), with the frame as the one
leaf that is not a panel and cannot be closed. Dragging a tab onto a group's middle joins it;
onto an edge of a group, of the frame or of the whole dock splits the space there; off the
dock it floats; past the window's edge it gets a window of its own. A floating panel dragged
onto the dock docks. Closing a panel remembers its group, so its letter puts it back there,
or where its kind lives when that group has gone.

Sizes are pixels along the parent's axis. In the split that holds the frame, the frame's
branch takes what the others leave, so a sidebar keeps its width as the window grows; in a
split without it, children share in proportion to their sizes, so a group dropped under
another never ends up with nothing (the first draft gave the space left over to the last
child, which was the new group, which was zero). Kept sizes are preferences, not minimums:
when the space runs short every group gives.

The dock is drawn by **reconciling**, not rebuilding: every split and group keeps its element
by id, and an element is moved only when it is out of place. Re-inserting even the same node
where it already is detaches it, and an iframe that leaves the document reloads — the frame
is full of them. The frame's containers are drawn before the preview mounts for the same
reason. A drop that moves the frame does reload its overlays, once, which was judged an
acceptable price for a layout change. The bin and the blueprints became two instances of one
panel class rather than two views of one element, since two panels in two groups can both be
on screen.

**Moving panels is an option, off by default** — adopted, at the user's asking. A dock that
rearranges on any drag of a tab rearranges on an accidental one too, and most sessions want
power's layout as it is. So the dock is locked until the padlock at the foot of the rail (⌘K's
*Movable panels*, a tab's right-click) unlocks it: locked, a tab only switches, the seams
still resize, × and the drop targets are gone, and a floating panel cannot dock. The choice is
view state, beside the arrangement it protects.

**Den does not move the frame** — adopted, against the obvious implementation. Moving
`#stages` into den's own container would reparent the overlay iframes, and an iframe that
leaves the document reloads. Den is a class: the power chrome is hidden, the centre takes the
window, and den's HUD and rail are drawn over it. Switching modes reloads nothing.

**A panel's window is the same page** — adopted. `?panel=<id>` boots the editor with that
panel alone; a browser opens it with `window.open`, the shell with a frameless
`BrowserWindow` through the bridge (`openPanel`), which closes with its editor and is not a
child window, so it can go to another screen. Each window has its own store; `viewsync.ts`
sends the view state panels read (selection, playhead, open sequence and tabs, zoom) over a
`BroadcastChannel`, and a command the panel's window does not have — play, reload — is run
by the editor window. The document is never synced: every window reads it from the daemon.
A panel's window says nothing until the editor window has told it where things are, or its
defaults would overwrite the editor's selection and playhead.

**Letters are commands** — adopted. `B I T A H M R` are `panel.<id>` commands and `P` is
"marker at playhead", so the rail, den's keys, ⌘K and the shell's menus reach a panel one way,
and ⌘K is the registry rather than a second list. Two keys moved to make room: **auto-key**
is `Shift+R` (R is the render queue's letter; still R for record), and **`M`** shows the markers
rather than opening the marker dialog — a comment is `P` and an inline field in the markers panel;
the ruler's right-click and a flag's double-click still open the dialog. The backquote
switches modes. Undo, redo, the theme, the shortcut list and the sequence picker left the top
bar: they are commands, so ⌘K and the keys have them, and a sequence opens from the bin (or
⌘K's *Open sequence*).

**The agent's activity is reported by the MCP server, not inferred** — adopted. The UI used
to see only the patches an agent landed. Now the daemon keeps every tool call `kuma mcp`
serves (`crate::activity`), with its arguments trimmed and its result reduced to what the
editor draws: a lint verdict, an edit's revision, a sample's frames and rect. The bear's
states, the status line and den's viewfinder are read off that feed (`ui/src/agent.ts`), with
a clock for "asleep after a minute": what the agent was told it is doing, never a model of it.

**A call's record is the daemon's, and follows its job** — adopted, superseding the first
cut, in which `kuma mcp` reported each call as it started and as it ended. That left records
`running` for good whenever the end never came — the client cancelled the call (rmcp drops
it before the end is sent), `kuma mcp` died, the report was lost, or the start's one-second
wait for its id timed out after the daemon had recorded it — and the bear never slept; and
every call waited up to a second on bookkeeping before it ran. The daemon runs every long
call's work anyway, as a job, so the record now lives there: a call that starts a job stamps
the job's request (`call`, kept as the job's `asked_by`), the record starts when the job is
created and ends where every job ends (`jobs::spawn_inner`: done, failed, cancelled — a panic
counts as failed), and a call the agent abandons leaves a job, and a record, that truly is
still running. Every other call is quick and is reported once, after it has answered, as an
already-finished record; one cancelled midway is not reported at all. Nothing is sent before
a call runs, so there is nothing left for anyone to finish. Rejected: a timeout that
marks old running records failed (a long render would be called failed while it encodes)
and a heartbeat from `kuma mcp` (it would still lie about a job whose call was abandoned).
An old `kuma mcp` speaking start/end is refused (422) and only loses its feed entries.

**The stamp is every job's; the record is the agent's.** A job's request says who asked the
way an edit does — an `origin`, `ui: …` from the editor, `cli: …` from the command line,
`mcp: <tool>` from `kuma mcp` (which also adds its `call`) — and the job keeps it as
`asked_by: {author, origin, tool, client}`, the author read off the origin by the same
`history::author` an edit's is, so the queue can say whose render it is whoever asked. The
activity feed follows only a job whose author is `agent`: whether a record opens is decided
by who asked, not by whether a `call` came along, so an agent's origin without a call is
still followed (under the job's kind) and the editor's job never is. A request with neither
is `asked_by: null`, as an old client's always was. `kuma mcp` stamps `mcp`, not `claude`:
the origin names the surface that sent it, as `ui` and `cli` do, and the client behind it
is `call.client`; `claude` was dropped pre-release, so an older `kuma mcp`'s edits read as
`other`.

**History is the daemon's undo stack with authors** — adopted. Every revision the daemon
makes, and every patch it refuses, is an entry recorded where it happens (under the edit
lock), with its author from the origin (`ui` is you, `mcp` the agent; an undo's is whoever
asked, which the undo endpoint now takes), the clips and entries it touched and the fields it
changed. Fields in the inspector are no longer meant to be coloured when they change: the
inspector ends with that thing's history, which says what changed, when, and who. **⟲
restores** a revision as one new, validated, undoable edit (a whole-document replace through
the ordinary patch path), so going back is never destructive. All of it is session state,
like the undo stack it extends: gone when the daemon stops. The documents both keep are
compact JSON, one shared copy per revision, parsed only when someone goes back: typed, the
200 snapshots and 200 undo steps of a 300-clip project with a long transcript held half a
gigabyte, and parsing a snapshot proved cheaper than the two copies an undo made of a typed one.

**One name, marker; a marker says who left it, and done-ness is not in the document** —
adopted, revising an earlier "a pin is a marker with a comment". That entry kept the format
unchanged and called a labelled marker a *pin* on the agent's side (`list_pins`, `/api/pins`,
`apply_edits`' `pins`) while the editor and the document said marker — two names for one
thing. And the agent leaves markers of its own (a TODO, a moment to review, a zone's two
edges), which came back to it from `list_pins` as feedback it was meant to answer. Now it is
**marker** everywhere (`list_markers`, `GET /api/markers`, `POST /api/markers/done`, the
`markers` event, `apply_edits`' and the patch body's `answers`, a history entry's `answers`),
with no aliases for the old names, and a marker carries `origin`: the head of the origin of
the edit that added it (`ui`, `mcp`, `cli`…), which is what tells a request from the agent's
own note. That is a format change, so `PROJECT_VERSION` went 8 → 9 with an upgrade step that
changes nothing: the bump is only so that an older kuma refuses a v9 file instead of loading it
and dropping the origins when it saves. A marker without one is an older file's, and reads as a
person's, which every older marker was.

Clients do not write `origin`: **the daemon stamps it** in the edit path, as an edit (a patch, or
work composed under the edit lock) lands and before it is saved, so the stamped document is the
one on disk and the one the history keeps. Every marker of the new document without an origin
takes that of the marker at the same time (to the millisecond) of the same sequence before the
edit, if there was one — a client that writes the whole `markers` array back without origins
re-attributes nothing, and an older marker stays unattributed rather than becoming whoever
edited next — or else the edit's own (`ui` when it has none, the editor's default). A marker
that has one keeps it, so editing someone else's marker never makes it yours. Undo, redo and
restore put documents back as they were and stamp nothing. The list then says, per marker,
`author` (as an edit's author: `user`, `agent`, `other`) and `waiting` — a label, not the
agent's, not answered — which is what the editor counts and the agent reads as asked of it.

Done-ness stays session state. A marker's id is `<sequence>@<t to the millisecond>`, since the
format has no marker ids; it is done when an edit names it in `answers` or you tick it — kept
by the daemon for the session, and the latest of an answer, a tick and an untick wins. Writing
"done" into the marker (its colour, say) was rejected: it would make answering a comment an
edit of the note, and an agent's undo would reopen it. The costs were known: moving a marker
changes its id, and a restart forgot which were answered. Both have been dealt with since.

**The answers outlive the daemon** — adopted, revising the last cost above: a person ticked
markers, restarted, and found them waiting again. The answers are now kept in a file beside
the document rather than in it, `.kuma/answers/<project file name>` (projects may share a
folder), written atomically on every answer, tick and untick, and read when the daemon
starts. It is in `.kuma/` but is not cache: no prune touches it, since nothing makes it
again. Asked again whether `done` should go into the marker itself, the answer was the same
as before, for the same reason (a tick would be an undoable edit, and an agent's undo would
reopen what it answered). An answer goes with its marker: it follows one that is moved (see
*Masks, markers, transcriptions and moved projects*), and when an edit, undo or redo deletes the marker its
answer is dropped and the file rewritten, so a marker put later at the same moment starts unanswered instead of inheriting
a stale tick, and an answer a file kept for a marker gone since is dropped as it is read.
The cost: undoing a deletion brings the marker back unanswered.

**The markers panel lists what the agent reads** — adopted. The panel listed the open
sequence's markers only, while `list_markers` gives the agent every sequence's. On a master
that nests its acts, a person's comments inside the acts were invisible from the master and
taken for deleted, while the agent kept reading them as waiting. Now the panel lists the
open sequence's markers first, then every other sequence's under its name, in the daemon's
order; a click on one opens its sequence at its moment, its ✕ removes it from the sequence
it is on, and the rail's `m` has its dot for a comment waiting anywhere. The timeline, the
den's rail and ⌘K still show the open sequence's only: they are places on this timeline, and
a nested sequence's time is not this one's. Drawing a nested marker on the master's ruler,
at each placement of its sequence, was rejected for now: a sequence placed twice, or cut
inside its placement, gives one marker several moments or none.

**Fonts are bundled** — adopted. JetBrains Mono (chrome), IBM Plex Sans (sentences people and
agents wrote) and Silkscreen (labels, the rail's letters, the wordmark) are woff2 files under
`ui/src/fonts/` with their OFL licences, latin only: nothing is fetched at runtime.

**The launcher wears the editor's files, not a copy of them** — adopted. The desktop shell's
launcher page (`app/launcher/`) had its own palette, kept "in step" by hand, and it had already
drifted. Now `app/scripts/copy-assets.mjs` copies `themes.css`, `fonts.css`, `chrome.css` (the
faces, the scrollbars, the top bar and the status line, which the editor's `style.css` imports
too), the fonts and the bear from `ui/src` into `dist/launcher` at build time. The page is the
editor's shapes: the top bar with the bear and the wordmark, square corners, pixel-face labels,
the orange status line saying which `kuma` it will run. It always shows the default theme — the theme you picked
is the editor's view state, in another origin's storage.

Still open here: the render queue cannot say a render was "asked by kuma" (a job does not
record who asked for it); the agent panel's thumbnails are the sample's own PNGs, so a pruned
cache leaves them blank; a marker that is dragged starts over unanswered (its id is where it is).

## Field report: a fifty-two-minute generated course

A 52-minute narrated course (98 scenes, a sequence each, one master) built entirely by an
agent as code. It used no blueprint: one overlay folder held a data-driven engine
(`engine.js`, ~1200 lines) and each scene was one overlay clip for its whole length, its
content a JSON spec in one var. Its pain points were read against the code; three were
kuma's and are fixed here, the rest is listed as open.

- **A sample bakes what its frames show, in nested sequences too.** `overlay_clips` narrowed
  the sampled sequence to the times asked for and kept every overlay of the sequences it
  nests, on the grounds that a nested sequence has its own time and may be placed twice.
  With a sequence per scene, twelve frames of the master queued a bake of the whole video.
  The sampled frames are now followed through each placement (`in` + offset, per placement,
  a sequence placed twice showing what either shows). Two cases keep more than the span: a
  dissolve reads past the placement's edge (padded by the transition's whole length, so the
  compiler's half-and-half rule is not repeated here), and a `freeze` holds the one frame
  `Project::held_frame` names. Safe because a sample compiles with
  `UnbakedPolicy::Skip`.
- **`sample` and `bake` jobs can be cancelled**, and a cancel kills the renderers already
  running (`Baker::bake_keyed` takes the flag and runs hyperframes through melt's
  `run_cancellable`) rather than only starting no more. Before, the one way out was `pkill`,
  after which the job started its next bake.
- **The lint reads the scripts an overlay links to.** It read inline `<script>` bodies
  only, so an engine in a file needed an inline stub to "register" the timeline and
  "read" its vars, and a `Date.now()` in that file went unseen. `_vendor/` stays exempt
  (it counts toward a var being used, never toward a fault), so a library that calls
  `Date.now` to no effect goes there, in the overlay's own `_vendor/` if nowhere else.

- **A bake says what its page threw, and when it drew nothing.** hyperframes exits 0
  when a script on the page throws, and the frames come out transparent: the report's
  first day went on that. It does print the error (`[Browser:PAGEERROR] …` on stderr,
  `--quiet` or not; measured on 0.8.37 with a page that throws after registering its
  timeline: exit 0, every frame written), and kuma was reading that stream and dropping
  it. A bake now keeps those lines (`page_errors`) and whether every frame is transparent
  (`blank`: the first frame decoded once by ffmpeg, the rest compared to it as bytes) in
  its `done.json`. `bake_clips` turns them into one warning per bake, on the entry, naming
  its clips, and a render, a sample and a bake carry them as `warnings`. Warnings, not
  failures: an entry with nothing to show is legal, and failing on a page error would
  break finished videos over a harmless one. Bakes cached before this carry neither; the
  key did not change, so nothing re-bakes.
- **The `bake` job answers `baked` (a count) and `warnings`**, no longer every clip's
  resource path: on a whole project that was some seven thousand tokens nobody read.

- **`onFrames(spans, fn)` beside `onFrame`.** hyperframes reuses a frame only outside
  every tween's interval, and `onFrame` is one tween over the whole clip, so an overlay
  driven by it never had a frame reused; the report rebuilt that by hand, registering a
  tween per run of changing frames. `onFrames` is that as a helper: a tween per span, the
  function called once for `t = 0`. Measured on 0.8.37, a 3 s clip that moves in two
  spans: 58 of 90 frames reused, output byte-identical to `onFrame`'s. The spans are a
  promise the renderer checks (it screenshots a sample of each run and gives the reuse up
  on a mismatch), so a wrong span costs time, never a wrong frame. A `<canvas>` on the
  page makes hyperframes rule reuse out, so `kumaCanvas` takes no spans. Two things to
  know: GSAP reads a tween's start from the target's getter whatever `fromTo` is told, so
  each span has a clock of its own; and adding to `kuma.js` changes every bake key, as
  any `_vendor/` change does, so each project re-bakes once, to the same pixels.

- **`kuma diff`.** Every video built as code wrote the same script: its project against
  the stored one, as a patch. This one compared subsets, because it did not know the
  stored form, and still met phantom differences. The diff is now kuma's
  (`kuma_core::diff`, `kuma diff <file>`): both sides in the stored form, `json_patch::diff`
  between them, the live `revision` and any `meta` the script does not give kept, entries
  the script lacks removed unless `--keep`. Tried on that project: 0 ops against itself,
  and three for three changes made to a copy written without its defaults and metas. A
  CLI command and not an MCP tool, since what calls it is a build script; it reads the
  file the daemon saves on every edit. Array changes are sent index by index, so a clip
  inserted mid-track rewrites those after it: larger than it need be, never wrong.

## Colour grading

**A grade is one `avfilter.lut3d` over a LUT kuma computes** — adopted, format version 11.
`kuma_core::grade` says what each step does to a colour; the compiler samples the whole
grade on a 33³ grid into `<cache>/luts/<hash>.cube` (`luts.rs`), named by a hash of the
settings and of every file it reads, so equal grades share a file and a changed one is a new
path, which is what reloads the preview. One table means one rounding, kuma's maths on every
machine, and preview, samples and render on one path. Rejected: a stock MLT filter per
control (each rounds and may convert YUV↔RGB, so five controls band, and what "temperature"
means is whichever filter was picked), and a colour engine of kuma's own (a second renderer,
which breaks "what you sample is what renders").

The maths is **append-only in behaviour**, like `_vendor/`: tests pin values computed apart
from the code, and a new behaviour is a new field, neutral when left out. A grade is SDR:
exposure and white balance act on light (BT.1886 decoded and re-encoded), the rest on the
displayed signal, all clamped to 0..1. Steps added since — tonal ranges, vibrance, per-channel
curves, hue/luma/saturation curves (hue as the vectorscope's angle, in Rec. 709 Y'CbCr, so a
grey has nothing to move) — are each skipped while neutral, so older grades compute the same
table. Not done: an HSL qualifier; the hue curves cover most of its use.

**The editor's curve is a pinned copy of the compiler's** (`ui/src/curve.ts`, `grade.rs`):
the curve field needs it every frame of a drag, and both sides pin the same values. Colour
fields are kuma's own picker, since `<input type="color">` drops alpha.

**`measure_color` answers in the grade's own units, and a match is solved** — adopted. A
region's `exposure` is stops from mid grey and its `balance` the `temperature`/`tint` that
would make a grey its colour, so two shots compare as numbers. A match measures the clip
without its grade (a copy of the document, never stored), solves exposure, temperature and
tint through the whole grade, and answers the patch; the rest of the grade is the look and
stays. The reference is neutral, a colour, or a region elsewhere in the video. Overlays are
left out of a measurement by default.

**Before and after** — `sample_frames` and `measure_color` take `before`: the document at an
earlier revision (from the history), or the current one `without` some effects. Both
versions go through the same compile and melt, so the pair differs only by the edit.

**The grade previews live while dragged** — the daemon renders the frame without that effect
(a `before` version) and serves the grade as a 33³ byte table (`/api/grade/table`); the
browser applies it with WebGL, through the effect's mask. The picture is the compiler's, not
a client copy of it. It covers the whole frame, so a clip that does not fill it previews
wrong until the edit lands. **Scopes** count the preview's own pixels in the browser, so they
follow a drag; `measure_color` stays the agent's.

**A camera log is a file** — `logs/<id>.json`, found in the libraries and then the project's
own `logs/` (which wins), as fonts are; the grade's `log` names it. A file holds the maker's
decode curve as pieces of the shapes makers publish (linear, log, power, constant, each
`below`/`upto` a bound) and the gamut's primaries, citing the maker's document — or names the
maker's `.cube` when only that is published (DJI's D-Log M), which the grade then takes as its
input. Adding a camera is adding a file. Conversion: decode to scene light, gamut to Rec. 709
(SMPTE RP 177), tone map with ITU-R BT.2390's EETF on max(R, G, B) (peak capped at 4000 nits
so the knee stays above mid grey), bring out-of-gamut colours in towards their luminance
(kuma's own step), encode. A grade takes `log` or `input_lut`, not both. Open: exposure
before the tone map, which would recover more highlight on log footage.

**A `mask` is a field of the effect it limits** — `grade`, `color` and `blur` take
`mask: {shape, x, y, w, h, rotation, feather, invert, keyframes}`, the rectangle in the same
composition pixels as `region`. The compiler wraps the effect's filter in `mask_start`
(`rotoscoping`, the shape as a spline, feathered) and `mask_apply` (`qtblend`) — MLT core and
Qt, since frei0r is not in every build. Rejected: a mask effect governing the ones after it
(an edit can break the pair), and a mask holding a nested effect list. A clip keeps one effect
of each kind over its whole picture and any number masked, each a window. A mask is not in
the LUT. Its keys move it in straight lines, which is all `rotoscoping` does, so they take no
`ease`.

**Keys move a grade's light; the rest holds** — a LUT cannot move, but the light step is a
gain per channel, on light and so on display values. A keyed grade compiles to its input LUT,
an animated `avfilter.colorchannelmixer`, then the rest as a LUT (`Grade::keyed_parts`). The
parts round and clip between them, and MLT interpolates gains rather than stops (half way
from 0 to 2 EV is about 1.1). A match on a keyed grade answers a key. Rejected: blending two
LUTs over time (no MLT filter does it) and a LUT per frame.

**A grade on the source** — a video or image bin entry carries `effects` (a `grade`, still
and whole-picture), applied before every placement's own: a camera log is a fact about the
file. `volume` on the entry is the precedent. Looking at an entry on its own is the subject
pipeline below, not done.

## Sound recorded apart: syncing a mic, and a mic's chain on its entry

Asked for by a person who films with a Lumix, records the voice on a wireless Boya mic, lined
the two up outside kuma (`align-videos-by-sound`) and cleaned the mic with two Audacity macros.
Only what the macros do was kept: peak normalize, DC removal, high-pass 80 Hz 12 dB/oct, then
-20 LUFS (dual mono) and a limiter at -2 dB, 1 ms lookahead, 20 ms release. The loudness gain
replaces the peak normalize and the high-pass removes DC, so the chain is a high-pass, a
measured gain and a limiter. Version 12.

**Sync by cross-correlation, in kuma** — adopted (`kuma_overlay::sync`, `sound::sync`). Both
sounds go to mono at 4 kHz, high-passed at 100 Hz (rumble and hum are in both whatever the
offset), and are correlated through an FFT. On eleven real takes of one to two minutes the
offset is to 0.3 ms, the clocks drift under a millisecond a take, matched pairs score 2.6–5 and
unrelated ones about 1.03, so 1.5 is the refusal line. `align-videos-by-sound` was **46–50 ms
early** on every take (its fingerprint's hop), more than a frame at 25 fps. The rate halves for
long recordings so the FFT stays near `2^23` floats.
- *No FFT crate*: a forty-line radix-2 transform with a DFT test, not a dependency for one use.
- *The result is one edit* (`apply_built`): the mic under the camera clip, the clip muted, both
  one `group`, which already means "move and cut together". A nested sequence per take was
  rejected: it would hide the mic from the timeline the agent edits by transcript.
- *Frame rounding stays*: a clip's `in` is frames, so up to half a frame is left (`error_ms`).
  An `adelay` for the remainder would make it exact; not done, it is below what is noticed.

**A mic's chain on its bin entry** — adopted, on the grade's precedent: a recording's treatment
is a fact about the file. A sound file's entry takes `high_pass`, `eq`, `compressor`, a still
`volume` and `limiter` (`Effect::fits_a_source_sound`); not `mlt` (opaque), fades (a placement's
edges) or `auto_level` (follows the placement). The new kinds are ffmpeg's `highpass`,
`equalizer` (peaking, octave widths) and `acompressor`; a sequence's mix takes them too. A
placement compiles in **two stages**, each with its own gain: the entry's effects with the
entry's `volume` (`clip_<id>_entry…` filters), then the clip's with the clip's. Before, an
entry's volume was multiplied into the clip's fader, so where it acted depended on the clip
(after a clip's limiter, say). Keeping that path for entries without a chain was tried and
dropped: two rules for one field. The cost is one `volume` filter where an entry's volume is
not 1; the sound changes only where a clip's `volume` came after a nonlinear effect, which is
the fix.

**Where the entry's gain acts** — the first cut ran it before the whole chain, which is wrong
with a compressor: `acompressor` answered a dB of input with 0.3 dB, so normalising needed about
3 dB per dB and lifted the hiss three times as fast as the voice. Rejected: a gain field of its
own, and a fixed "after everything but the limiter". Adopted: the entry's `volume` folds into
the chain's `volume` effect wherever it sits, as a clip's does, and acts first when there is
none. The compressor then sees the recording as it is and the gain is its makeup.

**Normalisation is measured, then written** — `normalize_audio` renders the entry alone through
its chain on a timeline never stored and sets `volume` by secant, up to six passes, within
0.05 LU. A target the chain cannot reach (a limiter after the gain) is refused rather than
answered with +56 dB. Rejected: `loudnorm` or `auto_level`, which ride the level rather than set
it. MLT carries float between filters (+12 dB, an EQ, -12 dB gives the input back), so a gain
over full scale reaches the limiter unclipped.

**Not in kuma: denoising.** `avfilter.arnndn` and `avfilter.afftdn` both fail in MLT's avfilter
wrapper ("Unexpected return format"). It stays outside, or becomes derived media made by a job
like a proxy — open.

The person's presets are in their library (`mat-voix`, `mat-boya-solocast`, its EQ fitted to six
bands within 1.1 dB of their takes); the starter library gained a generic `voice-finish`.

## Field report: four Shorts cut from a long video

Four 9:16 Shorts built by an agent as code from a 16:9 video's material, with the person
adjusting fades, mutes and the music in the editor between builds and leaving markers.
Its pain points were read against the code; two were kuma's and are fixed here.

- **`kuma diff --base`: a rebuild no longer undoes the editor.** The builder described the
  whole project, and the two-way diff made the project exactly that: one patch put back
  the person's fades, music and muted tracks, and would have emptied the markers. Only the
  revision jump showed it. The history is session state and the diff runs without a
  daemon; the script's previous document is a base that always exists. So the diff takes it
  and merges three ways (`kuma_core::diff`): what the script changed since the base is
  sent, what someone else changed stays, and where both changed one value the editor's
  stays and stderr lists the path. Tracks and clips are matched by id, markers by time,
  so a moved clip or an added marker is one change, not an index shift. Without a base it is the old
  diff, which now says how many markers it would remove.

  Weighed and not done: **markers in a file of their own**, beside the answers. It protects
  markers only; the fades and mutes were lost the same way. A marker is part of the cut someone reviews: adding one is an undoable
  edit, an agent's `apply_edits` adds its notes in the same atomic patch as the change
  they explain, and the project file carries its comments when it is copied. Moving them
  out would trade all three for a problem the base solves in general.

- **An overlay far shorter than it is made for is a warning.** Merging two text tracks,
  the agent's "the neighbour wins" rule cut source captions to 0.1–0.3 s, which baked
  fully transparent and was found after the render. `validate` now warns when an overlay
  clip is under a quarter of its manifest's `duration_default`, at most half a second, so
  an overlay made to be short (a flash) says nothing.

Read and left as they are:

- *An overlay ignores `in`*: it does not, it refuses one (`in applies only to video, audio
  and sequence entries`), and a split leaves both halves at their start. An overlay lasts
  as long as its clip; continuing one across a cut would need a length of its own on the
  clip, and is open.
- *One orientation per project*, and *one MCP server per project*: still so. Portrait is
  `width`/`height` by decision; a sequence of its own size would need nested scaling and
  is open. An MCP server that attaches to a daemon on another port is the cheaper half.
- *Progress lines before the CLI's JSON*: they are on stderr; the script merged the
  streams.
- *`measure-media --path` refuses a file outside the project*: kept, as for every path
  the daemon reads.

## Field report: the edit loop agents built around MCP

Raised as "MCP is a bad tool for kuma: the agent has to chain several tools". How
agents used it, on a short trailer and on a long video with its Shorts, is narrower than the
complaint. kuma's MCP calls were a minority of their tool calls (about a third), and chains of
small kuma verbs were rare. Three things were the cost:

1. **Editing went around the MCP, through the CLI** — **built: `apply_plan`**. Past the first
   blueprint neither agent wrote a patch by hand. Both kept the video in a script writing the
   whole document, ran `kuma diff` from the shell and sent the result with `apply_edits`'
   `patch_path`, carrying the revision between the two by hand. `get_project` was never called:
   the agents read the file off disk. Each change was a `str.replace` on the script, a build, a
   diff and an apply: two surfaces for one edit, joined by a file and a revision.

   `plans::apply` is that loop as one call (`apply_plan`, `kuma apply`, `POST
   /api/project/plan`). It diffs under the edit lock, so an edit landing between read and write
   is merged rather than refused or overwritten, and three-way against the plan last applied
   from that path, which kuma keeps in `.kuma/plans/` (never pruned, like `.kuma/answers/`), so
   the script keeps no base and the storyboard reference's post-apply `cp` is gone. A plan with
   nothing to change makes no revision: that is the new "0 ops". The base kept is the plan
   except where `kept` held the editor's value, which keeps the old base's
   (`Diff::next_base`): storing the plan whole, as first built, made a conflict vanish on the
   next apply, which then answered 0 ops while the two still differed — found by running it.
   `a_plan_is_applied_and_the_next_keeps_the_editors_changes`,
   `a_dry_run_and_a_refused_plan_change_nothing`.

2. **Long jobs were polled** — **built: `kuma wait`; the skill says to use the shell**. 66
   `job_status` calls, about 1 h 50 of waiting; one 32-minute transcription took 18 calls.
   Claude Code backgrounds an MCP call past 120 s (item 25 of an earlier report), hence
   `next`'s "about 100": a client limit no tool can lift, and the shell has none. The CLI
   already ran jobs on the daemon (`on_daemon`), so a background shell command ends in one
   notification, and `kuma wait <id>` does the same for a job an MCP tool started.

   The shell used to stamp an agent's work `cli: …`, author `other`: its jobs opened no
   activity record and its markers were not its own, so `list_markers` could hand them back
   as someone's requests. The CLI now stamps `agent: cli <command>` when `CLAUDECODE` is set,
   which Claude Code puts in its shells. A person's command through Claude Code's `!` prefix
   then counts as the agent's: the price of not adding a flag every agent would forget.

3. **Batches were made one call at a time** — **half built: `sample_frames` with
   `entries`**. 30 `import_overlay` and 34 `sample_frames` calls to prototype three variants of
   each overlay, one import and one sample per variant; `add_blueprint` ten times for the
   Shorts; `render` four. A plan covers the adding; looking at the variants is now one call, a
   sheet with a row per entry, each sampled exactly as `overlay` samples one.
   `several_entries_sample_as_rows_of_one_sheet`. A render of several sequences in one call
   remains.

Smaller things:

- **A tool the daemon lacked answered `405 Method Not Allowed`** — **fixed**. `kuma mcp` had
  attached to an older daemon, started by another process, without `sync_audio`, and unknown
  API routes fell through to the UI's file service. The daemon now answers an unknown `/api/*`
  route itself, with a JSON 404 naming its build; `/api/health` reports the build, and `kuma
  mcp` opens with a note when it attaches to another one. Two builds of one dirty commit read
  the same; the 405 message covers that. `a_daemon_of_another_build_is_noted`.
- **Errors a check before sending would have caught** (a var past its range, a float for an
  integer, malformed cues, 38 sample times of 32, an entry renamed since): a plan is refused
  whole with every issue at once, as early as the daemon sees it.
- **Pictures are most of the context**: of about 4.2 MB of tool results in the trailer, 2.6 MB
  were contact sheets the agent made with ffmpeg from raw b-roll and 1.5 MB `sample_frames`. A
  contact sheet of an unplaced media entry is open.

**The tool list, pruned.** Seven tools were never called and several overlapped, and every tool's schema and
description costs context in every session, used or not. `bake_overlay` left the MCP
(`sample_frames` and `render` bake what they show; `kuma bake` stays); `list_presets` became
`list_export_presets`, being confused with `list_effect_presets`; `list_design_systems` folded
into `list_libraries`, and `probe_media` into `add_media` as `dry_run`. The long descriptions now
say what a tool does and when; their detail moved to `timeline_guide`, where all but the facts in
its *Tools in detail* turned out to be said already. Measured from `tools/list`: 44 tools and
46.4 K characters on `main`, 42 and 41.9 K here with `apply_plan` added, about 1.1 K tokens a
session. Most of the rest is the parameters' JSON schemas, which is why pruning stops here.
Kept though rarely called: `undo`, `redo`, `save_blueprint`, `make_overlay_unique` (a person's
requests with no other route), `apply_edits` (small targeted edits), `health` (the stale-daemon
check). One `list {kind}` for the six `list_*` tools, and one `guide`, are open: fewer tools, but
a parameter an agent must get right.

Weighed and not done:

- **Dropping the MCP for the CLI and the skill.** What agents did argues for the shell where a
  call outlives the client's patience, and for a plan rather than patches, not for dropping MCP:
  it returns pictures inline, it is what clients other than Claude Code speak, and it is how the
  editor knows what the agent did. Both surfaces share one implementation per verb.
- **A script runtime in the daemon** ("code mode"). The agents already write the program, in
  Python, beside the project; what they lacked was one place to hand its result to.
  `apply_plan` is that place, without a sandbox, an interpreter or an API to keep stable.

## Masks, markers, transcriptions and moved projects

- **Two masked effects on a clip kept only the second's area** — fixed. MLT 7.36's
  `mask_start` saves one copy of a frame and never replaces it, and after the first
  `mask_apply` that copy shares the frame's buffer: a second pair on the same element cut the
  saved picture too, and everything outside its mask was lost. Each masked effect after a
  clip's first now goes on a one-track tractor over what came before (`Host::wrap`): a new
  frame, numbered the same, so ranges and keys do not move, and a clip with one masked effect
  compiles as it did. `masked_effects_on_one_clip_each_keep_to_their_mask`. Found with it: the
  next one.
- **A moving mask was early on a clip with an `in`** — fixed. `rotoscoping` reads its keys
  against the element's own frames, and they were written counting from the filter's `in`,
  as every other animation is, so the mask reached its last key early, or began on it. The
  keys now add the filter's `in`: nothing on a still, a frozen clip or a sequence placement,
  whose elements start at zero, and the same on every tractor `Host::wrap` lays over a clip.
  `a_moving_mask_keeps_the_clips_time`.
- **A marker's stamp is not a change** — fixed. The daemon stamps `origin` on a marker a plan
  leaves, the script does not state one, and `diff` took the difference for the editor's
  change: `apply_plan` listed the plan's own markers as `kept`, and the script could neither
  relabel nor remove them. `diff` now fills an unstated `origin` from
  the project, or from the script's base, as it already did for `meta`. Markers sharing a
  millisecond are told apart by label instead of making the whole array one value.
  `a_plan_can_change_the_markers_it_left`, `markers_sharing_a_time_merge_one_by_one`.
- **An answer follows the marker it is on** — fixed. Markers have no id of their own, so
  `markers::were` recognises one across a step by content (label, colour, origin), one to one
  and in time order. Pairing the ids that went with the ids that appeared was rejected: a
  retime puts markers on each other's old moments, and each would take its neighbour's
  answer. `stamp` matches the same way, so a person's marker put on the moment of an agent's
  is no longer credited to the agent, which hid the request. Two markers at one millisecond
  still share an id, and so an answer: that needs ids in the format.
- **Transcriptions run one at a time** — fixed. Several asked for together each took every
  core. They queue in a lane of their own, beside the renders' (`jobs::Lane`); neither waits
  for the other. One can be cancelled only while it waits: stopping a running whisper needs a
  cancel flag in `Transcriber::transcribe`, and is open.
- **A project folder can be moved** — fixed. `.mcp.json` names the project by absolute path,
  and once the folder moved `kuma mcp` made an empty project at the old one. It now opens the
  file of the same name beside the `.mcp.json` that names the missing path, and says so;
  anything looser would guess which project was meant. A relative path was rejected: it
  depends on the client's working directory. Proxies made under the old absolute key are
  renamed when looked up, not remade.
- **`measure_audio` failed now and then** with a log it could not read. Two ways to get
  exactly that were found, and which one was met is not known. ffmpeg's progress line comes
  from another thread and can cut a step's line in two; and ffmpeg takes what is on stdin as
  keys, where a `-` silences its log — under `kuma mcp`, stdin is the agent's messages. The
  meter runs with `-nostats -nostdin`; a step still cut borrows the values of the one before,
  since curves are read by position; and the error carries the end of the log.
- **A keyframe is beyond the end from a whole frame past it** — fixed. An end rounded to
  frames lands a fraction over, which the compiler clamps to the last frame anyway. The
  source-length warning stays exact: MLT rounds a file to its nearest frame, so a clip rounded
  up really does show one blank frame.
- **Names that nearly match**: a blueprint added since the libraries were last read is looked
  for again before it is refused, and a whisper model's name takes its one quantised copy
  (`large-v3-turbo` for `ggml-large-v3-turbo-q5_0.bin`); two copies are still a choice.

## Reviewing a cut before the person does

An agent assembles a video clip by clip and never sees it run, so the first round of a
person's comments went to things visible in the frames. `kuma review` / `review_cut` renders
the cut small, watches every frame and lays it out to be judged (manual, *Reviewing a cut*).

- **Findings are measurements, the judging is an agent's.** A score or a pass/fail was not
  built: what the checks find is worth a look at best, and most of what a person says is
  about sense, which only something reading the frames against the words can say.
- **The judge should not be the maker**, who sees what each shot was for. The tool does not
  start one: the skill has the brief, and any client can hand it on.
- **Shots come from the picture, not the clips.** The leftovers of a source's next shot are
  the point, and the document cannot show them. A cut has to stand out from the frames on one
  side at least, twice over: against the median around it, a drawing held for three frames and
  then moved read as a cut each time (557 shots, 437 after).
- **Long tables stay in the file.** `review_cut` returns the findings, and the table of shots
  only when it is short: a ten-minute cut's is 90 KB, for whoever judges it.

Tried on the first cut of a real 9:24 video, whose owner had left 40 comments on it, with a
reviewer given only the folder and the brief. Strictly counted, it raised 13 of the 40, and
touched 7 more with another reason or remedy. Of the 20 missed, 14 were ideas only the owner
could have (a scene to fetch, a character to add), 3 were sounds, and 3 it should have seen.
The count flatters it: some checks and lines of the brief were written after reading those
comments, so a video nobody has commented on yet is the real test. What it raised beyond them
was not judged by the owner. About one in six of its `stray_frames` was wrong: a shaken
picture, or a title fading off, is still taken for a cut now and then.

Open: nothing listens (a noise in a take, a missing effect, the music); and the reviewer's
points reach the person as text, not on the timeline.

## melt's start-up race, and a mix handed over in 16 bits

`a_limiter_holds_its_ceiling_on_the_master_and_on_each_placement` failed now and then, in
three ways: a melt that never ended, an empty file, and two placements that did not add up.
Neither cause was in the test, and neither was threads meeting in a filter.

- **melt could hang, or succeed with an empty file** — worked around. MLT's avformat consumer
  (7.22 and 7.36.1 both) creates its thread and only then sets `running`, which the thread
  reads before its first frame. When melt's main thread loses the processor in between, the
  thread sees "stopped", closes the file it just created and ends; melt then waits for it
  forever, or, if `running` lands during the thread's cleanup, exits 0. The project has no
  part in it: a file with one clip and no limiter did it as well. Six of 563 sound-only melts
  hung at twice as many processes as cores. Sound alone is the likely victim, since its
  thread has the least to do first: holding the main thread for 1.5 ms is enough, where an
  H.264 render took between 5 and 50 ms. Any render, sample or preset trial could meet it.

  Both endings leave what nothing else does: an empty output that no process holds open, and
  no frame counted. `melt::run_melt` looks for that and starts melt again, up to five times,
  then fails with `NeverStarted`; a render that is only slow holds its file open and is left
  alone. Every melt that encodes goes through it. Snapshots use the `image2pipe` muxer for
  that reason: `image2` writes the same bytes but opens no file at the start. The hang is
  told through `/proc`, so only on Linux; the empty file, anywhere.
  `a_melt_that_lost_its_start_is_started_again`, `a_melt_that_is_only_slow_is_not_started_again`.

  Rejected: a time limit on the first frame, which a project on a sleeping disk would meet;
  and holding the consumer's thread on a FIFO (its `fpre` file) until melt's main loop spoke,
  which prevents the race today and deadlocks once `start` waits for the thread, as MLT's
  `master` now does. With that fix released, the check simply never fires.
- **A gain was clipped before the limiter after it** — fixed. MLT mixes in float, but its
  consumer asks for 16-bit sound unless `mlt_audio_format` says otherwise, and on a master
  that request reaches between the gain and the limiter: whatever the gain took over full
  scale was cut off first, and the limiter held what was left. Nor could `measure_audio` see
  a peak over 0 dBFS, float file or not. Renders now ask for `f32le`; a 24-bit export still
  clamps at full scale. A finished video whose mix went over sounds different, and better,
  when it is rendered again.

  The same rounding is why two placements did not add up for some noise, 5 seeds in 199, by
  up to 0.015: `alimiter` picks its way down by comparing slopes, and one 16-bit step tips it
  onto another, equally valid, for some 25 ms. In float they agree to 3e-11, so the test now
  allows 1e-6, on the seed that was furthest out.

  Open: the preview engine still asks for 16-bit sound (`kuma-preview.cpp`, `get_audio`), so
  a master driven over full scale into its limiter previews clipped and renders clean.

## Still open

Nested sequences are done and the editor is an application now, so this list is the whole
of what is next on the *model and compiler*; the desktop shell's own loose ends are at the
end of its section above. The item this list gained from the sequence work comes first,
because it is the part deliberately left out.

- **One pipeline for every bin entry, not just sequences** — agreed direction,
  **postponed until a feature needs it**, and the largest thing on this list. (Grading a
  source, above, landed without it; looking at that source on its own would need it.)

  Today `sample_frames` takes a *sequence* or an *overlay entry*, and the overlay case
  builds a throwaway one-clip project and runs the ordinary path — same bake, same
  compiler, same melt. That mechanism generalises; the interface does not. It grew two
  ways in because the API had two fields, and then a rule refusing both at once.

  **A sequence is a bin entry.** So there are not two kinds of thing to look at, only one,
  and the rule is a sentence: *a subject is a bin entry; if it is already a timeline you
  compile it, and if it is not you put it on one.* Written that way the `sequence`/
  `overlay` split folds into a single `id` and the either/or rule is deleted rather than
  generalised.

  ```rust
  pub struct Subject { id: Option<BinId>, length: Option<f64>, frame: Option<(u32, u32)>, backdrop: Option<String> }
  pub fn view(state, doc, subject) -> Result<View /* (Project, root BinId) */, SubjectError>
  ```

  `None` is the master, which is a bin entry like any other. `length` and `backdrop`
  describe the timeline *built for* an entry that has not got one, so they are refused for
  a sequence rather than ignored — two readings, so ask for one, as the old `overlay` plus
  `sequence` combination was refused. `frame` applies to either: it is the profile size,
  which the compiler already varies for the preview scale.

  Time on an entry subject is time **into the thing itself** — for media that means `t` is
  time into the file, which is what a colour-grading editor wants to scrub, and it needs no
  extra parameter because the built timeline's axis *is* the source's.

  Which track an entry goes on is the one thing that varies per kind, and that table is
  already written twice: open-coded in `validate.rs` (an overlay track takes overlay
  entries and nothing else) and as `TRACK_FOR` in the UI. It belongs in `kuma-core`, shared
  by all three — otherwise the builder can construct a document the validator would refuse.

  **Melt always**, decided rather than assumed. Sampling a transparent overlay could skip
  melt entirely, since the baked frames are already RGBA at the right size, and it was
  turned down: one rendering path is what makes "what you sample is what renders" true, and
  a second compositor would have to be kept in agreement with the first forever. No subject
  kind gets its own path, however cheap its frames look.

  **The obvious alternative — put the temporary sequence in the bin** — was considered and
  turned down, and it is worth writing down because it is the first thing anyone proposes.
  Adding a real scratch entry when a tab opens would need *no* new machinery at all:
  sampling, rendering, compiling and baking are untouched, every tab becomes a sequence
  tab, and the UI's live-DOM overlay layer works unchanged because it reads the tracks out
  of the document. That last point is the one real deficit of doing it in session.

  It breaks a rule the project is built on: looking at something is not an edit. A bin
  entry arrives by patch, and a patch writes the project file before it swaps it in memory
  (`state::commit`), pushes an undo step (`state::edit`), and bumps the revision — so
  opening a tab would save scratch to `myvideo.kuma.json`, put "opened a tab" in the undo
  stack, and hand an agent a `409` on its next `base_revision` because a human clicked
  something. `bake_all` walks every clip in every sequence, so `kuma bake` would bake
  scratch; the validator walks every sequence, so broken scratch would block unrelated
  edits. Keeping those out means a hidden-entry flag, and then the *model* knows about tab
  state — exactly what the open sequence is kept out of the document to avoid. A crash
  would leave orphans in someone's bin.

  What the session version owes in exchange is one endpoint: the resolved view (subject,
  root and its tracks) so the UI can draw a timeline that is not in the document — a
  generalisation it needs anyway. And it gains something the bin version cannot have:
  keeping a scratch arrangement becomes one deliberate patch ("promote this to a
  sequence") instead of everything you glanced at living in the file until something
  cleans it up.

  What it unlocks is the reason to do it. The daemon's session state is an open *sequence*;
  make it a subject and the engine, the snapshot fallback, sampling and rendering all point
  at the same thing — so a bin-entry editor for video (colour correction, say) gets the
  preview engine for free, and the overlay workbench's live-DOM iframe reads as what it is:
  an optimisation of one subject kind, the way live-DOM overlays are an optimisation for
  the open sequence. `render` on an entry falls out with the output naming already in
  place, which means an overlay rendered to ProRes 4444 with alpha for somebody else's
  editor.

  Three phases, only the first of which is free: `Subject` plus the resolver, with the old
  fields as sugar and no behaviour change (the existing tests are the proof, ~120 lines net
  and half of it moved); then entry subjects for media and colour entries, with a test per
  kind that the synthetic project compiles; then the session state and the UI's tab strip,
  where `state.sequences` and `state.overlays` collapse into one list of subjects.

  Invariants to keep whichever way it is built: nothing synthetic is ever stored or
  validated (it is well formed by construction and lives for one compile — the test that
  sampling an entry leaves the document byte-identical should gain a case per kind); the
  cache key covers the whole subject, because two views of one entry are two pictures; and
  a sequence subject must not be wrapped in a synthetic root, since a nested sequence's
  background is transparent and wrapping would give it one that compiling it as root does
  not.

  **Postponed until needed** — decided when bin-level volume was built without it. What
  it fixes today is an API wart: `sample_frames` has two fields and a rule refusing both,
  and that works and is tested. Its first phase changes no behaviour, so it pays nothing
  on its own; the payoff is in the second and third, and the third (session state and the
  tab strip) is the churn, in code that works. Doing it ahead of a feature means
  reshaping those without a use to check the shape against.

  The use that would justify it is a view of an entry on its own clock: a colour-grading
  or other video editor on a bin entry, rendering one entry alone (an overlay to ProRes
  4444 for somebody else's editor), sampling media by time into the file — and above all
  **keyed** bin-level effects, whose clock is exactly the "time into the thing itself"
  an entry subject defines. Static entry effects do not need it: bin volume went in as a
  field and a multiply in the compiler (see *Bin-level effects* below). When one of those
  is next, the phases above are its first step rather than a project of their own.

- **Ship a starter set of design systems** before any public release. The mechanism is in
  and nothing is in it, which makes the feature invisible to anyone who has not read the
  guide; see *Design systems* above for what such a set has to demonstrate.

- **Templates and overlays are the same word today and will not be** — decided for HTML
  overlays (see *Overlays and blueprints*); the paragraphs below describe the old names.
  What other reusable kinds are called is still open.

  Today "template" means exactly one thing: a folder with `template.json` and `index.html`
  that bakes to an overlay. That meaning is wired in everywhere — `TemplateManifest`,
  `/api/templates`, `list_templates`, `template_guide`, `kuma new-template`, `kuma lint`,
  the Templates tab — and, most consequentially, in the document: an overlay bin entry is
  `{ "template": "<id>", "vars": {…} }`, where `template` names an HTML template and
  nothing else could go there.

  The word is about to widen. Effect templates and sequence templates (a skeleton you
  stamp out — tracks, placeholder clips, an intro pattern) are both plausible next, and
  neither is HTML. When they arrive, either "template" becomes the genus and today's
  meaning becomes one kind of it, or it stays the HTML thing and something else has to be
  the genus. The first matches how people will speak; it also means `source.template` is
  misnamed the moment a second kind exists, and the format has no upgrade path, so it is a
  `PROJECT_VERSION` bump — which is the real reason to decide early.

  Two things are already tangled and worth naming before the discussion starts. **"Preset"
  is overloaded now**: `/api/presets` is export presets (a `const` table in Rust) and
  `/api/presets/effects` is effect presets (JSON on the library search path), and they
  have nothing in common but the word. And **the genus partly exists in code already**:
  `VarSpec` is shared by overlay templates and effect presets, the UI renders both with
  one `varInput`, so "an asset with typed parameters that is instantiated into a project"
  is a concept the codebase has without having named it.

  What such a discussion has to settle, beyond the word:

  - **What varies per kind.** Discovery and precedence are already per-kind directories and
    work well (`overlays/`, `presets/`, `design-systems/`) — OpenDesign's four-axis split
    is evidence for keeping them separate rather than one bag with a `kind` field.
    Instantiation is where they genuinely differ: an overlay template mints a bin entry, an
    effect preset appends effects to a clip, a sequence template mints a sequence, a design
    system is copied into the project and never referenced at all.
  - **What "check this" means per kind.** `Baker::lint` stages HTML and runs hyperframes;
    an effect template would validate against the effect schema and a sequence template
    against the model. One dispatch point, designed once, or four unrelated commands.
  - **Whether a configured overlay is a template.** *A configured overlay cannot be shared
    between projects* (below) wants to put `{ name, source: { template, vars } }` on the
    library path. That is a fourth shape — an instance, not a template — and whether it
    lives under the same roof is the same question in miniature.

- **Speed on a sequence clip**, refused today. The mechanism is known to work (see the
  spike above): write the sub-sequence to its own `.mlt` in the cache and hand `timewarp`
  that path. What makes it more than an afternoon is the lifecycle — one file per sped-up
  sequence, regenerated on every compile and at every size, since the preview compiles at
  half resolution and would need its own copy.

- **Every numeric effect parameter keyframable, through one shared type** — **built**,
  with a different shape from the one agreed here: see *Every keyframed effect uses one
  `Keyframe` type* under *Keyframes you can point at*, which says why. The rest of this
  entry is kept as the reasoning that led there. Originally: only `transform` and `volume`
  took keyframes, so a "go blurry" ramp needed the `mlt` escape hatch. The shape agreed
  then: a parameter is either a number or a list of keyed values, as an untagged enum, so
  the JSON stays backward compatible and a bare number keeps meaning exactly what it means
  now. `Fps` already uses that trick to accept several spellings.

  ```json
  { "type": "blur", "radius": 4 }
  { "type": "blur", "radius": [ { "t": 0, "v": 0 }, { "t": 2.0, "v": 20 } ] }
  ```

  Keyframes are **not exposed by default** in the inspector: a parameter stays a plain
  number field until asked to animate, so the panel does not grow an editor per field.
  One shared type rather than a `keyframes` vector per effect variant, because the latter
  is seven shapes, seven validator paths and seven inspector rows for one idea.

  Times stay in seconds and values stay numbers. An MLT animation string never enters the
  model; the `mlt` effect already passes raw properties through for anyone who wants one,
  and that is the right place for it.

  *Verified before agreeing:* the animation string form does work through MLT's avfilter
  wrapper, tested by rendering a sigma ramp over sixty frames and looking at the frames.
  Most of the machinery is also already there — the compiler writes animation strings in
  three places, the seconds-to-filter-frame helper already accounts for the dissolve
  handle offset, `check_keyframes` is shared rather than transform-specific, and the UI
  has a generic interpolation helper the live preview can reuse.

  Per effect: blur is confirmed; `color` is the same avfilter wrapper with four parameters
  and should be checked rather than assumed; `crop` is an MLT-native filter and rect
  animation is already proven on `qtblend`; `fade` is internally an animation already and
  overlaps the transform's opacity, so leave it; `blend` is a discrete mode, not
  interpolatable, and is already emitted as discrete switches with a test to that effect.
  *That test pinned a string MLT does not read*, and every blend mode rendered as Normal;
  blends are now one transition per span — see *Field report: a seamless loop* below.

- **Bin-level effects** — agreed, lower priority than the keyframe work above. Effects
  that live on the entry and apply to every placement, the way Kdenlive's clip effects do.
  The motivating case is one music file used at several points that should share a gain and
  be changed once.

  It fits the split the bin already draws. An entry effect says "this source always sounds
  or looks like this": a gain, a camera correction, a LUT. A clip effect says "this
  placement does this": a fade at this cut, a zoom here. Same shape as the decision on
  overlay vars, where editing the entry moves every placement.

  Shape: `effects` on `BinItem`, emitted before the clip's own on the same producer, since
  entry effects are source correction and should sit underneath. Composition is already
  established on the audio side, where a clip's volume and a keyframed volume effect
  already multiply.

  Two things to settle first. The duplicate-kind check runs per clip today, so an entry
  volume plus a clip volume would stack rather than shadow, and stacking volume filters
  multiplies the gain — decide whether that is intended, as it is in Kdenlive, or rejected.
  More importantly, **a keyframed entry effect has no unambiguous clock**: clip effects
  keyframe against clip-relative time, but an entry placed twice at different lengths has
  no single answer. Either restrict entry effects to static parameters, or define their
  keyframes as source-relative, which only means anything for video and audio entries.

  If only the audio case matters, the cheap version is a gain field on file entries and no
  general mechanism.

  **The audio case is built that way** (format version 6): `volume` on `BinItem`, linear,
  absent at 1, multiplied into each placement's own level in the volume filter the clip
  already had. Timed media only (`is_timed_media`): on a picture it is an error. It stacks
  with the clip's volume, as Kdenlive's does. General and keyed entry effects stay open.

- **Nothing in `.kuma/` is ever cleaned up** — **built**: see *Pruning the cache* above.
- **A configured overlay cannot be shared between projects** — addressed by **Save as
  blueprint**; the reasoning as it stood follows. The template travels in the
  library and its manifest defaults with it, but an entry's var overrides live in the
  project file, so a house lower third styled once has to be rebuilt in the next project.
  The fix is small because a saved configuration *is* a bin entry with the project
  removed, `{ name, source: { template, vars } }`, so putting it on the library search
  path next to effect presets makes adding one a copy rather than new machinery. Copying
  is the point, not a shortcut: vars are project-owned editing decisions, so they must
  stay a revision-checked, undoable patch rather than a path to a file the daemon does
  not own and other projects also read. Templates are live-referenced by id instead
  because the author owns markup while the editor owns values; a shared *theme* whose
  changes do propagate is a separate feature, and merging it into saved configurations
  would re-render finished projects. Forking
  the template and baking the values into its defaults works today but forks markup for
  no reason and stops improvements reaching the copy. Same shape as the media search path
  below: the library wants to hold more kinds of thing than templates, and the two should
  be one mechanism.
- A marquee selection does not exist: a drag on an empty lane scrubs. Several clips are
  built up one Ctrl-click at a time.
- A group paste keeps the transitions *inside* it no better than a single paste does: it
  keeps none. A transition is a relation between two clips on one track, and copying it
  means copying it only when both ends came along — worth doing, and the same bookkeeping
  "make a sequence from the selected clips" (below) needs.
- Folders and search in the browser, now that the bin is the thing they organise. The bin
  now holds sequences too, which makes this more pressing than it was.
- A thumbnail for a sequence entry. The `thumbs` job renders overlay entries with their
  own vars; a sequence would want a frame of itself, which is `sample_frames` rather than
  a bake, so it is a different path and was left alone.
- "Make a sequence from the selected clips", the Kdenlive move that collapses part of a
  timeline into a new sequence in place. Everything under it exists — a sequence is one
  patch — but it is a UI affordance nobody has written.
- Ripple insert and trim in the editor (the field report's item 11): a storyboard
  retimes with cuts, but a person editing by hand has no way to close or open a gap
  across a sequence's tracks.
- **Ducking from a key track** (field report item 2): a pre-pass that follows the key's
  envelope and compiles it into `volume` keys, since MLT here has no sidechain.
- `kuma add-media` resolves a relative path against the shell's directory rather than the
  project's, which surprises when run from elsewhere.
- Overlays bake at full frame size; there is no per-overlay bake region.
- Export presets are a `const` table in Rust and are not pluggable. Effect presets, being
  JSON on the library search path, already are.
- **Auto-key needs a home a person finds** — open. It was a red button in the transport
  strip and was taken out with Split and Marker: a record toggle beside play reads as a
  recorder, and most people never want it. For now it is `Shift+R` (`R` is the render
  queue's letter), listed in the shortcuts,
  with the inspector's red edge and a toast saying it is on. What it should become is not
  decided: a toggle in the inspector's keyframe row (where it acts), a per-effect record
  state, or Blender's model — keying is explicit (`I`) and auto-key a preference. Whichever
  it is has to keep the property that the whole page says when it is recording.
- **Live overlay iframes only near the playhead** — open, measured, the largest cost left
  in the editor. The preview keeps one `<iframe>` per overlay clip on the open sequence for
  as long as it is open (`preview.ts`, `syncOverlays`), and one off the playhead is hidden
  by `visibility`, so the browser still styles, lays out and composites it — and its GSAP
  ticker still asks for frames. On a generated project of 480 clips, 120 of them overlays,
  in headless Chromium: playback cost ≈ 830 ms of main thread a second with ≈ 1,770 style
  recalcs, against ≈ 575 ms and ≈ 80 recalcs with the off-playhead iframes taken out of
  rendering (−31%); startup to idle 5.5 s against 0.7 s for a ten-overlay project, and
  ≈ 86 MB of heap against 8. Each window-resize step and each agent event costs about
  four times what it would.

  The direction: mount a *window* of iframes — the clips under the playhead and the next
  few seconds' worth — loaded ahead so an overlay is `ready` before its clip starts, and
  park or drop the rest, keyed by `contentKey` as views are today. Two constraints come
  with it. A wrapper hidden by `display: none` gives its iframe a 0×0 viewport and an
  overlay that measures itself on load reads zeros, so an iframe mounts at full size,
  hidden by `visibility`, and is only taken *out* when far away. And a seek to somewhere
  new mounts on demand and seeks on `load`, which is a frame or two late the first time —
  the price of not keeping everything warm, and the reason for the look-ahead. Nothing
  changes in what is shown: the live DOM is still the open sequence's own overlays only.

- **The timeline rebuilt on every edit** — open, measured. `Timeline.render` clears the
  panel and builds every track, clip, trim handle, strip tile and waveform canvas again
  whenever the project changes, and an edit replaces the whole project object. On the
  same 480-clip project an edit creates ≈ 5,000 elements: about 100 ms of script and
  165 ms of style recalc, of which repainting 276 waveform canvases (≈ 1.3 Mpx, one
  `fillRect` per pixel column in `clipmedia.ts`) is a third and 1,560 strip-tile `div`s
  most of the rest. Out of sight it no longer runs at all (`panels.lazily`); on screen,
  in power, it is most of an edit's 400 ms.

  The direction: key clip elements by id (transitions by track and the clip pair) and
  keep an element whose clip did not change — compared on what draws it (times, `in`,
  speed, entry, label, effects, group, mute) plus the zoom and the row's height — moving
  and resizing it in place and ordering with `reconcile`; and cache painted waveforms and
  strips by entry, media, `in`, speed, length, zoom and height, a strip drawn as one
  element rather than seven. The drag and trim code reads clips and rows back out of the
  DOM by their data attributes, so a kept element has to stay the element those
  attributes describe.

- **One way for a request to say who asks** — open, deliberately not yet done. The idea
  is shared — who asked is read off an `origin`, by `history::author` — but each route
  writes it down its own way: jobs take `Asked<T>` (`origin` and the agent's `call`, kept
  as `asked_by`); edits (the patch, imports, media) an `origin` that defaults to `ui`;
  undo, redo and restore an optional one, since a step is the same whoever asks; and the
  marker tick took none until its `done_by` was found always reading `user` — it takes an
  edit's `origin` now. Unifying them was weighed and put off: nothing reads an author
  wrongly, and the two defaults are meant. When the next route needs to know who asks,
  make `Asked<T>` the one way (an `origin()` with the edit's `ui` default beside the
  optional one) rather than adding a fifth.
