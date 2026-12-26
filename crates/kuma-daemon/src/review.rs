//! `review`: a finished cut, laid out so that someone who has not made it can judge it.
//!
//! An agent edits a video clip by clip and never sees it run. This renders the cut (small),
//! watches every frame of it, reads the document for what was meant, and writes down three
//! things: sheets of frames around every cut, a list of the shots with what is said and
//! written over each, and findings — places where the picture or the sound does something
//! an edit rarely means. A finding is a question with a time on it, never a verdict: the
//! reviewer looks at the frames and decides.
//!
//! Reads only. Everything lands in `.kuma/reviews/<stamp>/`, named by what was reviewed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use kuma_core::{BinSource, Effect, MediaKind, Project, TrackKind, VarType};
use kuma_mlt::{RenderJob, UnbakedPolicy};
use kuma_overlay::watch::{self, Grid, Look};
use kuma_overlay::PEAK_RATE;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::export::{captions_by_entry, placements, subtitles_on, Captions, Placement};
use crate::jobs::{bake_for, Bakes, cached_bakes, compile_options, compile_xml, db, hash_str, in_render_lane, resolve_path, secs, OverlayScope};
use crate::state::{read, AppState};

/// Findings of one kind printed before the rest are only counted: past this many, a kind is
/// a habit of the cut to judge once, not a list to walk.
const PER_KIND: usize = 15;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ReviewRequest {
    /// The sequence to review. The master when absent.
    #[serde(default)]
    pub sequence: Option<String>,
    /// Only `[start, end]` seconds of it.
    #[serde(default)]
    pub range: Option<(f64, f64)>,
    /// A render of this very cut (relative to the project, or absolute) to watch rather than
    /// rendering one: of `range` alone when that is given.
    #[serde(default)]
    pub video: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Weight {
    /// Rarely meant.
    Problem,
    /// Often meant, and worth a look.
    Look,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    /// Seconds into the sequence.
    pub t: f64,
    pub weight: Weight,
    pub kind: &'static str,
    pub what: String,
    pub clips: Vec<String>,
}

fn finding(t: f64, weight: Weight, kind: &'static str, what: String, clips: &[&Placement]) -> Finding {
    Finding { t: secs(t), weight, kind, what, clips: clips.iter().map(|p| p.clip.id.clone()).collect() }
}

/// `m:ss.t`, as the sheets caption their frames.
fn clock(t: f64) -> String {
    let tenths = (t.max(0.0) * 10.0 + 1e-6).floor() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// A word (or a caption) as it is heard, in the sequence's seconds.
#[derive(Debug, Clone, PartialEq)]
struct Word<'p> {
    start: f64,
    end: f64,
    text: String,
    /// The entry that says it, and how loud its placement is.
    bin: &'p str,
    gain: f64,
}

/// An overlay with text on it, and that text.
struct Written<'p> {
    place: Placement<'p>,
    text: String,
}

/// The document's side of the review: what plays when.
struct Cut<'p> {
    project: &'p Project,
    /// Media and colours that show, in drawing order.
    pictures: Vec<Placement<'p>>,
    /// Media files that sound.
    sounds: Vec<Placement<'p>>,
    /// Overlays that show, captions left out.
    overlays: Vec<Placement<'p>>,
    written: Vec<Written<'p>>,
    captions: BTreeMap<String, Captions>,
}

impl<'p> Cut<'p> {
    fn of(state: &AppState, project: &'p Project, root: &str, range: (f64, f64)) -> Cut<'p> {
        let (captions, _) = captions_by_entry(state, project);
        let (mut pictures, mut sounds, mut overlays, mut written) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut specs: HashMap<&str, Option<kuma_core::OverlayManifest>> = HashMap::new();
        for p in placements(project, root) {
            let Some(item) = project.item(p.clip) else { continue };
            if p.to <= range.0 || p.from >= range.1 {
                continue;
            }
            match &item.source {
                BinSource::File { kind, .. } => {
                    if p.gain > 0.0 && item.sounds() {
                        sounds.push(p.clone());
                    }
                    if *kind != MediaKind::Audio && p.track.kind != TrackKind::Audio && !p.hidden {
                        pictures.push(p);
                    }
                }
                BinSource::Color { .. } if !p.hidden => pictures.push(p),
                BinSource::Overlay { overlay, vars } if !p.hidden && !captions.contains_key(&p.clip.bin) => {
                    let manifest = specs.entry(overlay).or_insert_with(|| crate::overlays::resolve(state, overlay).map(|r| r.manifest).ok());
                    let text = manifest.as_ref().map(|m| shown_text(m, vars)).unwrap_or_default();
                    if !text.is_empty() {
                        written.push(Written { place: p.clone(), text });
                    }
                    overlays.push(p);
                }
                _ => {}
            }
        }
        Cut { project, pictures, sounds, overlays, written, captions }
    }

    fn name(&self, p: &Placement<'p>) -> String {
        let id = p.clip.bin.as_str();
        // A downloaded file's name runs on; its findings name the clip too.
        clip_text(self.project.bin.get(id).map_or(id, |i| i.display_name(id)), 48)
    }

    /// The media drawn on top at `t`.
    fn on_top(&self, t: f64) -> Option<&Placement<'p>> {
        self.pictures.iter().rev().find(|p| p.from <= t && t < p.to)
    }

