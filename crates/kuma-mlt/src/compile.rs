//! Project → MLT XML.
//!
//! Layout of the emitted document (flat form, what MLT's own `xml` consumer writes):
//!
//! ```text
//! <mlt LC_NUMERIC="C" root=… producer="main_tractor">
//!   <profile …/>
//!   …one block per nested sequence, innermost first…           see `emit_sequence`
//!   <producer id="black"/>          <playlist id="background"/>      track 0
//!   <chain id="clip_c1">…filters…</chain>   one producer copy per timeline clip
//!   <playlist id="v1_a"/> [<playlist id="v1_b"/> <tractor id="track_v1"> luma… </tractor>]
//!   <tractor id="main_tractor">
//!     <multitrack> background, track_v1|v1_a, … </multitrack>
//!     <transition mix  a=0 b=i/>  <transition qtblend a=0 b=i/>   per track
//!   </tractor>
//! </mlt>
//! ```
//!
//! ## Nested sequences
//!
//! MLT nests natively: a sequence is a tractor and a tractor is a producer. Each sequence
//! is emitted **once**, innermost first, and a clip placing it is a wrapper playlist:
//!
//! ```text
//! <tractor id="seq_part">…</tractor>              emitted once, however often it is used
//! <playlist id="clip_c1">                         one per placement
//!   <entry producer="seq_part" in="60" out="209"/>     the trim into the sequence
//!   <filter …/>                                        this placement's effects
//! </playlist>
//! ```
//!
//! The wrapper is what keeps one tractor shareable, and it starts at its own zero, so the
//! lane cuts it at `0..len-1` — see [`Plan::entry`]. A nested sequence's background is
//! transparent, not black, so its gaps show the tracks underneath; only the master gets an
//! opaque base. Speed on a sequence clip is refused by the validator. `docs/decisions.md`
//! records why each of those is the shape it is, and what was measured to settle it.
//!
//! A sequence's own effects (its mix: gain, limiter, auto-level) hang on the root's
//! tractor, and for a nested one on a playlist per placement over the whole tractor
//! (`clip_c1_seq`), since a stateful filter on the shared tractor would be shared by every
//! placement. A frozen clip's wrapper is a tractor of its sound and its held frame — see
//! [`emit_clip_producer`].

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use kuma_core::*;

use crate::{lumas, luts};
use crate::xml::{num, XmlWriter};

/// A baked overlay instance, produced by `kuma-overlay`.
#[derive(Debug, Clone)]
pub struct OverlayBake {
    /// File path, or an image-sequence pattern (`…/frame_%06d.png`).
    pub resource: PathBuf,
    /// True for a single-image bake (static overlay).
    pub is_still: bool,
}