    /// Where the media on top changes: the edits a viewer sees, a clip split in place left
    /// out since it plays on.
    fn edits(&self) -> Vec<f64> {
        let half = self.frame() / 2.0;
        let mut at: Vec<f64> = self.pictures.iter().flat_map(|p| [p.from, p.to]).collect();
        at.sort_by(f64::total_cmp);
        at.dedup_by(|a, b| (*a - *b).abs() < half);
        at.retain(|&t| match (self.on_top(t - half), self.on_top(t + half)) {
            (Some(a), Some(b)) => !std::ptr::eq(a, b) && !plays_on(a, b, t),
            (None, None) => false,
            _ => true,
        });
        at
    }

    fn frame(&self) -> f64 {
        self.project.fps.secs(1)
    }

    /// What is said, when: the words of each transcript, wherever the recording it was made
    /// from sounds; and when no transcript says anything, the captions on the timeline.
    fn words(&self, all: &[Placement<'p>]) -> Vec<Word<'p>> {
        let mut out: Vec<Word> = Vec::new();
        let mut heard: BTreeMap<&str, Vec<kuma_overlay::Cue>> = BTreeMap::new();
        for p in &self.sounds {
            let bin = p.clip.bin.as_str();
            let cues = heard.entry(bin).or_insert_with(|| transcript(&self.captions, bin));
            if p.clip.speed < 0.0 {
                continue;
            }
            out.extend(cues.iter().filter_map(|c| {
                let (start, end) = p.map(c.start, c.end)?;
                // A sliver of a word at an edge is not that word said.
                (end - start > 0.4 * (c.end - c.start) * p.scale).then(|| Word { start, end, text: c.text.trim().to_string(), bin, gain: p.gain })
            }));
        }
        if out.is_empty() {
            let shown: Vec<Placement> = all.iter().filter(|p| self.captions.contains_key(p.entry())).cloned().collect();
            for s in subtitles_on(&shown, &self.captions, Some(1)) {
                let bin = shown.iter().find(|p| p.clip.id == s.clip).map_or("", |p| p.clip.bin.as_str());
                out.push(Word { start: s.start, end: s.end, text: s.text, bin, gain: 1.0 });
            }
        }
        out.sort_by(|a, b| a.start.total_cmp(&b.start));
        out
    }
}

/// The source second a placement plays at `t` of the root.
fn source_at(p: &Placement, t: f64) -> f64 {
    (t - p.shift) / p.scale
}

/// Whether `b` goes on, at `t`, with the source `a` was playing.
fn plays_on(a: &Placement, b: &Placement, t: f64) -> bool {
    a.clip.bin == b.clip.bin && a.clip.speed > 0.0 && b.clip.speed > 0.0 && (source_at(a, t) - source_at(b, t)).abs() < 0.08
}

/// The cues transcribed from `bin`, in its own seconds: `transcribe` names their entries
/// `<bin>-subs`, `<bin>-subs-2`… Two transcripts of one recording do not say it twice.
fn transcript(captions: &BTreeMap<String, Captions>, bin: &str) -> Vec<kuma_overlay::Cue> {
    let base = format!("{bin}-subs");
    let ours = |id: &str| id.strip_prefix(&base).is_some_and(|rest| rest.is_empty() || rest.strip_prefix('-').is_some_and(|n| n.parse::<u32>().is_ok()));
    let mut cues: Vec<kuma_overlay::Cue> = captions.iter().filter(|(id, _)| ours(id)).flat_map(|(_, c)| c.cues.iter().cloned()).collect();
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut out: Vec<kuma_overlay::Cue> = Vec::new();
    for c in cues {
        if c.end > c.start && !c.text.trim().is_empty() && out.last().is_none_or(|l| c.start >= l.end - 0.05) {
            out.push(c);
        }
    }
    out
}

/// The words an overlay shows: its text vars, less those that name a file or a font.
fn shown_text(m: &kuma_core::OverlayManifest, vars: &serde_json::Map<String, Value>) -> String {
    let vars = m.resolve_vars(vars);
    let said = m.vars.iter().filter(|(_, v)| matches!(v.ty, VarType::String | VarType::Text)).filter_map(|(k, _)| vars.get(k)?.as_str());
    said.map(str::trim).filter(|s| s.chars().any(char::is_alphanumeric) && !names_a_file(s)).collect::<Vec<_>>().join(" / ").replace('\n', " ")
}

fn names_a_file(s: &str) -> bool {
    !s.contains(' ') && (s.contains("://") || s.contains('/') || Path::new(s).extension().is_some_and(|e| (2..=4).contains(&e.len()) && e.to_string_lossy().chars().all(|c| c.is_ascii_alphanumeric())) || s.starts_with('#'))
}

/// Shots of a few frames where the clip beside them was cut a little too long or too short,
/// so the next shot of its source shows for a blink. Up to 0.4 s it can be a fast cut that
/// was meant: worth a look.
fn stray_frames(cut: &Cut, shots: &[(f64, f64)], edits: &[f64]) -> Vec<Finding> {
    let f = cut.frame();
    let edit = |t: f64| edits.iter().any(|e| (e - t).abs() < 1.5 * f);
    let short = shots.iter().enumerate().filter(|(i, (a, b))| *i > 0 && i + 1 < shots.len() && b - a < 0.4 + f / 2.0);
    short
        // Both ends an edit is a clip that short, which someone placed.
        .filter(|(_, (a, b))| edit(*a) != edit(*b))
        .filter_map(|(_, &(a, b))| {
            let p = cut.on_top((a + b) / 2.0)?;
            let at = if edit(a) { "start" } else { "end" };
            let n = ((b - a) / f).round();
            let weight = if n < 5.5 { Weight::Problem } else { Weight::Look };
            Some(finding(a, weight, "stray_frames", format!("{n} frame{} of another shot at the {at} of `{}`: its source cuts at {:.2} s", if n == 1.0 { "" } else { "s" }, cut.name(p), source_at(p, if at == "start" { b } else { a })), &[p]))
        })
        .collect()
}

/// Black in the middle of the video, and black bars beside a picture that does not fill
/// the frame.
fn black(cut: &Cut, looks: &[Look], shots: &[(usize, usize)], time: &dyn Fn(usize) -> f64) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < looks.len() {
        let n = looks[i..].iter().take_while(|l| l.black).count();
        // The first and last black of a video are its fades.
        if n >= 2 && i > 0 && i + n < looks.len() {
            out.push(finding(time(i), Weight::Look, "black", format!("black for {:.2} s", n as f64 * cut.frame()), &[]));
        }
        i += n.max(1);
    }
    let sides = ["left", "right", "top", "bottom"];
    let mut told: BTreeSet<(Option<&str>, String)> = BTreeSet::new();
    for &(a, b) in shots {
        let seen: Vec<&Look> = looks[a..b].iter().filter(|l| !l.black).collect();
        if seen.len() < 5 {
            continue;
        }
        // Bars hold still: an edge that is black in every frame, by the same width.
        let bar = |s: usize| {
            let (lo, hi) = seen.iter().fold((1.0f64, 0.0f64), |(lo, hi), l| (lo.min(l.bars[s]), hi.max(l.bars[s])));
            (lo > 0.02 && hi - lo < 0.015).then_some(lo)
        };
        let found: Vec<(usize, f64)> = (0..4).filter_map(|s| Some((s, bar(s)?))).collect();
        if !found.is_empty() {
            let which = found.iter().map(|(s, w)| format!("{} {:.0}%", sides[*s], w * 100.0)).collect::<Vec<_>>().join(", ");
            let p = cut.on_top((time(a) + time(b)) / 2.0);
            // A source with bars of its own has them in every shot: said once.
            if told.insert((p.map(|p| p.clip.bin.as_str()), which.clone())) {
                out.push(finding(time(a), Weight::Look, "black_edges", format!("black along the {which} for the whole shot{}", p.map(|p| format!(" (`{}`)", cut.name(p))).unwrap_or_default()), p.as_slice()));
            }
        }
    }
    out
}

/// Shots where next to nothing moves for a while.
fn held(cut: &Cut, looks: &[Look], shots: &[(usize, usize)], time: &dyn Fn(usize) -> f64) -> Vec<Finding> {
    shots
        .iter()
        .filter_map(|&(a, b)| {
            // The longest run of frames that barely differ from the one before.
            let (mut best, mut run) = ((0, a), 0);
            for (i, l) in looks.iter().enumerate().take(b).skip(a + 1) {
                run = if l.moved < 0.12 { run + 1 } else { 0 };
                best = best.max((run, i + 1 - run));
            }
            let long = best.0 as f64 * cut.frame();
            (long >= 3.0).then(|| finding(time(best.1), Weight::Look, "still", format!("nothing moves for {long:.1} s"), cut.on_top(time((a + b) / 2)).as_slice()))
        })
        .collect()
}

/// Overlays that run a little past the shot they belong to, or start a little before it.
fn spills(cut: &Cut, edits: &[f64]) -> Vec<Finding> {
    let mut out = Vec::new();
    for p in &cut.overlays {
        let long = p.to - p.from;
        let slight = |d: f64| d > 2.5 * cut.frame() && d < 1.0 && d < 0.35 * long;
        if let Some(e) = edits.iter().rev().find(|&&e| e < p.to - cut.frame() / 2.0).filter(|&&e| slight(p.to - e) && e > p.from) {
            out.push(finding(*e, Weight::Look, "overlay_past_cut", format!("`{}` stays {:.2} s into the next shot", cut.name(p), p.to - e), &[p]));
        }
        if let Some(e) = edits.iter().find(|&&e| e > p.from + cut.frame() / 2.0).filter(|&&e| slight(e - p.from) && e < p.to) {
            out.push(finding(p.from, Weight::Look, "overlay_before_cut", format!("`{}` appears {:.2} s before its shot", cut.name(p), e - p.from), &[p]));
        }
    }
    out
}

/// How long text needs to be up to be read once, seconds: Latin text at 15 characters a
/// second, a kana or han character for two and a half of those, and half a second to find it.
fn reading_time(text: &str) -> f64 {
    let chars: f64 = text.chars().filter(|c| !c.is_whitespace()).map(|c| if ('\u{3040}'..'\u{a000}').contains(&c) { 2.5 } else { 1.0 }).sum();
    0.5 + chars / 15.0
}

fn unreadable(cut: &Cut) -> Vec<Finding> {
    // Half of it read is a glance that got the main line; less is a flash.
    let late = |w: &Written| 0.6 * reading_time(&w.text) - (w.place.to - w.place.from);
    cut.written
        .iter()
        .filter(|w| late(w) > 0.0)
        .map(|w| finding(w.place.from, Weight::Look, "short_text", format!("“{}” is up {:.1} s and takes about {:.1} s to read", clip_text(&w.text, 70), w.place.to - w.place.from, reading_time(&w.text)), &[&w.place]))
        .collect()
}

/// Two texts drawn over each other: `boxes` says where each overlay clip draws at a time.
fn stacked(cut: &Cut, drawn: &dyn Fn(&Placement, f64) -> Option<[f64; 4]>) -> Vec<Finding> {
    let mut out = Vec::new();
    for (i, a) in cut.written.iter().enumerate() {
        for b in &cut.written[i + 1..] {
            let (from, to) = (a.place.from.max(b.place.from), a.place.to.min(b.place.to));
            if to - from < 0.3 {
                continue;
            }
            let t = (from + to) / 2.0;
            let (Some(x), Some(y)) = (drawn(&a.place, t), drawn(&b.place, t)) else { continue };
            let area = |r: [f64; 4]| (r[2] - r[0]).max(0.0) * (r[3] - r[1]).max(0.0);
            let both = [x[0].max(y[0]), x[1].max(y[1]), x[2].min(y[2]), x[3].min(y[3])];
            // One that fills the frame is a backdrop to the other.
            let small = area(x).min(area(y));
            if small > 0.0 && area(x).max(area(y)) < 0.6 && both[2] > both[0] && both[3] > both[1] && area(both) > 0.15 * small {
                out.push(finding(from, Weight::Problem, "text_over_text", format!("“{}” and “{}” are drawn over each other for {:.1} s", clip_text(&a.text, 40), clip_text(&b.text, 40), to - from), &[&a.place, &b.place]));
            }
        }
    }
    out
}

/// The same stretch of the same file shown twice: one finding a clip, naming every time it
/// was seen before.
fn repeats(cut: &Cut) -> Vec<Finding> {
    let mut films: Vec<&Placement> = cut.pictures.iter().filter(|p| p.clip.speed > 0.0 && cut.project.item(p.clip).is_some_and(|i| matches!(i.source, BinSource::File { kind: MediaKind::Video, .. }))).collect();
    films.sort_by(|a, b| a.from.total_cmp(&b.from));
    let span = |p: &Placement| (source_at(p, p.from), source_at(p, p.to));
    let mut out = Vec::new();
    for (i, again) in films.iter().enumerate() {
        let y = span(again);
        let before: Vec<(&Placement, f64)> = films[..i]
            .iter()
            // Shown at once is a picture over its own blurred copy, not a repeat.
            .filter(|a| a.clip.bin == again.clip.bin && a.to <= again.from + cut.frame() / 2.0)
            .map(|a| (*a, span(a).1.min(y.1) - span(a).0.max(y.0)))
            .filter(|(_, same)| *same > 0.4)
            .collect();
        let most = before.iter().map(|b| b.1).fold(0.0, f64::max);
        if most > 0.0 {
            let at: Vec<String> = before.iter().map(|(a, _)| clock(a.from)).collect();
            let clips: Vec<&Placement> = std::iter::once(*again).chain(before.iter().map(|b| b.0)).collect();
            out.push(finding(again.from, Weight::Problem, "repeated_shot", format!("{most:.1} s of `{}` already shown at {}", cut.name(again), at.join(", ")), &clips));
        }
    }
    out
}

/// A source's waveform: the loudest sample of each hundredth of a second, 0..1.
type Peaks = Vec<f64>;

fn loudest(peaks: &Peaks, from: f64, to: f64) -> f64 {
    let at = |t: f64| ((t * f64::from(PEAK_RATE)).round().max(0.0) as usize).min(peaks.len());
    peaks[at(from)..at(to).max(at(from))].iter().copied().fold(0.0, f64::max)
}

/// Whether the clip fades, or moves its gain, at an edge: a cut nobody hears.
fn eased(p: &Placement, end: bool) -> bool {
    p.clip.effects.iter().any(|e| match e {
        Effect::AudioFade { fade_in, fade_out } => *(if end { fade_out } else { fade_in }) > 0.02,
        Effect::Volume { keyframes, .. } => !keyframes.is_empty(),
        _ => false,
    }) || p.track.transitions.iter().any(|x| if end { x.from == p.clip.id } else { x.to == p.clip.id })
}

/// Edges that fall inside a word, and sounds stopped while they still ring.
fn cut_sound(cut: &Cut, peaks: &BTreeMap<&str, Peaks>) -> Vec<Finding> {
    let mut out = Vec::new();
    for p in cut.sounds.iter().filter(|p| p.clip.speed > 0.0) {
        let Some(wave) = peaks.get(p.clip.bin.as_str()) else { continue };
        let (first, last) = (source_at(p, p.from), source_at(p, p.to));
        let top = loudest(wave, first, last);
        if top * p.gain < 0.02 {
            continue;
        }
        let cues = transcript(&cut.captions, &p.clip.bin);
        for (end, t, s) in [(false, p.from, first), (true, p.to, last)] {
            let goes_on = cut.sounds.iter().any(|q| !std::ptr::eq(p, q) && (if end { q.from } else { q.to } - t).abs() < 1.5 * cut.frame() && plays_on(p, q, t));
            if goes_on || eased(p, end) {
                continue;
            }
            let loud = |a: f64, b: f64| loudest(wave, a, b) >= 0.2 * top;
            if let Some(w) = cues.iter().find(|w| w.start + 0.07 < s && s < w.end - 0.07).filter(|_| loud(s - 0.05, s) && loud(s, s + 0.05)) {
                let part = if end { "ends" } else { "starts" };
                out.push(finding(t, Weight::Problem, "cut_word", format!("`{}` {part} in the middle of “{}”", cut.name(p), w.text.trim()), &[p]));
            } else if end && cues.is_empty() && p.track.kind == TrackKind::Audio {
                // An effect or a cue stopped dead: loud up to the cut, and loud after it.
                let left = wave.len() as f64 / f64::from(PEAK_RATE) - s;
                if left > 0.15 && loud(s - 0.06, s) && loudest(wave, s, s + 0.1) >= 0.2 * top {
                    out.push(finding(t, Weight::Look, "cut_sound", format!("`{}` stops dead with {left:.1} s of it left and no fade", cut.name(p)), &[p]));
                }
            }
        }
    }
    out
}

/// Short sounds whose attack comes well after their clip starts, so they land late on
/// whatever they were lined up with.
fn late_sounds(cut: &Cut, peaks: &BTreeMap<&str, Peaks>) -> Vec<Finding> {
    let effects = cut.effects();
    effects
        .iter()
        .filter_map(|p| {
            let wave = peaks.get(p.clip.bin.as_str())?;
            let (first, last) = (source_at(p, p.from), source_at(p, p.to));
            let top = loudest(wave, first, last);
            let hit = (0..((last - first) * f64::from(PEAK_RATE)) as usize).map(|i| first + i as f64 / f64::from(PEAK_RATE)).find(|&s| loudest(wave, s, s + 0.01) >= 0.5 * top)?;
            let wait = (hit - first) * p.scale;
            (top > 0.0 && wait >= 0.25).then(|| finding(p.from, Weight::Look, "late_sound", format!("`{}` hits {wait:.2} s after its clip starts, at {}", cut.name(p), clock(p.from + wait)), &[p]))
        })
        .collect()
}

impl<'p> Cut<'p> {
    /// Short files on audio tracks: sound effects.
    fn effects(&self) -> Vec<&Placement<'p>> {
        let short = |p: &&Placement<'p>| self.project.item(p.clip).and_then(|i| i.meta.as_ref()?.duration).is_some_and(|d| d < 8.0);
        self.sounds.iter().filter(|p| p.track.kind == TrackKind::Audio && p.clip.speed > 0.0).filter(short).collect()
    }
}

/// Overlays that appear with no sound effect near, as one finding: whether graphics have a
/// sound is a choice made once for a video.
fn silent_overlays(cut: &Cut) -> Vec<Finding> {
    let effects = cut.effects();
    let mute: Vec<&Placement> = cut.overlays.iter().filter(|o| !effects.iter().any(|s| s.from > o.from - 0.4 && s.from < o.from + 1.0)).collect();
    // None has one: the video does without.
    if mute.is_empty() || mute.len() == cut.overlays.len() {
        return Vec::new();
    }
    let at: Vec<String> = mute.iter().map(|p| format!("{} `{}`", clock(p.from), cut.name(p))).collect();
    let what = format!("{} of {} overlays appear with no sound effect: {}{}", mute.len(), cut.overlays.len(), at.iter().take(40).cloned().collect::<Vec<_>>().join(", "), if at.len() > 40 { "…" } else { "" });
    vec![Finding { t: secs(mute[0].from), weight: Weight::Look, kind: "silent_overlays", what, clips: Vec::new() }]
}

/// Two recordings speaking at once, neither of them low enough to be a background.
fn two_voices(words: &[Word]) -> Vec<Finding> {
    let mut out: Vec<Finding> = Vec::new();
    let mut last = f64::NEG_INFINITY;
    for (i, a) in words.iter().enumerate() {
        let over = words[i + 1..].iter().take_while(|b| b.start < a.end).find(|b| b.bin != a.bin && a.end.min(b.end) - b.start > 0.12 && a.gain.min(b.gain) > 0.4 * a.gain.max(b.gain));
        if let Some(b) = over {
            if b.start - last > 3.0 {
                out.push(Finding { t: secs(b.start), weight: Weight::Problem, kind: "two_voices", what: format!("`{}` (“{}”) and `{}` (“{}”) speak at once", a.bin, a.text, b.bin, b.text), clips: Vec::new() });
            }
            last = b.start;
        }
    }
    out
}