impl OverlayBake {
    /// The file of the clip's frame `n`, counted from 0; a still has the one. Files are
    /// numbered from 1, as `begin` tells MLT.
    pub fn frame(&self, n: i64) -> PathBuf {
        PathBuf::from(self.resource.to_string_lossy().replace("%06d", &format!("{:06}", n + 1)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnbakedPolicy {
    /// Leave the overlay out (preview: it's live DOM instead).
    #[default]
    Skip,
    /// Fail compilation.
    Error,
}

#[derive(Debug, Clone)]
pub struct CompileOptions {
    /// Project directory: `root` attribute and base for relative asset paths.
    pub root: PathBuf,
    /// Where generated lumas and other scratch files go.
    pub cache_dir: PathBuf,
    /// Overlay bakes keyed by clip id.
    pub bakes: HashMap<ClipId, OverlayBake>,
    pub unbaked: UnbakedPolicy,
    /// Override the output size (preview at half resolution). Transforms scale with it.
    pub size: Option<(u32, u32)>,
    /// Which sequence to compile as the root. `None` means the project's master — what a
    /// render always wants. The preview sets it to whichever sequence is open.
    pub sequence: Option<BinId>,
    /// The preview compiles the picture and the sound as two half graphs. Each must play
    /// exactly what the full graph plays of its stream, which `tests/render.rs` checks
    /// frame by frame and sample by sample.
    pub streams: Streams,
    /// Where camera logs are found, lowest precedence first (`camera::find`): the libraries'
    /// `logs/`, then the project's own, which is all `new` knows of.
    pub logs: Vec<PathBuf>,
    /// Decode proxies rather than the media: the preview at ½. An entry's own `proxy` comes
    /// first, then these, the daemon's generated ones by bin id; any other file is decoded
    /// as it is. Only the picture's graph reads them — the sound always comes from the
    /// media — and `None` (a render, the preview at full) reads no proxy at all.
    pub proxies: Option<HashMap<BinId, PathBuf>>,
}

impl CompileOptions {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        CompileOptions {
            cache_dir: root.join(".kuma").join("cache"),
            logs: vec![root.join("logs")],
            root,
            bakes: HashMap::new(),
            unbaked: UnbakedPolicy::Skip,
            size: None,
            sequence: None,
            streams: Streams::Both,
            proxies: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CompileError {
    #[error("project is invalid: {0:?}")]
    Invalid(Vec<Issue>),
    #[error("overlay clip `{0}` has no bake")]
    Unbaked(ClipId),
    /// Anything else: an empty timeline, a missing luma, or a frame plan the validator
    /// should have rejected.
    #[error("{0}")]
    Internal(String),
}

/// Compile a project to MLT XML.
pub fn compile(project: &Project, opts: &CompileOptions) -> Result<String, CompileError> {
    let issues = validate(project, &ValidationContext { check_files: false, ..Default::default() });
    if kuma_core::validate::has_errors(&issues) {
        return Err(CompileError::Invalid(issues));
    }
    let root = opts.sequence.clone().unwrap_or_else(|| project.master.clone());
    if project.seq(&root).is_none() {
        return Err(CompileError::Internal(format!("`{root}` is not a sequence in this project")));
    }
    // Innermost first, so every reference below points at a tractor already written. The
    // validator refuses cycles, so this only fails on a document it never saw.
    let order = project.compile_order(&root).map_err(|ring| CompileError::Internal(format!("sequence cycle: {}", ring.join(" → "))))?;
    let duration = project.seq_duration(&root);
    if duration <= 0.0 {
        return Err(CompileError::Internal("empty timeline".into()));
    }
    let fps = project.fps;

    let (pw, ph) = opts.size.unwrap_or((project.width, project.height));
    let scale = pw as f64 / project.width as f64;
    let luts = grade_luts(project, &order, opts)?;
    let ctx = Ctx { project, opts, fps, pw, ph, scale, luts };

    let mut w = XmlWriter::new();
    w.open(
        "mlt",
        &[
            ("LC_NUMERIC", "C".into()),
            ("version", "7.22.0".into()),
            ("root", opts.root.to_string_lossy().into_owned()),
            ("producer", "main_tractor".into()),
        ],
    );
    w.empty(
        "profile",
        &[
            ("description", format!("kuma {pw}x{ph} {}/{}", fps.num, fps.den)),
            ("width", pw.to_string()),
            ("height", ph.to_string()),
            ("progressive", "1".into()),
            ("sample_aspect_num", "1".into()),
            ("sample_aspect_den", "1".into()),
            ("display_aspect_num", pw.to_string()),
            ("display_aspect_den", ph.to_string()),
            ("frame_rate_num", fps.num.to_string()),
            ("frame_rate_den", fps.den.to_string()),
            ("colorspace", "709".into()),
        ],
    );

    // `order` ends on the root, which becomes `main_tractor`; the rest are nested.
    for id in &order {
        let seq = project.seq(id).ok_or_else(|| CompileError::Internal(format!("`{id}` is not a sequence")))?;
        emit_sequence(&ctx, id, seq, id == &root, &mut w)?;
    }
    w.close("mlt");
    Ok(w.finish())
}

/// One timeline: a background, its tracks' producers and playlists, then the tractor that
/// composites them. The root is the bottom of the render, so it gets an opaque black base
/// and the name the document points at; a nested sequence gets a transparent one, so it
/// composites over whatever it was laid on like any other clip.
fn emit_sequence(ctx: &Ctx, seq_id: &str, seq: &Sequence, is_root: bool, w: &mut XmlWriter) -> Result<(), CompileError> {
    let total = ctx.fps.length(seq.duration());
    let (tractor_id, bg, bg_pl) = if is_root {
        ("main_tractor".to_string(), "black".to_string(), "background".to_string())
    } else {
        (format!("seq_{seq_id}"), format!("bg_{seq_id}"), format!("bgpl_{seq_id}"))
    };
    let span = [("id", bg.clone()), ("in", "0".into()), ("out", (total - 1).to_string())];
    open_color(w, &span, if is_root { "black" } else { "0x00000000" }, total);
    w.close("producer");
    w.open("playlist", &[("id", bg_pl.clone())]);
    w.empty("entry", &[("producer", bg), ("in", "0".into()), ("out", (total - 1).to_string())]);
    w.close("playlist");

    let mut compiled_tracks: Vec<CompiledTrack> = Vec::new();
    for track in &seq.tracks {
        if let Some(ct) = compile_track(ctx, track, total, w)? {
            compiled_tracks.push(ct);
        }
    }

    w.open("tractor", &[("id", tractor_id), ("in", "0".into()), ("out", (total - 1).to_string())]);
    w.open("multitrack", &[]);
    w.empty("track", &[("producer", bg_pl)]);
    for ct in &compiled_tracks {
        let mut attrs = vec![("producer", ct.producer_id.clone())];
        if let Some(h) = ct.hide {
            attrs.push(("hide", h.into()));
        }
        w.empty("track", &attrs);
    }
    w.close("multitrack");
    for (i, ct) in compiled_tracks.iter().enumerate() {
        // Every track composites against track 0, the background: for the whole timeline,
        // or over one span of it.
        let against_background = |w: &mut XmlWriter, id: String, service: &str, span: Option<(i64, i64)>| {
            let mut attrs = vec![("id", id)];
            if let Some((from, to)) = span {
                attrs.extend([("in", from.to_string()), ("out", to.to_string())]);
            }
            w.open("transition", &attrs);
            w.property("mlt_service", service);
            w.property("a_track", "0");
            w.property("b_track", (i + 1).to_string());
            if span.is_none() {
                w.property("always_active", "1");
            }
        };
        if ct.has_audio {
            against_background(w, format!("mix_{}", ct.id), "mix", None);
            w.property("sum", "1");
            w.close("transition");
        }
        if ct.has_video {
            // qtblend reads `compositing` as a plain integer, so a mode that changes is one
            // transition per span, each active only over its own frames. They tile the
            // timeline, so every frame is composited exactly once.
            let spans = blend_spans(&ct.blends, total);
            let tiled = spans.len() > 1;
            for (n, (from, to, mode)) in spans.into_iter().enumerate() {
                let id = if tiled { format!("comp_{}_{n}", ct.id) } else { format!("comp_{}", ct.id) };
                against_background(w, id, "qtblend", tiled.then_some((from, to)));
                if mode != 0 {
                    w.property("compositing", mode.to_string());
                }
                w.close("transition");
            }
        }
    }
    // The sequence's own effects, on its mix — after the transitions, so they act on the
    // tractor's output. Only the root's go here: nothing but the consumer plays the root,
    // while a nested sequence's tractor is shared by its placements, so each placement
    // carries its own copy of them (`emit_sequence_effects`).
    if is_root {
        emit_effects(ctx, w, &mut Host::new("tractor", "main_tractor"), &Span { id: "main_tractor".into(), f_in: 0, f_out: total - 1, pre: 0, post: 0 }, seq.effects.iter(), 1.0);
    }
    w.close("tractor");
    Ok(())
}

struct Ctx<'a> {
    project: &'a Project,
    opts: &'a CompileOptions,
    fps: Fps,
    pw: u32,
    ph: u32,
    scale: f64,
    /// Every grade this graph applies, by [`grade_key`], and the LUT it compiled to —
    /// `None` for one that changes nothing. Written before anything is emitted, so a LUT
    /// that will not read fails the compile rather than a filter.
    luts: HashMap<String, Option<PathBuf>>,
}

/// What names a grade among the others in one compile: its settings.
fn grade_key(g: &Grade) -> String {
    serde_json::to_string(g).unwrap_or_default()
}

/// The LUT files of every grade on a clip of the sequences in `order`, written to the cache.
fn grade_luts(project: &Project, order: &[BinId], opts: &CompileOptions) -> Result<HashMap<String, Option<PathBuf>>, CompileError> {
    let mut luts = HashMap::new();
    if !opts.streams.video() {
        return Ok(luts);
    }
    let clips = order.iter().filter_map(|id| project.seq(id)).flat_map(|s| s.tracks.iter()).flat_map(|t| t.clips.iter());
    for g in clips.flat_map(|c| project.effects_on(c)).filter_map(Effect::as_grade) {
        for g in luts::parts(g) {
            if let std::collections::hash_map::Entry::Vacant(slot) = luts.entry(grade_key(&g)) {
                slot.insert(luts::resolve(&g, &opts.root, &opts.logs, &opts.cache_dir).map_err(|e| CompileError::Internal(format!("grade: {e}")))?);
            }
        }
    }
    Ok(luts)
}

impl Ctx<'_> {
    /// The validator rejects unknown bin ids, but a project loaded from disk is only
    /// validated on edit, so never index the map.
    fn item(&self, clip: &Clip) -> Result<&BinItem, CompileError> {
        self.project.item(clip).ok_or_else(|| CompileError::Internal(format!("clip `{}`: unknown bin entry `{}`", clip.id, clip.bin)))
    }
}

struct CompiledTrack {
    id: String,
    producer_id: String,
    hide: Option<&'static str>,
    has_video: bool,
    has_audio: bool,
    /// (timeline in, timeline out, mode) for non-normal blend modes.
    blends: Vec<(i64, i64, BlendMode)>,
}

enum Item {
    Blank(i64),
    Entry { producer: String, in_: i64, out: i64 },
}

impl Item {
    /// A cut of `producer` over `in_..=out` whose last `short` frames are a blank: MLT cuts
    /// an entry that asks past its source's end short, which would move everything after it.
    fn padded_cut(producer: &str, in_: i64, out: i64, short: i64) -> impl Iterator<Item = Item> {
        let entry = (out - short >= in_).then(|| Item::Entry { producer: producer.to_string(), in_, out: out - short });
        entry.into_iter().chain((short > 0).then_some(Item::Blank(short)))
    }

    fn write(&self, w: &mut XmlWriter) {
        match self {
            Item::Blank(n) => w.empty("blank", &[("length", n.to_string())]),
            Item::Entry { producer, in_, out } => w.empty("entry", &[("producer", producer.clone()), ("in", in_.to_string()), ("out", out.to_string())]),
        }
    }
}

/// How a dissolve extends a clip: frames added before (as the `to` side) and after (as
/// the `from` side) its own range.
#[derive(Default, Clone, Copy)]
struct Ext {
    before: i64,
    after: i64,
    is_to: bool,
}

/// Per-clip frame plan after transition handles are applied.
struct Plan<'a> {
    clip: &'a Clip,
    lane: usize,
    /// Timeline in/out (inclusive), including any transition extension.
    tl_in: i64,
    tl_out: i64,
    /// Producer in/out (inclusive), including any transition extension: the cut into the
    /// thing this clip plays.
    p_in: i64,
    p_out: i64,
    /// True when this clip is emitted as a wrapper that has already made the cut (a
    /// sequence placement, or any frozen clip), rather than a producer the lane cuts
    /// directly. A wrapper starts at its own zero, which is the whole of what
    /// [`Plan::entry`] decides.
    wrapped: bool,
    /// Frames at the end of `p_in..=p_out` that the source does not have: emitted as a
    /// blank rather than asked for, since MLT would cut the entry short and move every
    /// later clip on the lane.
    short: i64,
    /// The producer frame a freeze holds, if the clip has one.
    held: Option<i64>,
    /// Frames added before/after the clip's own range for a dissolve. Effects are
    /// measured from the clip's own start, so keyframes are offset by `pre`.
    pre: i64,
    post: i64,
    producer_id: String,
}

impl Plan<'_> {
    /// The range to ask this clip's element for: what the lane playlist's entry cuts, and
    /// what its filters span. Derived rather than stored, so no site can reach for the
    /// wrong one of two ranges that are the same length at different offsets.
    fn entry(&self) -> (i64, i64) {
        if self.wrapped { (0, self.p_out - self.p_in) } else { (self.p_in, self.p_out) }
    }
}

fn compile_track(ctx: &Ctx, track: &Track, total: i64, w: &mut XmlWriter) -> Result<Option<CompiledTrack>, CompileError> {
    let fps = ctx.fps;
    let tid = &track.id;
    let streams = ctx.opts.streams;
    // What this track contributes to the graph being compiled; one that gives nothing (a
    // hidden overlay track, every overlay track in the sound's half) is left out. For a
    // sequence clip the audio question costs a walk of what it nests.
    let (has_video, has_audio) = ctx.project.track_streams(track, streams);
    if !has_video && !has_audio {
        return Ok(None);
    }

    // How each clip is extended by the transitions it takes part in.
    let mut ext: HashMap<&str, Ext> = HashMap::new();
    for x in &track.transitions {
        let d = fps.length(x.duration);
        let before = d / 2;
        ext.entry(x.from.as_str()).or_default().after = d - before;
        let to = ext.entry(x.to.as_str()).or_default();
        to.before = before;
        to.is_to = true;
    }

    // Plan lanes and frame ranges.
    let mut plans: Vec<Plan> = Vec::new();
    let mut prev_lane = 0usize;
    for (_, clip) in track.sorted_clips() {
        let item = ctx.item(clip)?;
        // Overlays without a bake are skipped (they are live DOM in preview).
        if item.is_overlay() && !ctx.opts.bakes.contains_key(&clip.id) {
            match ctx.opts.unbaked {
                UnbakedPolicy::Skip => continue,
                UnbakedPolicy::Error => return Err(CompileError::Unbaked(clip.id.clone())),
            }
        }
        let e = ext.get(clip.id.as_str()).copied().unwrap_or_default();
        // Lane 0 is the default; a clip only takes the other lane to overlap the clip it
        // dissolves from.
        let lane = if e.is_to { 1 - prev_lane } else { 0 };
        prev_lane = lane;

        let cf = fps.clip_frames(clip.start, clip.end);
        let tl_in = cf.in_ - e.before;
        let tl_out = cf.out + e.after;
        let len = tl_out - tl_in + 1;

        // Stills, colours and overlays are generated to fit and start at their own zero.
        let (p_in, p_out) = if item.is_timed_media() {
            // Producer time is warped by the speed; the handle is already in source time,
            // so it is subtracted after the warp.
            let sin = fps.frame(clip.source_in / clip.speed.abs()) - e.before;
            if sin < 0 {
                return Err(CompileError::Internal(format!("clip `{}` has no handle before its in point", clip.id)));
            }
            (sin, sin + len - 1)
        } else {
            (0, len - 1)
        };
        // What the source has. MLT cuts an entry that asks for more down to what there is,
        // which would shorten the lane and pull every later clip on it earlier, so the
        // frames past the end are asked of nobody: they are padded with a blank instead.
        let have = ctx.project.source_frames(clip);
        let short = have.map_or(0, |h| p_out + 1 - h).clamp(0, len);
        // A generated source starts at its own zero, `pre` frames before the clip.
        let held = clip.effects.iter().find_map(|fx| match fx {
            Effect::Freeze { t } => Some(ctx.project.held_frame(clip, *t, (e.before, e.after)).0 + if item.is_timed_media() { 0 } else { e.before }),
            _ => None,
        });
        let producer_id = format!("clip_{}", clip.id);
        let wrapped = item.is_sequence() || held.is_some();
        plans.push(Plan { clip, lane, tl_in, tl_out, p_in, p_out, wrapped, short, held, pre: e.before, post: e.after, producer_id });
    }
    if plans.is_empty() {
        return Ok(None);
    }

    // Emit one producer per clip.
    let mut blends = Vec::new();
    for p in &mut plans {
        p.producer_id = emit_clip_producer(ctx, p, w)?;
        for e in &p.clip.effects {
            if let Effect::Blend { mode } = e {
                if *mode != BlendMode::Normal {
                    blends.push((p.tl_in, p.tl_out, *mode));
                }
            }
        }
    }

    // Build lane playlists.
    let mut lanes: [Vec<Item>; 2] = [Vec::new(), Vec::new()];
    let mut cursor = [0i64, 0i64];
    for p in &plans {
        let l = p.lane;
        if p.tl_in < cursor[l] {
            return Err(CompileError::Internal(format!("clip `{}` overlaps the previous clip on its lane", p.clip.id)));
        }
        if p.tl_in > cursor[l] {
            lanes[l].push(Item::Blank(p.tl_in - cursor[l]));
        }
        let (in_, out) = p.entry();
        // A wrapper pads its own tail; a producer cut here is padded here.
        let short = if p.wrapped { 0 } else { p.short };
        lanes[l].extend(Item::padded_cut(&p.producer_id, in_, out, short));
        cursor[l] = p.tl_out + 1;
    }
    let two_lanes = !lanes[1].is_empty();
    for (l, items) in lanes.iter().enumerate() {
        if l == 1 && !two_lanes {
            break;
        }
        let suffix = if l == 0 { "a" } else { "b" };
        w.open("playlist", &[("id", format!("{tid}_{suffix}"))]);
        for it in items {
            it.write(w);
        }
        w.close("playlist");
    }

    let producer_id = if two_lanes {
        let tr_id = format!("track_{tid}");
        w.open("tractor", &[("id", tr_id.clone()), ("in", "0".into()), ("out", (total - 1).to_string())]);
        w.open("multitrack", &[]);
        w.empty("track", &[("producer", format!("{tid}_a"))]);
        w.empty("track", &[("producer", format!("{tid}_b"))]);
        w.close("multitrack");
        for x in &track.transitions {
            let Some(from) = plans.iter().find(|p| p.clip.id == x.from) else { continue };
            let Some(to) = plans.iter().find(|p| p.clip.id == x.to) else { continue };
            let span = [("in", to.tl_in.to_string()), ("out", from.tl_out.to_string())];
            let open = |w: &mut XmlWriter, prefix: &str, service: &str| {
                w.open("transition", &[("id", format!("{prefix}_{}_{}", x.from, x.to)), span[0].clone(), span[1].clone()]);
                w.property("mlt_service", service);
                w.property("a_track", from.lane.to_string());
                w.property("b_track", to.lane.to_string());
            };
            if streams.video() {
                open(w, "luma", "luma");
                w.property("progressive", "1");
                if x.kind == TransitionKind::Wipe {
                    let name = x.luma.as_deref().unwrap_or("wipe_left");
                    let path = lumas::resolve(name, &ctx.opts.root, &ctx.opts.cache_dir).map_err(|e| CompileError::Internal(format!("luma: {e}")))?;
                    w.property("resource", path.to_string_lossy());
                    w.property("softness", num(x.softness));
                }
                w.close("transition");
            }
            if streams.audio() {
                // Audio crossfade.
                open(w, "xfade", "mix");
                w.property("start", "0");
                w.property("end", "1");
                w.close("transition");
            }
        }
        w.close("tractor");
        tr_id
    } else {
        format!("{tid}_a")
    };

    let hide = match (has_video, has_audio) {
        (false, _) => Some("video"),
        (true, false) => Some("audio"),
        (true, true) => None,
    };
    Ok(Some(CompiledTrack { id: tid.clone(), producer_id, hide, has_video, has_audio, blends }))
}

/// One clip's element: the producer the lane cuts, or — for a sequence placement or a
/// frozen clip — a wrapper that makes the cut itself and starts at its own zero.
///
/// A freeze is a wrapper of its own, a tractor of two tracks over the clip's source: the
/// clip's own cut with its picture hidden (the sound running on), and the held frame
/// repeated with its sound hidden. Not MLT's `freeze` filter, which reads the "original
/// producer" and so held black for a sequence and deadlocked on a still. The clip's
/// filters go on the tractor, so they act on the held frame and keep moving.
///
/// Returns the id to cut, which is not always `producer_id`: see [`mask_start`].
fn emit_clip_producer(ctx: &Ctx, p: &Plan, w: &mut XmlWriter) -> Result<String, CompileError> {
    let clip = p.clip;
    let len = p.p_out - p.p_in + 1;
    let item = ctx.item(clip)?;
    // What the cut is made into: this clip's own producer, a sequence's tractor, or a
    // copy of the sequence carrying the sequence's own effects.
    let source = match &item.source {
        BinSource::Sequence(seq) => emit_sequence_effects(ctx, p, &clip.bin, seq, w),
        _ => {
            // A frozen clip's producer is its source and nothing more: the filters go on
            // the wrapper.
            let id = if p.held.is_some() { format!("{}_src", p.producer_id) } else { p.producer_id.clone() };
            emit_source(ctx, p, &id, w)?
        }
    };
    let cut = |w: &mut XmlWriter| Item::padded_cut(&source, p.p_in, p.p_out, p.short).for_each(|it| it.write(w));
    if let Some(frame) = p.held {
        let (sound, held) = (format!("{}_sound", p.producer_id), format!("{}_held", p.producer_id));
        w.open("playlist", &[("id", sound.clone())]);
        cut(w);
        w.close("playlist");
        w.open("playlist", &[("id", held.clone())]);
        w.empty("entry", &[("producer", source.clone()), ("in", frame.to_string()), ("out", frame.to_string()), ("repeat", len.to_string())]);
        w.close("playlist");
        w.open("tractor", &[("id", p.producer_id.clone()), ("in", "0".into()), ("out", (len - 1).to_string())]);
        w.open("multitrack", &[]);
        // No transition: a tractor shows its topmost track's picture and plays the sound of
        // the one that has any, which with each hiding the other is exactly the two halves.
        w.empty("track", &[("producer", sound), ("hide", "video".into())]);
        w.empty("track", &[("producer", held), ("hide", "audio".into())]);
        w.close("multitrack");
        Ok(emit_filters(ctx, p, "tractor", w))
    } else if item.is_sequence() {
        // A sequence is already a producer (its tractor), emitted once for the whole
        // document. This placement is a playlist that cuts it and hangs its own filters,
        // so a second placement of the same sequence is unaffected by them.
        w.open("playlist", &[("id", p.producer_id.clone())]);
        cut(w);
        Ok(emit_filters(ctx, p, "playlist", w))
    } else {
        Ok(source)
    }
}

/// What a placement of sequence `id` cuts: its tractor, or, when the sequence has effects
/// for this graph, a playlist of the whole tractor carrying them, one per placement, since
/// a limiter or an auto-level keeps state that two placements sharing one would interleave.
fn emit_sequence_effects(ctx: &Ctx, p: &Plan, id: &str, seq: &Sequence, w: &mut XmlWriter) -> String {
    let tractor = format!("seq_{id}");
    if !seq.effects.iter().any(|e| e.streams().meets(ctx.opts.streams)) {
        return tractor;
    }
    let total = ctx.fps.length(seq.duration());
    let own = format!("{}_seq", p.producer_id);
    w.open("playlist", &[("id", own.clone())]);
    w.empty("entry", &[("producer", tractor), ("in", "0".into()), ("out", (total - 1).to_string())]);
    emit_effects(ctx, w, &mut Host::new("playlist", &own), &Span { id: own.clone(), f_in: 0, f_out: total - 1, pre: 0, post: 0 }, seq.effects.iter(), 1.0);
    w.close("playlist");
    own
}

/// The producer for a clip's file, colour or overlay, as `id`: with the clip's filters,
/// unless it is the source of a wrapper that carries them. Returns the id to cut.
fn emit_source(ctx: &Ctx, p: &Plan, id: &str, w: &mut XmlWriter) -> Result<String, CompileError> {
    let clip = p.clip;
    let len = p.p_out - p.p_in + 1;
    // The producer spans 0..=p_out; the playlist entry cuts it to p_in..=p_out. Putting
    // `in` on the producer too would clamp its playtime and freeze the clip on one frame.
    let base = [("id", id.to_string()), ("in", "0".into()), ("out", p.p_out.to_string())];
    let finish = |w: &mut XmlWriter, tag: &'static str| {
        if p.wrapped {
            w.close(tag);
            return id.to_string();
        }
        emit_filters(ctx, p, tag, w)
    };

    Ok(match &ctx.item(clip)?.source {
        BinSource::File { path: media, kind, proxy } => {
            // A proxy stands in for the media only when asked, and only for the picture.
            let proxies = ctx.opts.proxies.as_ref().filter(|_| !ctx.opts.streams.audio());
            let stand_in = proxies.and_then(|made| {
                let own = proxy.as_deref().map(|p| resource_path(&ctx.opts.root, p));
                own.or_else(|| made.get(&clip.bin).map(|p| p.to_string_lossy().into_owned()))
            });
            let path = stand_in.unwrap_or_else(|| resource_path(&ctx.opts.root, media));
            let warped = (clip.speed - 1.0).abs() > 1e-9;
            let still = *kind == MediaKind::Image;
            // Plain media goes through a `chain` (MLT 7 avformat with link filters);
            // stills and time-warped media are classic producers.
            let tag = if still || warped { "producer" } else { "chain" };
            w.open(tag, &base);
            if still {
                w.property("mlt_service", "pixbuf");
                w.property("resource", &path);
                w.property("length", len.to_string());
                w.property("ttl", "1");
            } else if warped {
                w.property("mlt_service", "timewarp");
                w.property("resource", format!("{}:{}", num(clip.speed), path));
                w.property("warp_pitch", "1");
            } else {
                w.property("mlt_service", "avformat-novalidate");
                w.property("resource", &path);
            }
            // Switching a stream off at the decoder is what makes a half graph cheaper.
            if clip.muted || (!still && !ctx.opts.streams.audio()) {
                w.property("audio_index", "-1");
            }
            if !still && !ctx.opts.streams.video() {
                w.property("video_index", "-1");
            }
            finish(w, tag)
        }
        BinSource::Color { color } => {
            open_color(w, &base, &mlt_color(color), len);
            finish(w, "producer")
        }
        BinSource::Sequence(_) => return Err(CompileError::Internal(format!("clip `{}`: a sequence has no producer of its own", clip.id))),
        BinSource::Folder { .. } => return Err(CompileError::Internal(format!("clip `{}` places a folder", clip.id))),
        BinSource::Overlay { .. } => {
            let bake = ctx.opts.bakes.get(&clip.id).ok_or_else(|| CompileError::Unbaked(clip.id.clone()))?;
            w.open("producer", &base);
            if bake.is_still {
                w.property("mlt_service", "pixbuf");
                w.property("ttl", "1");
            } else {
                // One file per frame (`ttl`), numbered from 1 as the baker names them
                // (`begin`). Not `avformat`: docs/decisions.md, *Animated bakes are read with `qimage`*.
                w.property("mlt_service", "qimage");
                w.property("ttl", "1");
                w.property("begin", "1");
            }
            w.property("resource", bake.resource.to_string_lossy());
            w.property("length", len.to_string());
            w.property("mlt_image_format", "rgba");
            finish(w, "producer")
        }
    })
}

/// Open a `color` producer with an alpha channel: a sequence's background, or a colour clip.
fn open_color(w: &mut XmlWriter, attrs: &[(&str, String)], resource: &str, length: i64) {
    w.open("producer", attrs);
    w.property("mlt_service", "color");
    w.property("resource", resource);
    w.property("length", length.to_string());
    w.property("mlt_image_format", "rgba");
}

/// What effects are emitted against: the element whose id names the filters, the frames
/// they span, and how many of those are dissolve handle before and after the owner's own
/// range — which is where keyframe time and fades count from.
#[derive(Clone)]
struct Span {
    id: String,
    f_in: i64,
    f_out: i64,
    pre: i64,
    post: i64,
}

/// The element open for filters to go on.
struct Host {
    tag: &'static str,
    id: String,
    /// It carries a masked effect already, which is all it can take ([`mask_start`]). Never
    /// on a sequence's own effects, which are all sound: only a clip's element is wrapped.
    masked: bool,
}

impl Host {
    fn new(tag: &'static str, id: &str) -> Self {
        Host { tag, id: id.to_string(), masked: false }
    }