fn clip_text(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n - 1).chain(['…']).collect()
    }
}

/// The frames a sheet shows of a shot: just inside each end, and the middle of a long one.
fn picks(a: usize, b: usize, fps: f64) -> Vec<usize> {
    let long = (b - a) as f64 / fps;
    let inset = ((0.12 * fps).round() as usize).min((b - a) / 3);
    if long < 0.8 {
        return vec![a + (b - a) / 2];
    }
    // One every two seconds or so between the ends, which hold what an edit gets wrong.
    let between = (long / 2.0).floor() as usize;
    let (first, last) = (a + inset, b - 1 - inset);
    let n = between + 1;
    (0..=n).map(|i| first + (last - first) * i / n).collect()
}

/// The cut's video: `req.video`, or rendered at half size into `dir` unless it is there.
fn render(state: &AppState, project: &Project, sequence: &str, frames: (i64, i64), progress: &dyn Fn(u8, &str), cancel: &AtomicBool) -> anyhow::Result<(PathBuf, PathBuf, Bakes)> {
    let within: Vec<f64> = (frames.0..=frames.1).map(|f| project.fps.secs(f)).collect();
    let (bakes, _) = bake_for(state, project, sequence, OverlayScope::All, Some(&within), &|p, m| progress((u16::from(p) * 2 / 5) as u8, m), Some(cancel))?;
    let mut opts = compile_options(state);
    opts.bakes = bakes.clone();
    opts.unbaked = UnbakedPolicy::Skip;
    opts.sequence = Some(sequence.to_string());
    let half = |v: u32| (v / 2).next_multiple_of(2).max(2);
    opts.size = Some((half(project.width), half(project.height)));
    let xml = compile_xml(project, &opts)?;
    let dir = state.config.reviews_dir().join(hash_str(&format!("{xml}{frames:?}")));
    std::fs::create_dir_all(&dir)?;
    let video = dir.join("cut.mp4");
    if !video.is_file() {
        in_render_lane(state, cancel, progress, || {
            let mlt = tempfile::Builder::new().prefix(".tmp-").suffix(".mlt").tempfile_in(&dir)?;
            std::fs::write(mlt.path(), &xml)?;
            let part = tempfile::Builder::new().prefix(".tmp-").suffix(".mp4").tempfile_in(&dir)?;
            let job = RenderJob {
                mlt_file: mlt.path().to_path_buf(),
                output: part.path().to_path_buf(),
                preset: kuma_mlt::presets::find("draft").ok_or_else(|| anyhow::anyhow!("no `draft` preset"))?,
                range: Some(frames),
                tuning: Default::default(),
                extra: vec![("ar".to_string(), project.sample_rate.to_string())],
            };
            kuma_mlt::render(&job, cancel, |p| progress((40 + u16::from(p.percent) * 2 / 5) as u8, &format!("rendering the cut: frame {}", p.frame)))?;
            part.persist(&video)?;
            Ok(())
        })?;
    }
    Ok((dir, video, bakes))
}

pub fn review(state: &AppState, req: &ReviewRequest, progress: &dyn Fn(u8, &str), cancel: &AtomicBool) -> anyhow::Result<Value> {
    let _cache = read(&state.cache_users);
    let project = read(&state.project).clone();
    let root = project.sequence_or_master(req.sequence.as_deref()).map_err(|e| anyhow::anyhow!(e))?.clone();
    let total = project.seq_duration(&root);
    anyhow::ensure!(total > 0.0, "`{root}` is empty");
    let (from, to) = req.range.unwrap_or((0.0, total));
    let to = to.min(total);
    anyhow::ensure!(from >= 0.0 && to > from, "the range must be `[start, end]` with 0 ≤ start < end, within the {total:.2} s of `{root}`");
    let frames = project.fps.clip_frames(from, to);
    let (offset, rate) = (project.fps.secs(frames.in_), project.fps.as_f64());

    let mut warnings: Vec<String> = Vec::new();
    let (dir, video, bakes) = match &req.video {
        Some(v) => {
            let video = resolve_path(state, v);
            anyhow::ensure!(video.is_file(), "no video at {}", video.display());
            let probed = kuma_overlay::probe(&video).map_err(|e| anyhow::anyhow!(e))?.meta;
            let (has, wants) = (probed.duration.unwrap_or(0.0), project.fps.secs(frames.len()));
            anyhow::ensure!((has - wants).abs() < 0.5, "{} lasts {has:.2} s and the cut {wants:.2} s: it is not a render of the cut as it is now", video.display());
            anyhow::ensure!(probed.fps.is_none_or(|f| (f.as_f64() - rate).abs() < 0.01), "{} is not at the project's frame rate", video.display());
            let dir = state.config.reviews_dir().join(hash_str(&format!("{}{:?}{}", video.display(), std::fs::metadata(&video)?.modified()?, project.revision)));
            std::fs::create_dir_all(&dir)?;
            (dir, video, cached_bakes(state, &project, &root).0)
        }
        None => render(state, &project, &root, (frames.in_, frames.out), progress, cancel)?,
    };

    progress(80, "watching the cut");
    let all = frames.len().max(1) as usize;
    let looks = watch::watch(&video, cancel, &|n| progress((80 + 8 * n.min(all) / all) as u8, &format!("watching the cut: frame {n}"))).map_err(|e| anyhow::anyhow!(e))?;
    let time = |i: usize| offset + i as f64 / rate;
    let starts = watch::shots(&looks);
    let shots: Vec<(usize, usize)> = starts.iter().enumerate().map(|(i, &a)| (a, starts.get(i + 1).copied().unwrap_or(looks.len()))).collect();
    let spans: Vec<(f64, f64)> = shots.iter().map(|&(a, b)| (time(a), time(b))).collect();

    progress(88, "listening to the sources");
    let placed = placements(&project, &root);
    let cut = Cut::of(state, &project, &root, (from, to));
    let peaks = waveforms(state, &cut, cancel, &mut warnings)?;
    let words = cut.words(&placed);
    if words.is_empty() {
        warnings.push("nothing says what is spoken: `transcribe` the voice and review again to have the words beside the shots, and cuts inside words found".into());
    }
    let sound = kuma_overlay::loudness::measure(&video, None, kuma_overlay::loudness::Quiet { db: -45.0, min: 0.6 }, cancel, &|_| {}).map_err(|e| anyhow::anyhow!(e));

    progress(92, "checking");
    let edits = cut.edits();
    let mut findings = stray_frames(&cut, &spans, &edits);
    findings.extend(black(&cut, &looks, &shots, &time));
    findings.extend(held(&cut, &looks, &shots, &time));
    findings.extend(spills(&cut, &edits));
    findings.extend(unreadable(&cut));
    findings.extend(stacked(&cut, &|p, t| drawn_at(&project, &bakes, p, t)));
    findings.extend(repeats(&cut));
    findings.extend(cut_sound(&cut, &peaks));
    findings.extend(late_sounds(&cut, &peaks));
    findings.extend(silent_overlays(&cut));
    findings.extend(two_voices(&words));
    if let Ok(m) = &sound {
        let last = time(looks.len());
        findings.extend(m.silences.iter().map(|&(a, b)| (a + offset, b + offset)).filter(|&(a, b)| a > from + 0.1 && b < last - 0.1).map(|(a, b)| Finding { t: secs(a), weight: Weight::Look, kind: "silence", what: format!("no sound for {:.1} s", b - a), clips: Vec::new() }));
    }
    findings.retain(|f| f.t >= from - 0.05 && f.t < to);
    findings.sort_by(|a, b| a.weight.cmp(&b.weight).then(a.t.total_cmp(&b.t)).then(a.kind.cmp(b.kind)));

    progress(95, "tiling the frames");
    let grid = Grid::fitting(project.width, project.height);
    let picked: Vec<usize> = shots.iter().flat_map(|&(a, b)| picks(a, b, rate)).collect::<BTreeSet<_>>().into_iter().collect();
    // Sheets of an earlier review of this same video, which may have had more of them.
    for old in std::fs::read_dir(&dir)?.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("sheet-")) {
        std::fs::remove_file(old.path())?;
    }
    let sheets = watch::sheets(&video, rate, &picked, offset, grid, &dir, cancel).map_err(|e| anyhow::anyhow!(e))?;

    let sheet_of = |i: usize| picked.partition_point(|&p| p < i) / grid.holds() + 1;
    let rows: Vec<Row> = shots.iter().zip(&spans).map(|(&(a, _), &(t, end))| Row { sheet: sheet_of(a).min(sheets.len()), t, end }).collect();
    let loud = sound.as_ref().ok().map(|m| (m.scan.integrated.and_then(db), db(m.scan.true_peak)));
    if let Err(e) = &sound {
        warnings.push(format!("the sound was not measured: {e:#}"));
    }
    let report = dir.join("report.md");
    let text = Report { cut: &cut, root: &root, from, to, rows: &rows, words: &words, findings: &findings, sheets: &sheets, loud, warnings: &warnings }.write();
    crate::jobs::write_atomic(&report, text.as_bytes())?;
    crate::jobs::write_atomic(&dir.join("findings.json"), &serde_json::to_vec_pretty(&findings)?)?;

    let count = |w: Weight| findings.iter().filter(|f| f.weight == w).count();
    Ok(json!({
        "sequence": root,
        "start": secs(from),
        "end": secs(to),
        "report": report,
        "sheets": sheets,
        "video": video,
        "shots": shots.len(),
        "problems": count(Weight::Problem),
        "looks": count(Weight::Look),
        "findings": listed(&findings).0,
        "warnings": warnings,
        "note": "Read `report`, then every sheet against it, or better, have an agent that did not make the cut do it (the kuma-video skill's references/review.md is its brief). A finding is a moment to look at, not a verdict; what the checks cannot see is taste, pace and sense.",
    }))
}