    /// Close this element and open a tractor over it, numbered as it is, for the filters
    /// that follow: a tractor gives a frame of its own, with the picture, sound and alpha of
    /// the one inside.
    fn wrap(&mut self, w: &mut XmlWriter, id: String, out: i64) {
        w.close(self.tag);
        w.open("tractor", &[("id", id.clone()), ("in", "0".into()), ("out", out.to_string())]);
        w.open("multitrack", &[]);
        w.empty("track", &[("producer", std::mem::replace(&mut self.id, id))]);
        w.close("multitrack");
        self.tag = "tractor";
    }
}

/// A clip's filters: a sequence placement's mute, then its entry's stage, then its own. They
/// go on the clip's element, open as a `tag`; this closes it and returns the id the lane cuts.
fn emit_filters(ctx: &Ctx, p: &Plan, tag: &'static str, w: &mut XmlWriter) -> String {
    let clip = p.clip;
    let mut host = Host::new(tag, &p.producer_id);
    let (f_in, f_out) = p.entry();
    let span = Span { id: p.producer_id.clone(), f_in, f_out, pre: p.pre, post: p.post };
    if ctx.opts.streams.audio() && clip.muted && ctx.item(clip).is_ok_and(|i| i.is_sequence()) {
        // A sequence has no decoder to switch off, the way `audio_index=-1` does for a
        // media file, so muting one is a filter. `MUTE_DB` rather than the `db(0)` floor:
        // that is -60 dB, which is quiet but audible against silence, and it has to stay
        // where it is for volume ramps to interpolate.
        w.open("filter", &[("id", format!("{}_mute", p.producer_id)), ("in", f_in.to_string()), ("out", f_out.to_string())]);
        w.property("mlt_service", "volume");
        w.property("level", MUTE_DB.to_string());
        w.close("filter");
    }

    // Two stages, each with its own gain: the entry's — what the source is, its grade or
    // its sound chain, the entry's volume folded into that chain's `volume` or else first,
    // so before its limiter — then the clip's, with the clip's volume the same way. An
    // entry with no effects and a volume of 1 has no stage.
    if let Some(item) = ctx.project.item(clip).filter(|i| !i.effects.is_empty() || i.volume != 1.0) {
        emit_effects(ctx, w, &mut host, &Span { id: format!("{}_entry", span.id), ..span.clone() }, item.effects.iter(), item.volume);
    }
    emit_effects(ctx, w, &mut host, &span, clip.effects.iter(), clip.volume);
    w.close(host.tag);
    host.id
}

/// `effects` as filters over `span`, those of them this graph carries, after a static
/// `volume` filter for `fader` — a linear gain, folded into a `volume` effect when there is
/// one, so a clip's own volume and the effect are one filter.
fn emit_effects<'e>(ctx: &Ctx, w: &mut XmlWriter, host: &mut Host, span: &Span, effects: impl Iterator<Item = &'e Effect> + Clone, fader: f64) {
    let fps = ctx.fps;
    let n = std::cell::Cell::new(0usize);
    let (f_in, f_out) = (span.f_in, span.f_out);
    let len = f_out - f_in + 1;
    // Open a `<filter>` with a unique id over an explicit frame range; the caller adds
    // properties and closes it.
    let open_at = |w: &mut XmlWriter, name: &str, service: &str, in_: i64, out: i64| {
        n.set(n.get() + 1);
        w.open("filter", &[("id", format!("{}_{name}{}", span.id, n.get())), ("in", in_.to_string()), ("out", out.to_string())]);
        w.property("mlt_service", service);
    };
    let open = |w: &mut XmlWriter, name: &str, service: &str| open_at(w, name, service, f_in, f_out);
    // Keyframe positions are relative to the owner's own start, i.e. `pre` frames in.
    let at = |t: f64| (fps.frame(t) + span.pre).clamp(0, len - 1);
    let streams = ctx.opts.streams;

    if streams.audio() && !effects.clone().any(|e| matches!(e, Effect::Volume { .. })) && (fader - 1.0).abs() > 1e-9 {
        open(w, "vol", "volume");
        w.property("level", num(db(fader)));
        w.close("filter");
    }
    for e in effects.filter(|e| e.streams().meets(streams)) {
        match e {
            Effect::Transform { x, y, scale, rotation, opacity, keyframes } => {
                open(w, "xform", "qtblend");
                w.property("compositing", "0");
                w.property("rect", anim(keyframes, &at, rect_str(ctx, *x, *y, *scale, *opacity), |k| {
                    rect_str(ctx, k.or("x", *x), k.or("y", *y), k.or("scale", *scale), k.or("opacity", *opacity))
                }));
                w.property("rotation", anim(keyframes, &at, num(*rotation), |k| num(k.or("rotation", *rotation))));
                // qtblend turns about the rect's top-left corner unless told otherwise, and
                // the preview turns about the centre. Written only when it ever turns, so a
                // transform that does not compiles as it did.
                if *rotation != 0.0 || keyframes.iter().any(|k| k.or("rotation", *rotation) != 0.0) {
                    w.property("rotate_center", "1");
                }
                w.close("filter");
            }
            Effect::Crop { left, right, top, bottom, radius, keyframes } => {
                open(w, "crop", "qtcrop");
                w.property("rect", anim(keyframes, &at, crop_rect(*left, *right, *top, *bottom), |k| {
                    crop_rect(k.or("left", *left), k.or("right", *right), k.or("top", *top), k.or("bottom", *bottom))
                }));
                // Written only when it is ever non-zero: qtcrop with `radius` set rounds
                // even a zero radius through a slower path.
                if *radius > 0.0 || keyframes.iter().any(|k| k.or("radius", *radius) > 0.0) {
                    w.property("radius", anim(keyframes, &at, num(*radius), |k| num(k.or("radius", *radius))));
                }
                w.close("filter");
            }
            Effect::Blur { radius, keyframes, mask } => {
                mask_start(w, host, span, &open, &at, ctx, mask.as_ref());
                open(w, "blur", "avfilter.gblur");
                // σ is half the radius; the live overlay preview's CSS `blur()` says the same.
                let sigma = |r: f64| num((r * ctx.scale / 2.0).max(0.01));
                let sigma = anim(keyframes, &at, sigma(*radius), |k| sigma(k.or("radius", *radius)));
                // Both axes, written out: MLT's avfilter wrapper does not leave `sigmaV` at
                // ffmpeg's "same as sigma", so without it the blur is horizontal only.
                w.property("av.sigma", &sigma);
                w.property("av.sigmaV", sigma);
                w.property("av.steps", "2");
                w.close("filter");
                mask_apply(w, &open, mask.as_ref());
            }
            Effect::Color { brightness, contrast, saturation, gamma, keyframes, mask } => {
                mask_start(w, host, span, &open, &at, ctx, mask.as_ref());
                open(w, "color", "avfilter.eq");
                for (name, stat) in [("brightness", *brightness), ("contrast", *contrast), ("saturation", *saturation), ("gamma", *gamma)] {
                    w.property(&format!("av.{name}"), anim(keyframes, &at, num(stat), |k| num(k.or(name, stat))));
                }
                w.close("filter");
                mask_apply(w, &open, mask.as_ref());
            }
            Effect::Grade(g) => {
                // A grade is one LUT, computed by kuma (`luts.rs`), or a keyed one's parts
                // with its light moving as a gain per channel before the last of them
                // (`Grade::keyed_parts`). A grade that changes nothing is no filter at all,
                // and needs no mask.
                let keyed = !g.keyframes.is_empty();
                let paths: Vec<Option<&PathBuf>> = luts::parts(g).iter().map(|p| ctx.luts.get(&grade_key(p)).and_then(Option::as_ref)).collect();
                if !keyed && paths.iter().all(Option::is_none) {
                    continue;
                }
                let lut = |w: &mut XmlWriter, path: Option<&PathBuf>| {
                    if let Some(path) = path {
                        open(w, "grade", "avfilter.lut3d");
                        w.property("av.file", path.to_string_lossy());
                        w.property("av.interp", "tetrahedral");
                        w.close("filter");
                    }
                };
                let (rest, input) = paths.split_last().expect("a grade is one part at least");
                mask_start(w, host, span, &open, &at, ctx, g.mask.as_ref());
                for path in input {
                    lut(w, *path);
                }
                if keyed {
                    open(w, "light", "avfilter.colorchannelmixer");
                    let scale = |k: Option<&Keyframe>| {
                        let [t, m, e] = g.light_at(k);
                        grade::light_scale(t, m, e)
                    };
                    for (i, channel) in ["rr", "gg", "bb"].into_iter().enumerate() {
                        w.property(&format!("av.{channel}"), anim(&g.keyframes, &at, num(scale(None)[i]), |k| num(scale(Some(k))[i])));
                    }
                    w.close("filter");
                }
                lut(w, *rest);
                mask_apply(w, &open, g.mask.as_ref());
            }
            Effect::Fade { fade_in, fade_out } | Effect::AudioFade { fade_in, fade_out } => {
                // Fades span the clip's own range, not the dissolve handles. The picture
                // ramps its alpha. The sound ramps MLT's `volume` from `gain` to `end`
                // across the filter's own range, in linear amplitude — true silence at the
                // silent end, where a `level` ramp in dB would stop at the -60 dB floor.
                let sound = matches!(e, Effect::AudioFade { .. });
                let (name, service) = if sound { ("afade", "volume") } else { ("fade", "brightness") };
                let ramp = |w: &mut XmlWriter, from: &str, to: &str| {
                    if sound {
                        w.property("gain", from);
                        w.property("end", to);
                    } else {
                        w.property("alpha", format!("0={from};-1={to}"));
                    }
                    w.close("filter");
                };
                let (own_in, own_out) = (f_in + span.pre, f_out - span.post);
                let own_len = own_out - own_in + 1;
                // At least two frames. A one-frame fade on a clip whose range starts at
                // frame 0 is a filter at `in="0" out="0"`, which MLT reads as no range at
                // all: a 0.05 s fade-in silenced 93 s of music. A ramp needs two frames
                // anyway, and one frame of it drew the same frame 0 at 0 as two do. Only a
                // one-frame clip is left with one, and there the whole clip is that frame.
                let length = |secs: f64| fps.length(secs).max(2).min(own_len);
                if *fade_in > 0.0 {
                    let fi = length(*fade_in);
                    open_at(w, &format!("{name}in"), service, own_in, own_in + fi - 1);
                    ramp(w, "0", "1");
                }
                if *fade_out > 0.0 {
                    let fo = length(*fade_out);
                    open_at(w, &format!("{name}out"), service, own_out - fo + 1, own_out);
                    ramp(w, "1", "0");
                }
            }
            Effect::Volume { gain, keyframes } => {
                open(w, "vol", "volume");
                // The clip's own volume folded in, so the placement's fader and this gain
                // are one filter; a key without `gain` holds the static one.
                w.property("level", anim(keyframes, &at, num(db(gain * fader)), |k| num(db(k.or("gain", *gain) * fader))));
                w.close("filter");
            }
            Effect::Limiter { ceiling, attack, release } => {
                open(w, "limit", "avfilter.alimiter");
                w.property("av.limit", num(10f64.powf(ceiling / 20.0)));
                w.property("av.attack", num(*attack));
                w.property("av.release", num(*release));
                // ffmpeg's default levels what it limited back up to the ceiling; making
                // the sound louder is the gain stage's job, in front of this.
                w.property("av.level", "0");
                w.close("filter");
            }
            Effect::AutoLevel { target, window, max_gain, min_gain } => {
                open(w, "level", "dynamic_loudness");
                w.property("target_loudness", num(*target));
                w.property("window", num(*window));
                w.property("max_gain", num(*max_gain));
                w.property("min_gain", num(*min_gain));
                w.close("filter");
            }
            Effect::HighPass { freq, poles } => {
                open(w, "hipass", "avfilter.highpass");
                w.property("av.f", num(*freq));
                w.property("av.p", poles.to_string());
                w.close("filter");
            }
            Effect::Eq { bands } => {
                // A peaking band per filter, width in octaves. ffmpeg's `equalizer` is a
                // biquad, so the bands cost nothing in latency.
                for b in bands {
                    open(w, "eq", "avfilter.equalizer");
                    w.property("av.f", num(b.freq));
                    w.property("av.t", "o");
                    w.property("av.w", num(b.width));
                    w.property("av.g", num(b.gain));
                    w.close("filter");
                }
            }
            Effect::Compressor { threshold, ratio, attack, release, knee, makeup } => {
                // `acompressor` takes the threshold and makeup as linear gains, the knee in dB.
                open(w, "comp", "avfilter.acompressor");
                w.property("av.threshold", num(10f64.powf(threshold / 20.0)));
                w.property("av.ratio", num(*ratio));
                w.property("av.attack", num(*attack));
                w.property("av.release", num(*release));
                w.property("av.knee", num(*knee));
                w.property("av.makeup", num(10f64.powf(makeup / 20.0)));
                w.close("filter");
            }
            Effect::Mlt { service, properties } => {
                open(w, "mlt", service);
                for (k, v) in properties {
                    w.property(k, v);
                }
                w.close("filter");
            }
            Effect::Blend { .. } => {} // handled on the track's compositing transition
            Effect::Freeze { .. } => {} // handled by the clip's wrapper, `emit_clip_producer`
        }
    }
}