/// How far into an overlay clip `t` of the root is, in the clip's own seconds: from its
/// start in its sequence, which a clip placing that sequence may cut off.
fn clip_second(p: &Placement, t: f64) -> f64 {
    let rate = (p.scale * p.clip.speed).abs();
    // `shift` is where the overlay's time 0 falls: the end of a clip played backwards.
    let start = if p.clip.speed > 0.0 { p.shift } else { p.shift - rate * p.clip.duration() };
    (t - start) / rate
}

/// Where an overlay clip draws at `t` of the root, read off its bake.
fn drawn_at(project: &Project, bakes: &Bakes, p: &Placement, t: f64) -> Option<[f64; 4]> {
    let bake = bakes.get(&p.clip.id)?;
    let name = bake.resource.to_string_lossy();
    // A bake has the clip's speed in it: its frames are the clip's, one for one.
    let frame = (project.fps.frame(clip_second(p, t)) + 1).clamp(1, project.fps.length(p.clip.duration()));
    watch::drawn(Path::new(&name.replace("%06d", &format!("{frame:06}")))).ok().flatten()
}

/// The waveform of every file that sounds, a few read at once. One that will not read is a
/// warning, and its cuts go unchecked.
fn waveforms<'p>(state: &AppState, cut: &Cut<'p>, cancel: &AtomicBool, warnings: &mut Vec<String>) -> anyhow::Result<BTreeMap<&'p str, Peaks>> {
    let bins: Vec<&str> = cut.sounds.iter().map(|p| p.clip.bin.as_str()).collect::<BTreeSet<_>>().into_iter().collect();
    let next = AtomicUsize::new(0);
    let read = std::thread::scope(|s| {
        let workers: Vec<_> = (0..4.min(bins.len()))
            .map(|_| {
                s.spawn(|| {
                    let mut got = Vec::new();
                    while let Some(&bin) = bins.get(next.fetch_add(1, Ordering::SeqCst)).filter(|_| !cancel.load(Ordering::SeqCst)) {
                        if let Some(BinSource::File { path, .. }) = cut.project.bin.get(bin).map(|i| &i.source) {
                            got.push((bin, kuma_overlay::peaks(&resolve_path(state, Path::new(path)))));
                        }
                    }
                    got
                })
            })
            .collect();
        workers.into_iter().flat_map(|w| w.join().expect("a waveform's thread")).collect::<Vec<_>>()
    });
    anyhow::ensure!(!cancel.load(Ordering::SeqCst), "cancelled");
    let mut out = BTreeMap::new();
    for (bin, peaks) in read {
        match peaks {
            Ok(p) => {
                out.insert(bin, p.into_iter().map(|v| f64::from(v) / 255.0).collect());
            }
            Err(e) => warnings.push(format!("`{bin}` could not be listened to: {e}")),
        }
    }
    Ok(out)
}