/// An animated property: the static value when there are no keys, else one
/// `frame{op}value` per key. `value_of` says what the property is *at* a key, and is where
/// "a parameter the key leaves out means the static value" is spelled out, once per
/// property. The operator is the key's own ease, and MLT reads it as how this key reaches
/// the next: `=` a straight line, `|=` a hold, `~=` a curve through the neighbours.
fn anim(keys: &[Keyframe], at: &dyn Fn(f64) -> i64, stat: String, value_of: impl Fn(&Keyframe) -> String) -> String {
    if keys.is_empty() {
        return stat;
    }
    keys.iter().map(|k| format!("{}{}{}", at(k.t), ease_op(k.ease), value_of(k))).collect::<Vec<_>>().join(";")
}

/// The operator MLT writes an ease with in an animation string.
fn ease_op(ease: Ease) -> &'static str {
    match ease {
        Ease::Linear => "=",
        Ease::Hold => "|=",
        Ease::Smooth => "~=",
    }
}

/// qtcrop `rect` = "left%/top%:width%xheight%", from fractions cut off each edge.
fn crop_rect(left: f64, right: f64, top: f64, bottom: f64) -> String {
    format!("{}%/{}%:{}%x{}%", num(left * 100.0), num(top * 100.0), num((1.0 - left - right) * 100.0), num((1.0 - top - bottom) * 100.0))
}

/// Where a masked effect starts: `mask_start` keeps the frame as it is and cuts the shape
/// out of a copy with `rotoscoping`, which the effect then works on. Nothing without a mask.
///
/// MLT (7.36) keeps the first copy it takes of a frame and never another, so a second pair
/// on the same element would be laid over the first pair's: each masked effect after the
/// first goes on a tractor of its own, whose frame has none yet.
fn mask_start(w: &mut XmlWriter, host: &mut Host, span: &Span, open: &dyn Fn(&mut XmlWriter, &str, &str), at: &dyn Fn(f64) -> i64, ctx: &Ctx, mask: Option<&Mask>) {
    let Some(m) = mask else { return };
    if host.masked {
        host.wrap(w, format!("{}_over", host.id), span.f_out);
    }
    host.masked = true;
    open(w, "mask", "mask_start");
    w.property("filter", "rotoscoping");
    w.property("filter.mode", "alpha");
    // The shape within the alpha the frame already has, so a masked effect on a picture
    // with holes leaves them.
    w.property("filter.alpha_operation", "min");
    let (width, height) = (ctx.project.width as f64, ctx.project.height as f64);
    // A moving mask is a spline per key, by frame, which `rotoscoping` moves between in
    // straight lines — as the mask's keys say it does. The frames are the element's own, not
    // counted from the filter's `in` as every MLT animation's are.
    let spline = if m.keyframes.is_empty() {
        mask_spline(m, width, height)
    } else {
        let keys: Vec<String> = m.keyframes.iter().map(|k| format!("\"{}\":{}", span.f_in + at(k.t), mask_spline(&m.at_key(k), width, height))).collect();
        format!("{{{}}}", keys.join(","))
    };
    w.property("filter.spline", spline);
    if m.invert {
        w.property("filter.invert", "1");
    }
    // `rotoscoping` blurs the matte: three passes of a box `feather` wide spread the edge
    // over about four times that, centred on the shape's edge — measured, and what the
    // live preview draws.
    let feather = (m.feather * ctx.scale / 4.0).round();
    if m.feather > 0.0 {
        w.property("filter.feather", num(feather.max(1.0)));
        w.property("filter.feather_passes", "3");
    }
    w.close("filter");
}

/// Where a masked effect ends: its result, through the shape, over the frame from before it.
fn mask_apply(w: &mut XmlWriter, open: &dyn Fn(&mut XmlWriter, &str, &str), mask: Option<&Mask>) {
    if mask.is_none() {
        return;
    }
    open(w, "unmask", "mask_apply");
    w.property("transition", "qtblend");
    w.close("filter");
}

/// `mask`'s shape as the Bézier spline `rotoscoping` reads — `[handle, point, handle]` per
/// point, in fractions of the frame: a rectangle's corners, or an ellipse as four arcs (the
/// handles a third of the way along each, scaled by the circle constant).
fn mask_spline(m: &Mask, width: f64, height: f64) -> String {
    let (rx, ry) = (m.w / 2.0, m.h / 2.0);
    let (cx, cy) = (m.x + rx, m.y + ry);
    let (sin, cos) = m.rotation.to_radians().sin_cos();
    // Composition pixels about the centre → turned (clockwise on screen, y being down) →
    // a fraction of the frame.
    let at = |x: f64, y: f64| format!("[{},{}]", num((cx + x * cos - y * sin) / width), num((cy + x * sin + y * cos) / height));
    let k = 0.552_284_749_830_793_6;
    let points: Vec<[(f64, f64); 3]> = match m.shape {
        MaskShape::Rectangle => [(-rx, -ry), (rx, -ry), (rx, ry), (-rx, ry)].map(|p| [p, p, p]).to_vec(),
        MaskShape::Ellipse => vec![
            [(rx, -k * ry), (rx, 0.0), (rx, k * ry)],
            [(k * rx, ry), (0.0, ry), (-k * rx, ry)],
            [(-rx, k * ry), (-rx, 0.0), (-rx, -k * ry)],
            [(-k * rx, -ry), (0.0, -ry), (k * rx, -ry)],
        ],
    };
    let points: Vec<String> = points.iter().map(|p| format!("[{}]", p.map(|(x, y)| at(x, y)).join(","))).collect();
    format!("[{}]", points.join(","))
}

/// qtblend `rect` = "x y w h opacity" in profile pixels, from centre-relative offsets.
fn rect_str(ctx: &Ctx, x: f64, y: f64, scale: f64, opacity: f64) -> String {
    let w = ctx.pw as f64 * scale;
    let h = ctx.ph as f64 * scale;
    let rx = (ctx.pw as f64 - w) / 2.0 + x * ctx.scale;
    let ry = (ctx.ph as f64 - h) / 2.0 + y * ctx.scale;
    format!("{} {} {} {} {}", num(rx), num(ry), num(w), num(h), num(opacity.clamp(0.0, 1.0)))
}

/// The compositing mode over `0..total` as inclusive spans of one Qt mode each, tiling the
/// timeline. A clip's mode is reset to normal after it ends unless another blended clip
/// covers that frame. Not an animation string: qtblend reads `compositing` as an integer,
/// and `0|=14` parses as 0, which rendered every blend mode as normal.
fn blend_spans(blends: &[(i64, i64, BlendMode)], total: i64) -> Vec<(i64, i64, i32)> {
    let mut kf: BTreeMap<i64, i32> = BTreeMap::new();
    kf.insert(0, 0);
    for (_, out, _) in blends {
        let next = out + 1;
        if next < total && !blends.iter().any(|(i, o, _)| (*i..=*o).contains(&next)) {
            kf.insert(next, 0);
        }
    }
    for (in_, _, mode) in blends {
        kf.insert(*in_, qt_mode(*mode));
    }
    let mut keys: Vec<(i64, i32)> = kf.into_iter().filter(|(k, _)| *k < total).collect();
    keys.dedup_by_key(|(_, mode)| *mode);
    keys.iter().enumerate().map(|(n, &(from, mode))| (from, keys.get(n + 1).map_or(total - 1, |(k, _)| k - 1), mode)).collect()
}

/// Qt `QPainter::CompositionMode` numbers used by qtblend.
fn qt_mode(m: BlendMode) -> i32 {
    match m {
        BlendMode::Normal => 0,
        BlendMode::Multiply => 13,
        BlendMode::Screen => 14,
        BlendMode::Overlay => 15,
        BlendMode::Darken => 16,
        BlendMode::Lighten => 17,
        BlendMode::ColorDodge => 18,
        BlendMode::ColorBurn => 19,
        BlendMode::HardLight => 20,
        BlendMode::SoftLight => 21,
        BlendMode::Difference => 22,
        BlendMode::Exclusion => 23,
    }
}

/// Level for a muted clip: far enough below the `db` floor to reach digital silence.
/// Measured — `volume` at -60 dB still reads -87 dB out of the encoder, -200 reads -91,
/// which is the floor a fully silent file gives.
const MUTE_DB: i32 = -200;

fn db(gain: f64) -> f64 {
    if gain <= 0.001 {
        -60.0
    } else {
        20.0 * gain.log10()
    }
}

/// `#rgb` / `#rgba` / `#rrggbb` / `#rrggbbaa` (validated upstream) → MLT `0xRRGGBBAA`.
fn mlt_color(css: &str) -> String {
    let hex = css.trim_start_matches('#');
    let mut full: String = if hex.len() <= 4 { hex.chars().flat_map(|c| [c, c]).collect() } else { hex.to_string() };
    if full.len() == 6 {
        full.push_str("ff");
    }
    format!("0x{full}")
}