/// The findings to show, at most [`PER_KIND`] of a kind, and how many of each were left out.
fn listed(findings: &[Finding]) -> (Vec<&Finding>, BTreeMap<&'static str, usize>) {
    let (mut seen, mut left) = (BTreeMap::<&str, usize>::new(), BTreeMap::new());
    let shown = findings
        .iter()
        .filter(|f| {
            let n = seen.entry(f.kind).or_default();
            *n += 1;
            if *n > PER_KIND {
                *left.entry(f.kind).or_default() += 1;
            }
            *n <= PER_KIND
        })
        .collect();
    (shown, left)
}

/// A shot as the picture has it, and the sheet its first frame is on.
struct Row {
    sheet: usize,
    t: f64,
    end: f64,
}

struct Report<'a, 'p> {
    cut: &'a Cut<'p>,
    root: &'a str,
    from: f64,
    to: f64,
    rows: &'a [Row],
    words: &'a [Word<'p>],
    findings: &'a [Finding],
    sheets: &'a [PathBuf],
    /// Integrated loudness and true peak.
    loud: Option<(Option<f64>, Option<f64>)>,
    warnings: &'a [String],
}

impl Report<'_, '_> {
    fn write(&self) -> String {
        let mut s = String::new();
        let cell = |t: &str| t.replace('|', "/").replace('\n', " ");
        let long = self.to - self.from;
        let _ = writeln!(s, "# Review of `{}`, {} to {}\n", self.root, clock(self.from), clock(self.to));
        let _ = writeln!(s, "- {} shots, {:.1} s each on average.", self.rows.len(), long / self.rows.len().max(1) as f64);
        let mut by_length: Vec<&Row> = self.rows.iter().collect();
        by_length.sort_by(|a, b| (b.end - b.t).total_cmp(&(a.end - a.t)));
        let longest: Vec<String> = by_length.iter().take(6).map(|r| format!("{} ({:.1} s)", clock(r.t), r.end - r.t)).collect();
        let _ = writeln!(s, "- Longest shots: {}.", longest.join(", "));
        if let Some((lufs, peak)) = self.loud {
            let say = |v: Option<f64>| v.map_or("silent".into(), |v| format!("{v:.1}"));
            let _ = writeln!(s, "- Sound: {} LUFS, true peak {} dBTP.", say(lufs), say(peak));
        }
        let _ = writeln!(s, "- Sheets, in order, each frame captioned with its time: {}.", self.sheets.iter().map(|p| format!("`{}`", p.file_name().unwrap_or_default().to_string_lossy())).collect::<Vec<_>>().join(", "));
        for w in self.warnings {
            let _ = writeln!(s, "- Warning: {w}");
        }

        let (shown, left) = listed(self.findings);
        for (weight, title, empty) in [(Weight::Problem, "Likely problems", "None found."), (Weight::Look, "Worth a look", "Nothing.")] {
            let _ = writeln!(s, "\n## {title}\n");
            let mut any = false;
            for f in shown.iter().filter(|f| f.weight == weight) {
                any = true;
                let clips = f.clips.iter().map(|c| format!("`{c}`")).collect::<Vec<_>>().join(", ");
                let _ = writeln!(s, "- **{}** {}: {}{}", clock(f.t), f.kind, f.what, if clips.is_empty() { String::new() } else { format!(" [clip {clips}]") });
            }
            if !any {
                let _ = writeln!(s, "{empty}");
            }
        }
        if !left.is_empty() {
            let more: Vec<String> = left.iter().map(|(k, n)| format!("{n} more {k}")).collect();
            let _ = writeln!(s, "\nAlso {}: all in `findings.json`.", more.join(", "));
        }

        let _ = writeln!(s, "\n## Shot by shot\n\nA text in brackets was already up. Two shots of one source with seconds that follow on are cuts inside it.\n\n| At | Length | Sheet | Picture (source second) | On screen | Said |\n|---|---|---|---|---|---|");
        for r in self.rows {
            let mid = (r.t + r.end) / 2.0;
            let picture = self.cut.on_top(mid).map_or("—".to_string(), |p| {
                let name = self.cut.name(p);
                if p.clip.speed > 0.0 && self.cut.project.item(p.clip).is_some_and(|i| i.is_timed_media()) { format!("{name} @{:.1}", source_at(p, r.t.max(p.from))) } else { name }
            });
            // Whatever starts in this shot, or is up through its middle.
            let up = |p: &Placement| p.from < r.end - 1e-6 && p.to > r.t + 1e-6 && (p.from >= r.t - 1e-6 || (p.from <= mid && mid < p.to));
            // Said in full where it appears, and by its first words while it stays.
            let here = |w: &Written| if w.place.from >= r.t - 1e-6 { clip_text(&w.text, 90) } else { format!("({})", clip_text(&w.text, 18)) };
            let mut screen: Vec<String> = self.cut.written.iter().filter(|w| up(&w.place)).map(here).collect();
            screen.extend(self.cut.overlays.iter().filter(|p| up(p) && !self.cut.written.iter().any(|w| w.place.clip.id == p.clip.id)).map(|p| format!("[{}]", self.cut.name(p))));
            let said: Vec<&str> = self.words.iter().filter(|w| (r.t..r.end).contains(&((w.start + w.end) / 2.0))).map(|w| w.text.as_str()).collect();
            let _ = writeln!(s, "| {} | {:.1} | {} | {} | {} | {} |", clock(r.t), r.end - r.t, r.sheet, cell(&picture), cell(&screen.join(" + ")), cell(&said.join(" ")));
        }

        let mut used: BTreeMap<String, (usize, f64)> = BTreeMap::new();
        for r in self.rows {
            if let Some(p) = self.cut.on_top((r.t + r.end) / 2.0) {
                let u = used.entry(self.cut.name(p)).or_default();
                *u = (u.0 + 1, u.1 + r.end - r.t);
            }
        }
        let mut used: Vec<_> = used.into_iter().filter(|(_, (n, _))| *n >= 4).collect();
        used.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
        if !used.is_empty() {
            let _ = writeln!(s, "\n## Sources used most\n");
            for (name, (n, t)) in used.iter().take(12) {
                let _ = writeln!(s, "- {name}: {n} shots, {t:.0} s");
            }
        }
        s
    }
}

#[cfg(test)]
mod tests;