fn resource_path(root: &Path, p: &str) -> String {
    let path = Path::new(p);
    if path.is_absolute() {
        p.to_string()
    } else {
        root.join(path).to_string_lossy().into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn colour_conversion() {
        assert_eq!(mlt_color("#ff4f00"), "0xff4f00ff");
        assert_eq!(mlt_color("#ff4f00cc"), "0xff4f00cc");
        assert_eq!(mlt_color("#abc"), "0xaabbccff");
        assert_eq!(mlt_color("#abcd"), "0xaabbccdd");
    }

    #[test]
    fn blend_spans_tile_the_timeline() {
        assert_eq!(blend_spans(&[], 450), [(0, 449, 0)]);
        assert_eq!(blend_spans(&[(0, 449, BlendMode::Screen)], 450), [(0, 449, 14)]);
        assert_eq!(blend_spans(&[(60, 239, BlendMode::Screen)], 450), [(0, 59, 0), (60, 239, 14), (240, 449, 0)]);
        // A dissolve overlaps two blended clips: no reset inside the second one, and one
        // span for both when the mode is the same.
        let s = blend_spans(&[(0, 164, BlendMode::Screen), (135, 239, BlendMode::Screen)], 450);
        assert_eq!(s, [(0, 239, 14), (240, 449, 0)]);
        let s = blend_spans(&[(0, 164, BlendMode::Screen), (135, 239, BlendMode::SoftLight)], 450);
        assert_eq!(s, [(0, 134, 14), (135, 239, 21), (240, 449, 0)]);
    }

    /// A project from `{bin, tracks}`, with `tracks` folded into the master sequence.
    fn project(v: serde_json::Value) -> Project {
        let mut v = v;
        if let Some(tracks) = v.as_object_mut().and_then(|o| o.remove("tracks")) {
            v["bin"]["main"] = json!({ "source": { "tracks": tracks } });
        }
        serde_json::from_value(v).unwrap()
    }

    /// A keyframe's `ease` is the operator MLT reads it with, and it governs the segment
    /// that *follows* the key — which is why the last one's never shows up as anything.
    #[test]
    fn keyframe_ease_is_the_mlt_operator() {
        let p = project(json!({
            "fps": 30, "bin": { "x": { "source": { "path": "x.mp4" } } },
            "tracks": [{ "id": "v1", "clips": [{ "id": "a", "start": 0, "end": 4, "bin": "x", "effects": [
                { "type": "transform", "keyframes": [
                    { "t": 0, "scale": 1, "ease": "hold" },
                    { "t": 1, "scale": 2, "ease": "smooth" },
                    { "t": 2, "scale": 1 }
                ] },
                { "type": "volume", "keyframes": [
                    { "t": 0, "gain": 1, "ease": "hold" },
                    { "t": 2, "gain": 1 }
                ] }
            ] }]}]
        }));
        let xml = compile(&p, &CompileOptions::new("/proj")).unwrap();
        let rect = xml.split(r#"<property name="rect">"#).nth(1).unwrap().split('<').next().unwrap();
        assert_eq!(rect.split(';').map(|s| s.split(' ').next().unwrap()).collect::<Vec<_>>(), ["0|=0", "30~=-960", "60=0"], "{xml}");
        assert!(xml.contains(r#"<property name="rotation">0|=0;30~=0;60=0</property>"#), "{xml}");
        assert!(!xml.contains("rotate_center"), "nothing turns, so nothing says where about: {xml}");
        assert!(xml.contains(r#"<property name="level">0|=0;60=0</property>"#), "{xml}");
    }

    /// Every keyframed kind animates through the same helper, so each MLT property it owns
    /// gets one `frame{op}value` per key with the statics filling in what a key leaves out.
    #[test]
    fn crop_blur_and_color_animate_like_a_transform() {
        let p = project(json!({
            "fps": 30, "bin": { "x": { "source": { "path": "x.mp4" } } },
            "tracks": [{ "id": "v1", "clips": [{ "id": "a", "start": 0, "end": 4, "bin": "x", "effects": [
                { "type": "crop", "left": 0.1, "keyframes": [ { "t": 0, "left": 0.1 }, { "t": 1, "left": 0.3, "radius": 0.5 } ] },
                { "type": "blur", "radius": 4, "keyframes": [ { "t": 0, "radius": 0, "ease": "smooth" }, { "t": 2, "radius": 20 } ] },
                { "type": "color", "contrast": 1.5, "keyframes": [ { "t": 0, "brightness": -0.5 }, { "t": 2, "brightness": 0.5 } ] }
            ] }]}]
        }));
        let xml = compile(&p, &CompileOptions::new("/proj")).unwrap();
        // Crop: `right` stays the static 0 in both keys; `radius` is written because a key
        // makes it non-zero, and is the static 0 in the key that leaves it out.
        assert!(xml.contains(r#"<property name="rect">0=10%/0%:90%x100%;30=30%/0%:70%x100%</property>"#), "{xml}");
        assert!(xml.contains(r#"<property name="radius">0=0;30=0.5</property>"#), "{xml}");
        // Blur: sigma is radius/2 at full size, floored at 0.01, and the smooth key curves.
        assert!(xml.contains(r#"<property name="av.sigma">0~=0.01;60=10</property>"#), "{xml}");
        assert!(xml.contains(r#"<property name="av.sigmaV">0~=0.01;60=10</property>"#), "vertically too: {xml}");
        // Color: the keyed parameter animates, the others stay static.
        assert!(xml.contains(r#"<property name="av.brightness">0=-0.5;60=0.5</property>"#), "{xml}");
        assert!(xml.contains(r#"<property name="av.contrast">0=1.5;60=1.5</property>"#), "{xml}");
    }

    /// A grade is one `lut3d` over a LUT in the cache, shared by the clips that grade alike;
    /// a neutral grade is no filter, and the sound's half graph writes no LUT at all.
    #[test]
    fn a_grade_is_one_lut_and_a_neutral_one_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let warm = json!({ "type": "grade", "temperature": 0.4, "saturation": 0.8 });
        let p = project(json!({
            "fps": 30, "bin": { "x": { "source": { "path": "x.mp4" } } },
            "tracks": [{ "id": "v1", "clips": [
                { "id": "a", "start": 0, "end": 2, "bin": "x", "effects": [warm] },
                { "id": "b", "start": 2, "end": 4, "bin": "x", "effects": [warm] },
                { "id": "c", "start": 4, "end": 6, "bin": "x", "effects": [{ "type": "grade" }] }
            ]}]
        }));
        let mut opts = CompileOptions::new(dir.path());
        opts.cache_dir = dir.path().join("cache");
        let xml = compile(&p, &opts).unwrap();
        assert_eq!(xml.matches("avfilter.lut3d").count(), 2, "{xml}");
        let written: Vec<_> = std::fs::read_dir(dir.path().join("cache/luts")).unwrap().collect();
        assert_eq!(written.len(), 1, "two clips graded alike share one file");
        assert!(xml.contains(r#"<property name="av.interp">tetrahedral</property>"#), "{xml}");

        let sound = tempfile::tempdir().unwrap();
        let mut opts = CompileOptions::new(sound.path());
        opts.cache_dir = sound.path().join("cache");
        opts.streams = Streams::Audio;
        let xml = compile(&p, &opts).unwrap();
        assert!(!xml.contains("lut3d") && !sound.path().join("cache").exists(), "{xml}");
    }

    /// A masked effect is its filter between `mask_start` and `mask_apply`; a masked grade
    /// is the LUT the same grade unmasked uses, and a mask on nothing is nothing.
    #[test]
    fn a_mask_wraps_its_effect_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let mask = json!({ "shape": "rectangle", "x": 480, "y": 270, "w": 960, "h": 540, "feather": 40, "invert": true });
        let p = project(json!({
            "fps": 30, "width": 1920, "height": 1080, "bin": { "x": { "source": { "path": "x.mp4" } } },
            "tracks": [{ "id": "v1", "clips": [
                { "id": "a", "start": 0, "end": 2, "bin": "x", "effects": [
                    { "type": "grade", "exposure": 1, "mask": mask },
                    { "type": "blur", "radius": 8 },
                    { "type": "grade", "mask": mask }
                ] },
                { "id": "b", "start": 2, "end": 4, "bin": "x", "effects": [{ "type": "grade", "exposure": 1 }] }
            ]}]
        }));
        let mut opts = CompileOptions::new(dir.path());
        opts.cache_dir = dir.path().join("cache");
        let xml = compile(&p, &opts).unwrap();
        assert_eq!((xml.matches("mask_start").count(), xml.matches("mask_apply").count()), (1, 1), "{xml}");
        let (start, lut, apply, blur) = (xml.find("mask_start").unwrap(), xml.find("lut3d").unwrap(), xml.find("mask_apply").unwrap(), xml.find("gblur").unwrap());
        assert!(start < lut && lut < apply && apply < blur, "the mask is around the grade alone: {xml}");
        assert_eq!(std::fs::read_dir(dir.path().join("cache/luts")).unwrap().count(), 1, "masked or not, one grade is one LUT");
        // The frame's middle quarter, as fractions, corners as their own handles; outside it.
        assert!(xml.contains(r#"<property name="filter.spline">[[[0.25,0.25],[0.25,0.25],[0.25,0.25]],[[0.75,0.25],[0.75,0.25],[0.75,0.25]],[[0.75,0.75],[0.75,0.75],[0.75,0.75]],[[0.25,0.75],[0.25,0.75],[0.25,0.75]]]</property>"#), "{xml}");
        assert!(xml.contains(r#"<property name="filter.invert">1</property>"#) && xml.contains(r#"<property name="filter.feather">10</property>"#), "{xml}");
        assert!(xml.contains(r#"<property name="transition">qtblend</property>"#), "{xml}");
    }

    /// An entry's grade comes before every placement's own effects, on each placement.
    #[test]
    fn an_entrys_grade_comes_first_on_every_placement() {
        let dir = tempfile::tempdir().unwrap();
        let p = project(json!({
            "fps": 30, "bin": { "x": { "source": { "path": "x.mp4" }, "effects": [{ "type": "grade", "log": "s-log3-cine" }] } },
            "tracks": [{ "id": "v1", "clips": [
                { "id": "a", "start": 0, "end": 2, "bin": "x", "effects": [{ "type": "blur", "radius": 2 }] },
                { "id": "b", "start": 2, "end": 4, "bin": "x" }
            ]}]
        }));
        let mut opts = CompileOptions::new(dir.path());
        opts.cache_dir = dir.path().join("cache");
        opts.logs = vec![PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../library/logs"))];
        let xml = compile(&p, &opts).unwrap();
        assert_eq!(xml.matches("lut3d").count(), 2, "{xml}");
        assert!(xml.find("clip_a_entry_grade").unwrap() < xml.find("clip_a_blur").unwrap(), "{xml}");
        assert!(xml.contains("clip_b_entry_grade"), "{xml}");
    }

    /// A keyed grade's light is a gain that moves, between its input conversion and the rest
    /// of it, each a LUT; an unkeyed grade stays one LUT.
    #[test]
    fn a_keyed_grade_moves_its_light_between_its_luts() {
        let dir = tempfile::tempdir().unwrap();
        let p = project(json!({
            "fps": 30, "bin": { "x": { "source": { "path": "x.mp4" } } },
            "tracks": [{ "id": "v1", "clips": [
                { "id": "a", "start": 0, "end": 4, "bin": "x", "effects": [
                    { "type": "grade", "log": "v-log", "contrast": 1.1, "exposure": 1, "keyframes": [{ "t": 0 }, { "t": 2, "exposure": 0, "temperature": 1 }] }
                ] }
            ]}]
        }));
        let mut opts = CompileOptions::new(dir.path());
        opts.logs = vec![PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../library/logs"))];
        opts.cache_dir = dir.path().join("cache");
        let xml = compile(&p, &opts).unwrap();
        let (input, light, rest) = (xml.find("lut3d").unwrap(), xml.find("colorchannelmixer").unwrap(), xml.rfind("lut3d").unwrap());
        assert!(input < light && light < rest, "{xml}");
        assert_eq!(std::fs::read_dir(dir.path().join("cache/luts")).unwrap().count(), 2, "the conversion and the rest");
        // The first key leaves the light out, so it is the static stop up: 2^(1/2.4) a
        // channel; the second is a degree warmer with no exposure.
        let one = 2f64.powf(1.0 / 2.4);
        let warm = grade::light_scale(1.0, 0.0, 0.0);
        assert!(xml.contains(&format!(r#"<property name="av.rr">0={};60={}</property>"#, num(one), num(warm[0]))), "{xml}");
        assert!(xml.contains(&format!(r#"<property name="av.bb">0={};60={}</property>"#, num(one), num(warm[2]))), "{xml}");
    }

    /// An ellipse is four arcs through the middles of its rectangle's sides, and turning it
    /// turns them about its centre, in pixels — so a circle stays round on a wide frame.
    #[test]
    fn an_ellipse_is_four_arcs_and_turns_about_its_centre() {
        let circle = Mask { shape: MaskShape::Ellipse, x: 0.0, y: 0.0, w: 100.0, h: 100.0, rotation: 0.0, feather: 0.0, invert: false, keyframes: vec![] };
        let points = |m: &Mask| -> Vec<Vec<[f64; 2]>> { serde_json::from_str(&mask_spline(m, 200.0, 100.0)).unwrap() };
        let p = points(&circle);
        assert_eq!(p.len(), 4);
        assert_eq!(p[0][1], [0.5, 0.5], "the right of a circle at (50, 50) on a 200×100 frame");
        assert_eq!(p[1][1], [0.25, 1.0], "then its bottom");
        let turned = points(&Mask { rotation: 90.0, ..circle.clone() });
        assert!((turned[0][1][0] - 0.25).abs() < 1e-6 && (turned[0][1][1] - 1.0).abs() < 1e-6, "a quarter turn clockwise puts the right at the bottom: {turned:?}");
    }

    /// A sound fade is a gain ramp over the clip's own first and last frames, from and to
    /// true silence; a static volume is one level with the clip's fader folded in.
    #[test]
    fn a_sound_fades_and_a_volume_holds_still_until_keyed() {
        let p = project(json!({
            "fps": 30, "bin": { "x": { "source": { "path": "x.mp4" } } },
            "tracks": [{ "id": "v1", "clips": [{ "id": "a", "start": 0, "end": 4, "bin": "x", "volume": 0.5, "effects": [
                { "type": "audio_fade", "in": 1, "out": 0.5 },
                { "type": "volume", "gain": 0.5 }
            ] }]}]
        }));
        let xml = compile(&p, &CompileOptions::new("/proj")).unwrap();
        let filter = |name: &str| xml.split(&format!(r#"<filter id="clip_a_{name}"#)).nth(1).unwrap().split("</filter>").next().unwrap().to_string();
        let fade_in = filter("afadein");
        assert!(fade_in.contains(r#"in="0" out="29""#) && fade_in.contains(r#"<property name="gain">0</property>"#) && fade_in.contains(r#"<property name="end">1</property>"#), "{xml}");
        let fade_out = filter("afadeout");
        assert!(fade_out.contains(r#"in="105" out="119""#) && fade_out.contains(r#"<property name="end">0</property>"#), "{xml}");
        // 0.5 × 0.5 is a quarter, which is -12 dB; and one volume filter, not the clip's
        // own beside the effect's.
        let vol = filter("vol");
        assert!(vol.contains(r#"<property name="level">-12.0412</property>"#), "{xml}");
        assert_eq!(xml.matches(r#"<property name="mlt_service">volume</property>"#).count(), 3, "{xml}");
        // Neither acts on the picture, so the picture's half has none of them.
        let mut picture = CompileOptions::new("/proj");
        picture.streams = Streams::Video;
        assert!(!compile(&p, &picture).unwrap().contains(">volume<"));
    }

    /// A fade shorter than two frames is written as two. As one, on a clip starting at
    /// frame 0 it was a filter at `in="0" out="0"`, which MLT reads as unbounded, so a
    /// 0.02 s fade-in on the opening music ramped over the whole clip. No filter in any
    /// compile may have that range unless its clip is one frame long.
    #[test]
    fn a_fade_under_two_frames_is_two_frames() {
        let p = project(json!({
            "fps": 30, "bin": { "x": { "source": { "path": "x.mp4" } }, "song": { "source": { "path": "song.wav", "kind": "audio" } } },
            "tracks": [
                { "id": "v1", "clips": [{ "id": "a", "start": 0, "end": 90, "bin": "x", "effects": [
                    { "type": "fade", "in": 0.02, "out": 0.02 }
                ] }] },
                { "id": "a1", "kind": "audio", "clips": [{ "id": "m", "start": 0, "end": 93, "bin": "song", "effects": [
                    { "type": "audio_fade", "in": 0.02, "out": 0.01 }
                ] }] }
            ]
        }));
        let xml = compile(&p, &CompileOptions::new("/proj")).unwrap();
        let range = |id: &str| xml.split(&format!(r#"<filter id="{id}""#)).nth(1).unwrap().split('>').next().unwrap().trim().to_string();
        assert_eq!(range("clip_a_fadein1"), r#"in="0" out="1""#, "{xml}");
        assert_eq!(range("clip_a_fadeout2"), r#"in="2698" out="2699""#, "{xml}");
        assert_eq!(range("clip_m_afadein1"), r#"in="0" out="1""#, "{xml}");
        assert_eq!(range("clip_m_afadeout2"), r#"in="2788" out="2789""#, "{xml}");
        assert!(!xml.contains(r#"in="0" out="0""#), "{xml}");
    }

    /// An entry's volume is a gain of its own, before the clip's fader and its Volume
    /// effect's gain and keys: the two stages multiply.
    #[test]
    fn an_entry_volume_multiplies_the_clips() {
        let p = project(json!({
            "fps": 30,
            "bin": { "song": { "source": { "path": "song.wav", "kind": "audio" }, "volume": 0.5 } },
            "tracks": [{ "id": "a1", "kind": "audio", "clips": [
                { "id": "a", "start": 0, "end": 2, "bin": "song", "volume": 0.5 },
                { "id": "b", "start": 2, "end": 4, "bin": "song", "effects": [ { "type": "volume", "keyframes": [ { "t": 0, "gain": 1 } ] } ] }
            ]}]
        }));
        let xml = compile(&p, &CompileOptions::new("/proj")).unwrap();
        let level = |id: &str| xml.split(&format!(r#"<filter id="clip_{id}_vol"#)).nth(1).unwrap().split(r#"<property name="level">"#).nth(1).unwrap().split('<').next().unwrap().to_string();
        assert_eq!((level("a_entry"), level("a")), ("-6.0206".to_string(), "-6.0206".to_string()), "{xml}");
        assert_eq!((level("b_entry"), level("b")), ("-6.0206".to_string(), "0=0".to_string()), "{xml}");
    }

    #[test]
    fn transitions_split_into_two_lanes() {
        let p = project(json!({
            "fps": 30, "bin": { "x": { "source": { "path": "x.mp4" } } },
            "tracks": [{ "id": "v1", "clips": [
                { "id": "a", "start": 0, "end": 5, "bin": "x" },
                { "id": "b", "start": 5, "end": 8, "bin": "x", "in": 2 }
            ], "transitions": [ { "from": "a", "to": "b", "duration": 1.0 } ]}]
        }));
        let xml = compile(&p, &CompileOptions::new("/proj")).unwrap();
        assert!(xml.contains(r#"<playlist id="v1_b">"#));
        assert!(xml.contains(r#"<tractor id="track_v1""#));
        // a: 0..149 extended by 15 → out 164.
        // b: 90 frames starting at 150, pulled 15 earlier → timeline 135..239, source in 60-15=45.
        assert!(xml.contains(r#"<entry producer="clip_a" in="0" out="164"/>"#), "{xml}");
        assert!(xml.contains(r#"<blank length="135"/>"#), "{xml}");
        assert!(xml.contains(r#"<entry producer="clip_b" in="45" out="149"/>"#), "{xml}");
        assert!(xml.contains(r#"<transition id="luma_a_b" in="135" out="164">"#), "{xml}");
    }

    fn nested() -> Project {
        project(json!({
            "fps": 30,
            "bin": {
                "x": { "source": { "path": "x.mp4" } },
                "part": { "source": { "tracks": [{ "id": "pv", "clips": [
                    { "id": "p1", "start": 0, "end": 6, "bin": "x" }
                ]}]}}
            },
            "tracks": [{ "id": "v1", "clips": [
                { "id": "s1", "start": 0, "end": 2, "bin": "part", "in": 1 },
                { "id": "s2", "start": 2, "end": 4, "bin": "part", "effects": [ { "type": "blur", "radius": 3 } ] }
            ]}]
        }))
    }

    /// A sequence becomes one tractor whatever the number of placements, each placement a
    /// wrapper playlist that does its own cut. Emitting a tractor per placement instead
    /// would duplicate the subtree, multiplicatively once sequences nest.
    #[test]
    fn a_sequence_is_emitted_once_and_placed_through_wrappers() {
        let xml = compile(&nested(), &CompileOptions::new("/proj")).unwrap();
        assert_eq!(xml.matches(r#"<tractor id="seq_part""#).count(), 1, "{xml}");
        // s1 is trimmed 1s into the sequence and runs 2s: source frames 30..89.
        assert!(xml.contains(r#"<playlist id="clip_s1">"#), "{xml}");
        assert!(xml.contains(r#"<entry producer="seq_part" in="30" out="89"/>"#), "{xml}");
        assert!(xml.contains(r#"<entry producer="seq_part" in="0" out="59"/>"#), "{xml}");
        // The lane cuts the wrapper from its own zero, not from the cut into the sequence.
        assert!(xml.contains(r#"<entry producer="clip_s1" in="0" out="59"/>"#), "{xml}");
        // The blur belongs to s2's placement alone.
        let s2 = xml.split(r#"<playlist id="clip_s2">"#).nth(1).unwrap();
        assert!(s2[..s2.find("</playlist>").unwrap()].contains("avfilter.gblur"), "{xml}");
        let s1 = xml.split(r#"<playlist id="clip_s1">"#).nth(1).unwrap();
        assert!(!s1[..s1.find("</playlist>").unwrap()].contains("avfilter.gblur"), "{xml}");
    }

    /// The inner tractor must be written before the outer one references it, and a nested
    /// sequence's own base must be transparent or it paints over the tracks below it.
    #[test]
    fn nested_sequences_are_ordered_and_composite_over_what_is_under_them() {
        let xml = compile(&nested(), &CompileOptions::new("/proj")).unwrap();
        assert!(xml.find(r#"<tractor id="seq_part""#) < xml.find(r#"<playlist id="clip_s1">"#), "{xml}");
        assert!(xml.find(r#"<playlist id="clip_s1">"#) < xml.find(r#"<tractor id="main_tractor""#), "{xml}");
        assert!(xml.contains(r#"<property name="resource">0x00000000</property>"#), "nested base is transparent: {xml}");
        // Only the master gets the opaque base the render sits on.
        assert_eq!(xml.matches(r#"<property name="resource">black</property>"#).count(), 1, "{xml}");
    }

    /// The preview compiles whichever sequence is open, so a sub-sequence has to stand on
    /// its own as a root — and as a root it is the bottom of the picture, hence opaque.
    #[test]
    fn a_sub_sequence_can_be_compiled_as_the_root() {
        let mut opts = CompileOptions::new("/proj");
        opts.sequence = Some("part".into());
        let xml = compile(&nested(), &opts).unwrap();
        assert!(xml.contains(r#"<tractor id="main_tractor" in="0" out="179">"#), "6s at 30fps: {xml}");
        assert!(!xml.contains("seq_part"), "nothing outside the sequence is compiled: {xml}");
        assert!(!xml.contains("0x00000000"), "as a root it gets the opaque base: {xml}");
    }

    /// Three levels deep: each tractor must be written before the one that references it,
    /// and each must be emitted once however many paths reach it. `deep` is placed by both
    /// `mid` and the master, which is where a tractor-per-placement scheme would start
    /// duplicating.
    #[test]
    fn nesting_is_ordered_at_depth_and_on_a_diamond() {
        let p = project(json!({
            "fps": 30,
            "bin": {
                "x": { "source": { "path": "x.mp4" } },
                "deep": { "source": { "tracks": [{ "id": "dv", "clips": [
                    { "id": "d1", "start": 0, "end": 4, "bin": "x" }
                ]}]}},
                "mid": { "source": { "tracks": [{ "id": "mv", "clips": [
                    { "id": "m1", "start": 0, "end": 4, "bin": "deep" }
                ]}]}}
            },
            "tracks": [{ "id": "v1", "clips": [
                { "id": "s1", "start": 0, "end": 4, "bin": "mid" },
                { "id": "s2", "start": 4, "end": 8, "bin": "deep" }
            ]}]
        }));
        let xml = compile(&p, &CompileOptions::new("/proj")).unwrap();
        for id in ["seq_deep", "seq_mid"] {
            assert_eq!(xml.matches(&format!(r#"<tractor id="{id}""#)).count(), 1, "{id} emitted once: {xml}");
        }
        assert!(xml.find(r#"<tractor id="seq_deep""#) < xml.find(r#"<tractor id="seq_mid""#), "{xml}");
        assert!(xml.find(r#"<tractor id="seq_mid""#) < xml.find(r#"<tractor id="main_tractor""#), "{xml}");
    }

    /// A dissolve between two sequence placements. The handle extends the cut inside the
    /// wrapper while the lane still reads it from zero, and the luma spans track time —
    /// so the two frame ranges must not be confused for one another.
    #[test]
    fn a_dissolve_between_two_sequence_clips_keeps_its_two_frame_ranges() {
        let p = project(json!({
            "fps": 30,
            "bin": {
                "x": { "source": { "path": "x.mp4" } },
                "part": { "source": { "tracks": [{ "id": "pv", "clips": [
                    { "id": "p1", "start": 0, "end": 10, "bin": "x" }
                ]}]}}
            },
            "tracks": [{ "id": "v1", "clips": [
                { "id": "s1", "start": 0, "end": 4, "bin": "part", "in": 1 },
                { "id": "s2", "start": 4, "end": 8, "bin": "part", "in": 2 }
            ], "transitions": [ { "from": "s1", "to": "s2", "duration": 1.0 } ]}]
        }));
        let xml = compile(&p, &CompileOptions::new("/proj")).unwrap();
        // s1: source 30, 120 frames + 15 of tail handle → cut 30..164, lane 0..134.
        assert!(xml.contains(r#"<entry producer="seq_part" in="30" out="164"/>"#), "{xml}");
        assert!(xml.contains(r#"<entry producer="clip_s1" in="0" out="134"/>"#), "{xml}");
        // s2: in 2 s minus the 15-frame handle → source 45, pulled 15 frames earlier.
        assert!(xml.contains(r#"<entry producer="seq_part" in="45" out="179"/>"#), "{xml}");
        assert!(xml.contains(r#"<entry producer="clip_s2" in="0" out="134"/>"#), "{xml}");
        assert!(xml.contains(r#"<transition id="luma_s1_s2" in="105" out="134">"#), "{xml}");
    }

    /// An overlay inside a nested sequence is baked (the editor cannot drive it as live
    /// DOM, since its clip times are its own sequence's), so its producer has to land
    /// inside that sequence's tractor and not in the master's.
    #[test]
    fn a_baked_overlay_inside_a_nested_sequence_lands_in_that_sequence() {
        let p = project(json!({
            "fps": 30,
            "bin": {
                "tag": { "source": { "overlay": "overlays/location-tag" } },
                "part": { "source": { "tracks": [{ "id": "po1", "kind": "overlay", "clips": [
                    { "id": "o_in", "start": 0, "end": 4, "bin": "tag" }
                ]}]}}
            },
            "tracks": [{ "id": "v1", "clips": [ { "id": "s1", "start": 0, "end": 4, "bin": "part" } ] }]
        }));
        let mut opts = CompileOptions::new("/proj");
        // Unbaked it is skipped, which leaves the sequence empty and the compile with
        // nothing to place.
        assert!(!compile(&p, &opts).unwrap().contains("clip_o_in"));
        opts.bakes.insert("o_in".into(), OverlayBake { resource: "/proj/.kuma/bakes/x/frame_%06d.png".into(), is_still: false });
        let xml = compile(&p, &opts).unwrap();
        assert!(xml.contains(r#"<producer id="clip_o_in""#), "{xml}");
        assert!(xml.find("clip_o_in") < xml.find(r#"<tractor id="seq_part""#), "inside the sequence it belongs to: {xml}");
    }

    /// Vertical is nothing but the frame size. Swapping `width`/`height` is what the
    /// editor's orientation button does, so a portrait project must compile to a portrait
    /// profile and a portrait background, and the preview's scale must follow the width.
    #[test]
    fn a_portrait_project_compiles_to_a_portrait_profile() {
        let mut p = reference_like();
        (p.width, p.height) = (1080, 1920);
        let xml = compile(&p, &CompileOptions::new("/proj")).unwrap();
        assert!(xml.contains(r#"width="1080" height="1920""#) && xml.contains(r#"display_aspect_num="1080" display_aspect_den="1920""#), "{xml}");
        assert!(xml.contains("0=0 0 1080 1920") || xml.contains("1080x1920"), "the background must fill the portrait frame: {xml}");
        let mut opts = CompileOptions::new("/proj");
        opts.size = Some((540, 960));
        assert!(compile(&p, &opts).unwrap().contains(r#"width="540" height="960""#));
    }

    /// At ½ the preview's picture decodes a proxy — the entry's own, else the generated
    /// one — and nothing else does: not the sound, which a generated proxy does not carry,
    /// not a render, not the preview at full.
    #[test]
    fn a_proxy_stands_in_for_the_picture_at_half_and_for_nothing_else() {
        let p = project(json!({
            "bin": {
                "cam": { "source": { "path": "cam.mp4" } },
                "phone": { "source": { "path": "phone.mp4", "proxy": "phone-small.mp4" } }
            },
            "tracks": [{ "id": "v1", "clips": [
                { "id": "a", "start": 0, "end": 2, "bin": "cam" },
                { "id": "b", "start": 2, "end": 4, "bin": "phone" }
            ] }]
        }));
        let made = HashMap::from([("cam".to_string(), PathBuf::from("/proj/.kuma/proxies/k1.mp4")), ("phone".to_string(), PathBuf::from("/proj/.kuma/proxies/k2.mp4"))]);
        let mut opts = CompileOptions::new("/proj");
        let originals = |xml: &str| xml.contains("/proj/cam.mp4") && xml.contains("/proj/phone.mp4") && !xml.contains("proxies") && !xml.contains("small");
        assert!(originals(&compile(&p, &opts).unwrap()), "a render decodes the media");
        opts.proxies = Some(made);
        opts.streams = Streams::Video;
        let picture = compile(&p, &opts).unwrap();
        assert!(picture.contains("/proj/.kuma/proxies/k1.mp4") && picture.contains("/proj/phone-small.mp4"), "{picture}");
        assert!(!picture.contains("/proj/cam.mp4") && !picture.contains("k2.mp4"), "the entry's own proxy comes first: {picture}");
        opts.streams = Streams::Audio;
        assert!(originals(&compile(&p, &opts).unwrap()), "the sound decodes the media");
    }

    /// The preview skips handing the engine a timeline when the project compiles to the
    /// document it already holds, which is only sound if compiling is deterministic. It
    /// would not be if any iteration order leaked into the output — `bakes` is a HashMap,
    /// and so is the transition-extension map inside `compile_track`.
    #[test]
    fn compiling_the_same_project_twice_gives_the_same_document() {
        let p = reference_like();
        let mut opts = CompileOptions::new("/proj");
        opts.bakes.insert("o1".into(), OverlayBake { resource: "/b/1/f_%06d.png".into(), is_still: false });
        opts.bakes.insert("o2".into(), OverlayBake { resource: "/b/2/f_%06d.png".into(), is_still: true });
        opts.bakes.insert("o3".into(), OverlayBake { resource: "/b/3/f_%06d.png".into(), is_still: false });
        let first = compile(&p, &opts).unwrap();
        for _ in 0..8 {
            assert_eq!(compile(&p, &opts).unwrap(), first, "compile is not deterministic");
        }
    }

    /// A project with several bakes, two lanes and a nested sequence — enough shapes that
    /// an unstable iteration order would show up somewhere.
    fn reference_like() -> Project {
        project(json!({
            "fps": 30,
            "bin": {
                "x": { "source": { "path": "x.mp4" } },
                "tag": { "source": { "overlay": "overlays/location-tag" } },
                "part": { "source": { "tracks": [
                    { "id": "pv", "clips": [ { "id": "p1", "start": 0, "end": 6, "bin": "x" } ] },
                    { "id": "po", "kind": "overlay", "clips": [ { "id": "o3", "start": 0, "end": 2, "bin": "tag" } ] }
                ]}}
            },
            "tracks": [
                { "id": "v1", "clips": [
                    { "id": "a", "start": 0, "end": 5, "bin": "x" },
                    { "id": "b", "start": 5, "end": 8, "bin": "x", "in": 2 },
                    { "id": "s1", "start": 8, "end": 12, "bin": "part" }
                ], "transitions": [ { "from": "a", "to": "b", "duration": 1.0 } ] },
                { "id": "o1t", "kind": "overlay", "clips": [
                    { "id": "o1", "start": 0, "end": 3, "bin": "tag" },
                    { "id": "o2", "start": 3, "end": 5, "bin": "tag" }
                ] }
            ]
        }))
    }

    /// Muting a sequence clip has to silence it. A media clip mutes by not decoding its
    /// audio (`audio_index=-1`), which a wrapper playlist has no way to do — so without a
    /// filter the sound came through whenever another clip kept the track's mix alive.
    #[test]
    fn a_muted_sequence_clip_is_silent() {
        let p = project(json!({
            "fps": 30,
            "bin": {
                "x": { "source": { "path": "x.mp4" } },
                "part": { "source": { "tracks": [{ "id": "pv", "clips": [ { "id": "p1", "start": 0, "end": 6, "bin": "x" } ] }] } }
            },
            "tracks": [{ "id": "a1", "clips": [
                { "id": "m1", "start": 0, "end": 2, "bin": "part", "muted": true },
                { "id": "m2", "start": 2, "end": 4, "bin": "part" }
            ]}]
        }));
        let xml = compile(&p, &CompileOptions::new("/proj")).unwrap();
        let wrapper = |id: &str| {
            let w = xml.split(&format!(r#"<playlist id="clip_{id}">"#)).nth(1).unwrap().to_string();
            w[..w.find("</playlist>").unwrap()].to_string()
        };
        // The unmuted clip keeps the track's mix transition alive, which is the case that
        // made the muted one audible.
        assert!(xml.contains(r#"id="mix_a1""#), "{xml}");
        assert!(wrapper("m1").contains(&format!("<property name=\"level\">{MUTE_DB}</property>")), "{}", wrapper("m1"));
        assert!(!wrapper("m2").contains("volume"), "{}", wrapper("m2"));
    }

    /// A sequence's own effects act on its mix: on the root's tractor, which nothing but the
    /// consumer plays, and on each placement of a nested one through a playlist of its own
    /// over the whole tractor — so the effects keep the sequence's clock (a key at 1 s is
    /// frame 30 whatever the cut) and each placement keeps its own limiter state.
    #[test]
    fn a_sequences_effects_are_on_the_root_and_on_each_placement() {
        let mut p = nested();
        let fx = json!([ { "type": "volume", "gain": 1, "keyframes": [ { "t": 1, "gain": 1 }, { "t": 2, "gain": 0.5 } ] }, { "type": "limiter", "ceiling": -6 } ]);
        for id in ["part", "main"] {
            let BinSource::Sequence(s) = &mut p.bin.get_mut(id).unwrap().source else { unreachable!() };
            s.effects = serde_json::from_value(fx.clone()).unwrap();
        }
        let xml = compile(&p, &CompileOptions::new("/proj")).unwrap();
        // Each placement cuts its own copy, which spans the whole 6 s sequence.
        for clip in ["s1", "s2"] {
            assert!(xml.contains(&format!("<playlist id=\"clip_{clip}_seq\">\n    <entry producer=\"seq_part\" in=\"0\" out=\"179\"/>")), "{xml}");
            assert!(xml.contains(&format!(r#"<filter id="clip_{clip}_seq_vol1" in="0" out="179">"#)), "{xml}");
        }
        assert!(xml.contains(r#"<entry producer="clip_s1_seq" in="30" out="89"/>"#), "{xml}");
        assert_eq!(xml.matches(r#"<property name="level">30=0;60=-6.0206</property>"#).count(), 3, "the sequence's own clock, three times: {xml}");
        assert_eq!(xml.matches(r#"<property name="av.limit">0.501187</property>"#).count(), 3, "{xml}");
        assert_eq!(xml.matches(r#"<property name="av.level">0</property>"#).count(), 3, "never levelled back up: {xml}");
        // The root's are the tractor's last children, after its transitions.
        let root = xml.split(r#"<tractor id="main_tractor""#).nth(1).unwrap();
        assert!(root.find("main_tractor_limit2") > root.rfind("</transition>"), "{xml}");
        // They are all sound: the picture's half has none of them.
        let mut picture = CompileOptions::new("/proj");
        picture.streams = Streams::Video;
        let video = compile(&p, &picture).unwrap();
        assert!(!video.contains("_seq\"") && !video.contains("alimiter"), "{video}");
    }

    /// A freeze is a tractor over the clip's source: its own cut, sound only, and the held
    /// frame repeated, picture only, with the clip's filters on the tractor so they act on
    /// the held frame and still move. The frame is the one the clip shows at `t`, kept
    /// inside what the source has.
    #[test]
    fn a_frozen_clip_is_its_sound_and_its_held_frame() {
        let p = project(json!({
            "fps": 30,
            "bin": {
                "x": { "source": { "path": "x.mp4" }, "meta": { "duration": 5.0, "has_audio": true } },
                "part": { "source": { "tracks": [{ "id": "pv", "clips": [ { "id": "p1", "start": 0, "end": 6, "bin": "x" } ] }] } }
            },
            "tracks": [{ "id": "v1", "clips": [
                { "id": "a", "start": 0, "end": 2, "bin": "x", "in": 1, "effects": [ { "type": "transform", "scale": 0.5 }, { "type": "freeze", "t": 0.5 } ] },
                { "id": "b", "start": 2, "end": 4, "bin": "part", "in": 1, "effects": [ { "type": "freeze", "t": 1 } ] },
                { "id": "c", "start": 4, "end": 5, "bin": "x", "effects": [ { "type": "freeze", "t": 9 } ] }
            ]}]
        }));
        let xml = compile(&p, &CompileOptions::new("/proj")).unwrap();
        let element = |tag: &str, id: &str| {
            let s = xml.split(&format!("<{tag} id=\"{id}\"")).nth(1).unwrap_or_else(|| panic!("no {tag} {id}: {xml}"));
            s[..s.find(&format!("</{tag}>")).unwrap()].to_string()
        };
        // The file's source carries no filters; its wrapper does, over the wrapper's frames.
        assert!(!element("chain", "clip_a_src").contains("<filter"), "{xml}");
        assert!(element("playlist", "clip_a_sound").contains(r#"<entry producer="clip_a_src" in="30" out="89"/>"#), "{xml}");
        assert!(element("playlist", "clip_a_held").contains(r#"<entry producer="clip_a_src" in="45" out="45" repeat="60"/>"#), "{xml}");
        let a = element("tractor", "clip_a");
        assert!(a.contains(r#"<track producer="clip_a_sound" hide="video"/>"#) && a.contains(r#"<track producer="clip_a_held" hide="audio"/>"#), "{a}");
        assert!(a.contains(r#"<filter id="clip_a_xform1" in="0" out="59">"#), "{a}");
        assert!(xml.contains(r#"<entry producer="clip_a" in="0" out="59"/>"#), "the lane cuts the wrapper from its own zero: {xml}");
        // A sequence placement holds a frame of the sequence's tractor.
        assert!(element("playlist", "clip_b_held").contains(r#"<entry producer="seq_part" in="60" out="60" repeat="60"/>"#), "{xml}");
        // 9 s into a clip of a 5 s file is past its end: the last frame it has is held.
        assert!(element("playlist", "clip_c_held").contains(r#"in="149" out="149""#), "{xml}");
    }

    /// MLT cuts an entry that asks for more than its source has, which shortens the lane and
    /// moves every later clip; so the frames past the end are a blank, on the lane for a
    /// file and inside the wrapper for a sequence, and nothing after them moves.
    #[test]
    fn a_clip_past_its_sources_end_is_padded_not_cut() {
        let p = project(json!({
            "fps": 30,
            "bin": {
                "x": { "source": { "path": "x.mp4" }, "meta": { "duration": 0.3466, "has_audio": true } },
                "part": { "source": { "tracks": [{ "id": "pv", "clips": [ { "id": "p1", "start": 0, "end": 0.3, "bin": "x" } ] }] } }
            },
            "tracks": [{ "id": "v1", "clips": [
                { "id": "a", "start": 0, "end": 0.4, "bin": "x" },
                { "id": "b", "start": 0.5, "end": 0.9, "bin": "part" }
            ]}]
        }));
        let xml = compile(&p, &CompileOptions::new("/proj")).unwrap();
        // 0.3466 s is 10 frames; the clip is 12.
        assert!(xml.contains("<entry producer=\"clip_a\" in=\"0\" out=\"9\"/>\n    <blank length=\"2\"/>\n    <blank length=\"3\"/>"), "{xml}");
        // The sequence is 9 frames; the placement keeps its 12 by padding inside.
        assert!(xml.contains("<entry producer=\"seq_part\" in=\"0\" out=\"8\"/>\n    <blank length=\"3\"/>"), "{xml}");
        assert!(xml.contains(r#"<entry producer="clip_b" in="0" out="11"/>"#), "{xml}");
    }

    /// Sound two levels down still needs an audio mix on the track carrying the sequence.
    #[test]
    fn audio_inside_a_sequence_reaches_the_outer_mix() {
        let silent = project(json!({
            "fps": 30,
            "bin": {
                "still": { "source": { "path": "logo.png", "kind": "image" } },
                "part": { "source": { "tracks": [{ "id": "pv", "clips": [
                    { "id": "p1", "start": 0, "end": 4, "bin": "still" }
                ]}]}}
            },
            "tracks": [{ "id": "v1", "clips": [ { "id": "s1", "start": 0, "end": 4, "bin": "part" } ] }]
        }));
        assert!(!compile(&silent, &CompileOptions::new("/proj")).unwrap().contains(r#"id="mix_v1""#));
        assert!(compile(&nested(), &CompileOptions::new("/proj")).unwrap().contains(r#"id="mix_v1""#));
    }

    /// The preview's two half graphs. The picture keeps no sound and the sound keeps no
    /// picture, down to the decoder, and the audio graph needs no bakes at all.
    #[test]
    fn each_half_carries_one_stream() {
        let p = project(json!({
            "fps": 30,
            "bin": { "x": { "source": { "path": "x.mp4" } }, "tag": { "source": { "overlay": "overlays/location-tag" } } },
            "tracks": [
                { "id": "v1", "clips": [
                    { "id": "a", "start": 0, "end": 5, "bin": "x", "effects": [
                        { "type": "volume", "keyframes": [{ "t": 0, "gain": 0 }, { "t": 1, "gain": 1 }] },
                        { "type": "blur", "radius": 2 } ] },
                    { "id": "b", "start": 5, "end": 8, "bin": "x", "in": 2 }
                ], "transitions": [ { "from": "a", "to": "b", "duration": 1.0 } ] },
                { "id": "o1t", "kind": "overlay", "clips": [ { "id": "o1", "start": 0, "end": 3, "bin": "tag" } ] },
                { "id": "a1", "kind": "audio", "clips": [ { "id": "m", "start": 0, "end": 4, "bin": "x" } ] }
            ]
        }));
        let mut opts = CompileOptions::new("/proj");
        opts.bakes.insert("o1".into(), OverlayBake { resource: "/b/1/f_%06d.png".into(), is_still: false });

        opts.streams = Streams::Video;
        let video = compile(&p, &opts).unwrap();
        for absent in [">mix<", ">volume<", "xfade", "clip_m"] {
            assert!(!video.contains(absent), "`{absent}` in the video graph: {video}");
        }
        for present in [">luma<", ">qtblend<", "gblur", "clip_o1", r#"name="audio_index">-1"#] {
            assert!(video.contains(present), "`{present}` missing from the video graph: {video}");
        }

        opts.streams = Streams::Audio;
        opts.unbaked = UnbakedPolicy::Error;
        opts.bakes.clear();
        let audio = compile(&p, &opts).expect("the audio graph needs no bakes");
        for absent in [">luma<", ">qtblend<", "gblur", "clip_o1", "o1t"] {
            assert!(!audio.contains(absent), "`{absent}` in the audio graph: {audio}");
        }
        for present in [">mix<", "xfade", ">volume<", "clip_m", r#"name="video_index">-1"#] {
            assert!(audio.contains(present), "`{present}` missing from the audio graph: {audio}");
        }
    }
}
