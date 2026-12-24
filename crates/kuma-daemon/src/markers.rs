//! Markers: notes on moments of a sequence — the person's, for the agent to answer, and
//! the agent's own.
//!
//! A marker is the document's (`Marker { t, label, color, origin }` in a sequence's
//! `markers`), and it says who left it: [`stamp`] writes the head of the adding edit's
//! origin into it as the edit lands. Seen from here it is listed with an id an edit can
//! name, who left it, and whether one has answered it. Markers have no id of their own, so
//! the id is derived from where the marker is (`<sequence>@<t>`), and whether it is done is
//! the daemon's, never written into the document: kept in a file beside it ([`save`],
//! [`load`]) so a restart does not reopen what was answered. A step that moves a marker
//! changes its id, and its answer follows ([`moves`]).

use std::collections::BTreeMap;
use std::path::Path;

use kuma_core::{BinId, BinSource, Marker, Project, Sequence};
use serde::{Deserialize, Serialize};

use crate::history;

/// A marker's id: its sequence and its time to the millisecond, `master@8.600`.
pub fn marker_id(sequence: &str, t: f64) -> String {
    format!("{sequence}@{}", Marker::time_key(t))
}

/// `agent`, `user` or `other`: who left `m`, read off its origin as an edit's author is. A
/// marker without one is an older file's, from before markers said, and those were all a
/// person's.
pub fn author(m: &Marker) -> &'static str {
    m.origin.as_deref().map_or("user", history::author)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarkerInfo {
    pub id: String,
    pub sequence: BinId,
    /// 1-based, among all this sequence's markers in time order: what the editor numbers it.
    pub index: usize,
    pub t: f64,
    pub label: String,
    pub color: Option<String>,
    /// As the document has it: who left it (`ui`, `mcp`…), or null for an older marker.
    pub origin: Option<String>,
    /// `user`, `agent` or `other` ([`author`]).
    pub author: String,
    /// Left for the agent and not answered: a comment in its label, not the agent's own,
    /// not done. What the editor counts and the agent reads as a request.
    pub waiting: bool,
    /// The revision that answered it, or the one current when it was ticked by hand.
    pub done: Option<u64>,
    /// `agent`, `user` or `other`: who answered it (a tick is the user's).
    pub done_by: Option<String>,
}

/// How a marker was answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    pub revision: u64,
    pub by: String,
}

/// Which markers are done, by id. The latest answer wins: an edit naming a marker, a tick,
/// or an untick, which forgets both. In id order, so the file [`save`] writes is the same for
/// the same answers.
pub type Answers = BTreeMap<String, Done>;

/// The answers kept in `path` for the markers `p` has: none when there is no file, or one
/// that does not read (said, not fatal: it costs the ticks, never the project). An answer
/// whose marker is gone — deleted or moved in the file with no daemon to see it — is dropped.
pub fn load(path: &Path, p: &Project) -> Answers {
    if !path.exists() {
        return Answers::new();
    }
    let read = || anyhow::Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?);
    let mut answers = read().unwrap_or_else(|e| {
        tracing::warn!("markers' answers not read from {}: {e:#}", path.display());
        Answers::new()
    });
    answers.retain(|id, _| exists(p, id));
    answers
}

/// Write `answers` to `path`, replacing it atomically.
pub fn save(path: &Path, answers: &Answers) -> anyhow::Result<()> {
    crate::jobs::write_atomic(path, &serde_json::to_vec_pretty(answers)?)
}

/// The marker of `before` each one of `after` was, both one sequence's: the same one left where
/// it was, else one moved (same label, colour and origin), else the one edited in place, its
/// label or its origin telling it from another put there. Each is matched once, in time order,
/// so of several alike only the ones that went away pair with ones that appeared. A marker of
/// `after` without an origin may be anyone's: a client can write markers back without them.
fn were<'a>(before: &'a [Marker], after: &[Marker]) -> Vec<Option<&'a Marker>> {
    fn by_time(m: &[Marker]) -> Vec<usize> {
        let mut order: Vec<usize> = (0..m.len()).collect();
        order.sort_by(|a, b| m[*a].t.total_cmp(&m[*b].t));
        order
    }
    let there = |a: &Marker, b: &Marker| Marker::time_key(a.t) == Marker::time_key(b.t);
    let alike = |a: &Marker, b: &Marker| a.label == b.label && a.color == b.color;
    let same = |a: &Marker, b: &Marker| alike(a, b) && a.origin == b.origin;
    let unsaid = |a: &Marker, b: &Marker| alike(a, b) && b.origin.is_none();
    let passes: [&dyn Fn(&Marker, &Marker) -> bool; 7] = [
        &|a, b| there(a, b) && same(a, b),
        &|a, b| there(a, b) && unsaid(a, b),
        &same,
        &unsaid,
        &|a, b| there(a, b) && a.label == b.label,
        &|a, b| there(a, b) && a.origin == b.origin,
        &there,
    ];
    let mut left = by_time(before);
    let order = by_time(after);
    let mut was = vec![None; after.len()];
    for matches in passes {
        for &i in &order {
            if was[i].is_none() {
                was[i] = left.iter().position(|&b| matches(&before[b], &after[i])).map(|at| &before[left.remove(at)]);
            }
        }
    }
    was
}

/// Where a step took the markers: each one's id before it and after.
pub struct Moves(Vec<(String, String)>);

/// The [`Moves`] from `before` to `after`, or `None` when their lists do not [`differ`].
pub fn moves(before: &Project, after: &Project) -> Option<Moves> {
    if !differ(before, after) {
        return None;
    }
    let mut ids = Vec::new();
    for (seq, s) in after.sequences() {
        let old = before.seq(seq).map_or(&[][..], |w| &w.markers[..]);
        for (m, was) in s.markers.iter().zip(were(old, &s.markers)) {
            let id = marker_id(seq, m.t);
            match was {
                Some(w) => ids.push((marker_id(seq, w.t), id)),
                // New: it has an answer only if the step itself named it.
                None if !exists(before, &id) => ids.push((id.clone(), id)),
                None => {}
            }
        }
    }
    Some(Moves(ids))
}

impl Moves {
    /// Give each marker the answer it had under its old id. The answers of the ones gone
    /// are dropped, so a marker put later at that moment starts unanswered. Whether any
    /// changed.
    pub fn carry(&self, answers: &mut Answers) -> bool {
        let next: Answers = self.0.iter().filter_map(|(old, new)| Some((new.clone(), answers.get(old)?.clone()))).collect();
        let changed = next != *answers;
        *answers = next;
        changed
    }
}

/// Every marker in `p`: the master's first, then the other sequences' in bin order.
pub fn list(p: &Project, answers: &Answers) -> Vec<MarkerInfo> {
    let master = p.master_seq().map(|s| (&p.master, s));
    let others = p.sequences().filter(|(id, _)| **id != p.master);
    master.into_iter().chain(others).flat_map(|(id, s)| of_sequence(id, s, answers)).collect()
}

/// Whether `id` names a marker in `p`, found without listing them.
pub fn exists(p: &Project, id: &str) -> bool {
    let Some((seq, _)) = id.rsplit_once('@') else { return false };
    p.seq(seq).is_some_and(|s| s.markers.iter().any(|m| marker_id(seq, m.t) == id))
}

/// Whether `a` and `b` list different markers, done or not: one added, removed, moved,
/// relabelled, recoloured or attributed, or another master to list first. Compares the
/// markers in place rather than building either list.
pub fn differ(a: &Project, b: &Project) -> bool {
    fn marks(p: &Project) -> impl Iterator<Item = (&BinId, &Marker)> {
        p.sequences().flat_map(|(id, s)| s.markers.iter().map(move |m| (id, m)))
    }
    a.master != b.master || !marks(a).eq(marks(b))
}

/// Say who left each marker of `after` that does not say: whoever left the marker it was in
/// `before`, there or moved ([`were`]) — so a client that writes a whole `markers` array back
/// without origins re-attributes nothing, and an older marker stays unattributed — or else
/// `origin`'s head, the edit that added it (`ui` when it has none, the editor's default). A
/// marker that says already keeps what it says.
pub fn stamp(before: &Project, after: &mut Project, origin: &str) {
    let head = match history::head(origin) {
        "" => "ui",
        h => h,
    };
    for (id, item) in after.bin.iter_mut() {
        let BinSource::Sequence(s) = &mut item.source else { continue };
        let was = before.seq(id).map_or(&[][..], |w| &w.markers[..]);
        let were = were(was, &s.markers);
        for (m, was) in s.markers.iter_mut().zip(were).filter(|(m, _)| m.origin.is_none()) {
            m.origin = was.map_or_else(|| Some(head.to_string()), |w| w.origin.clone());
        }
    }
}

fn of_sequence(id: &BinId, s: &Sequence, answers: &Answers) -> Vec<MarkerInfo> {
    let mut marks: Vec<_> = s.markers.iter().collect();
    marks.sort_by(|a, b| a.t.total_cmp(&b.t));
    marks
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            let mid = marker_id(id, m.t);
            let done = answers.get(&mid);
            let author = author(m);
            MarkerInfo {
                index: i + 1,
                sequence: id.clone(),
                t: m.t,
                label: m.label.clone(),
                color: m.color.clone(),
                origin: m.origin.clone(),
                author: author.to_string(),
                waiting: !m.label.trim().is_empty() && author != "agent" && done.is_none(),
                done: done.map(|d| d.revision),
                done_by: done.map(|d| d.by.clone()),
                id: mid,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn markers(p: &Project, seq: &str) -> Vec<Marker> {
        p.seq(seq).unwrap().markers.clone()
    }

    fn set_markers(p: &mut Project, seq: &str, m: serde_json::Value) {
        let BinSource::Sequence(s) = &mut p.bin.get_mut(seq).unwrap().source else { unreachable!() };
        s.markers = serde_json::from_value(m).unwrap();
    }

    #[test]
    fn markers_are_listed_by_where_they_are_with_who_left_them() {
        assert_eq!(marker_id("master", 8.6), "master@8.600");
        assert_eq!(marker_id("intro", 0.0), "intro@0.000");
        let p: Project = serde_json::from_value(json!({
            "master": "main",
            "bin": {
                "a": { "source": { "tracks": [], "markers": [{ "t": 1.0, "label": "nested" }] } },
                "main": { "source": { "tracks": [], "markers": [
                    { "t": 8.6, "label": "HUD fights the subtitles", "color": "#f00", "origin": "ui" },
                    { "t": 2.0, "label": "" },
                    { "t": 1.25, "label": "too fast" },
                    { "t": 4.0, "label": "TODO: tighten", "origin": "mcp" }
                ] } }
            }
        }))
        .unwrap();
        let answers: Answers = [("main@8.600".to_string(), Done { revision: 3, by: "agent".into() })].into();
        let all = list(&p, &answers);
        let got: Vec<(&str, usize, &str, bool, Option<u64>)> = all.iter().map(|m| (m.id.as_str(), m.index, m.author.as_str(), m.waiting, m.done)).collect();
        assert_eq!(
            got,
            [
                ("main@1.250", 1, "user", true, None),
                ("main@2.000", 2, "user", false, None),
                ("main@4.000", 3, "agent", false, None),
                ("main@8.600", 4, "user", false, Some(3)),
                ("a@1.000", 1, "user", true, None)
            ],
            "the master first; an empty label, the agent's own and an answered one wait for nothing"
        );
        assert_eq!(all[3].done_by.as_deref(), Some("agent"));
        assert_eq!(all[3].color.as_deref(), Some("#f00"));
        assert_eq!((all[0].origin.as_deref(), all[2].origin.as_deref()), (None, Some("mcp")));
        assert!(exists(&p, "main@8.600") && exists(&p, "a@1.000") && exists(&p, "main@2.000"));
        assert!(!exists(&p, "main@9.000") && !exists(&p, "nowhere"), "absent, malformed");

        let mut q = p.clone();
        assert!(!differ(&p, &q));
        q.name = "renamed".into();
        assert!(!differ(&p, &q), "only markers count");
        let BinSource::Sequence(s) = &mut q.bin.get_mut("main").unwrap().source else { unreachable!() };
        s.markers[1].label = "now it says something".into();
        assert!(differ(&p, &q), "an empty label counts too");
        let mut r = p.clone();
        let BinSource::Sequence(s) = &mut r.bin.get_mut("main").unwrap().source else { unreachable!() };
        s.markers[0].origin = Some("mcp".into());
        assert!(differ(&p, &r), "and so does who left it");
    }

    /// A new marker is the adding edit's; one the edit kept, even rewritten without its
    /// origin, stays whoever's it was — an older, unattributed one included.
    #[test]
    fn a_marker_is_stamped_with_the_edit_that_added_it() {
        let before: Project = serde_json::from_value(json!({
            "master": "main",
            "bin": { "main": { "source": { "tracks": [], "markers": [
                { "t": 1.0, "label": "too dark", "origin": "ui" },
                { "t": 2.0, "label": "an older note" }
            ] } } }
        }))
        .unwrap();
        let mut after = before.clone();
        set_markers(&mut after, "main", json!([
            { "t": 1.0, "label": "far too dark" },
            { "t": 2.0, "label": "an older note" },
            { "t": 3.0, "label": "TODO: the zone starts here" },
            { "t": 4.0, "label": "", "origin": "cli" }
        ]));
        stamp(&before, &mut after, "mcp: mark the zone");
        let origins: Vec<_> = markers(&after, "main").into_iter().map(|m| m.origin).collect();
        assert_eq!(origins, [Some("ui".into()), None, Some("mcp".into()), Some("cli".into())]);

        let mut fresh = before.clone();
        set_markers(&mut fresh, "main", json!([{ "t": 5.0, "label": "louder" }]));
        stamp(&before, &mut fresh, "");
        assert_eq!(markers(&fresh, "main")[0].origin.as_deref(), Some("ui"), "the editor's default");
        stamp(&before, &mut fresh, "mcp");
        assert_eq!(markers(&fresh, "main")[0].origin.as_deref(), Some("ui"), "stamped once");
    }

    /// Answers after the markers go from `before` to `after`, the ones at `answered` done;
    /// each is told by its revision, its time in seconds.
    fn carried(before: serde_json::Value, answered: &[f64], after: serde_json::Value) -> Vec<(String, u64)> {
        let mut p: Project = serde_json::from_value(json!({ "master": "main", "bin": { "main": { "source": { "tracks": [] } } } })).unwrap();
        set_markers(&mut p, "main", before);
        let mut q = p.clone();
        set_markers(&mut q, "main", after);
        let mut answers: Answers = answered.iter().map(|t| (marker_id("main", *t), Done { revision: *t as u64, by: "agent".into() })).collect();
        if let Some(m) = moves(&p, &q) {
            m.carry(&mut answers);
        }
        answers.into_iter().map(|(id, d)| (id, d.revision)).collect()
    }

    /// An answer goes where its marker went, whatever now stands where it was.
    #[test]
    fn an_answer_follows_its_marker() {
        let m = |t: f64, label: &str| json!({ "t": t, "label": label, "origin": "ui" });
        let at = |t: f64, revision: u64| (marker_id("main", t), revision);
        // Every marker lands on the next one's old moment.
        assert_eq!(
            carried(json!([m(1.0, "a"), m(2.0, "b"), m(3.0, "c")]), &[1.0, 3.0], json!([m(2.0, "a"), m(3.0, "b"), m(4.0, "c")])),
            [at(2.0, 1), at(4.0, 3)],
            "`b`, unanswered, takes neither neighbour's"
        );
        // Several alike pair in time order, whatever order they are written in; one that
        // stayed keeps its own.
        assert_eq!(carried(json!([m(2.0, "x"), m(1.0, "x"), m(9.0, "x")]), &[1.0, 9.0], json!([m(9.0, "x"), m(6.0, "x"), m(5.0, "x")])), [at(5.0, 1), at(9.0, 9)]);
        // Fewer than went away: the last has nowhere to go.
        assert_eq!(carried(json!([m(1.0, "x"), m(2.0, "x")]), &[1.0, 2.0], json!([m(5.0, "x")])), [at(5.0, 1)]);
        // Edited in place, it is the same marker; another label elsewhere is another marker.
        assert_eq!(carried(json!([m(1.0, "a"), m(2.0, "b")]), &[1.0, 2.0], json!([m(1.0, "a!"), m(5.0, "b!")])), [at(1.0, 1)]);
        // Another's marker with the same words is not this one.
        assert_eq!(carried(json!([m(1.0, "a")]), &[1.0], json!([{ "t": 5.0, "label": "a", "origin": "mcp" }])), []);
        assert_eq!(carried(json!([m(1.0, "a")]), &[1.0], json!([{ "t": 5.0, "label": "a", "color": "#f00", "origin": "ui" }])), []);
    }

    /// A new marker on an old one's moment is the edit's, though the same edit changes the
    /// old one and the new one is written first.
    #[test]
    fn a_marker_put_on_another_is_not_it() {
        let mut before: Project = serde_json::from_value(json!({ "master": "main", "bin": { "main": { "source": { "tracks": [] } } } })).unwrap();
        set_markers(&mut before, "main", json!([{ "t": 1.0, "label": "TODO", "origin": "mcp" }]));
        let new = json!({ "t": 1.0, "label": "too loud" });
        for old in [json!({ "t": 1.0, "label": "TODO", "color": "#f00" }), json!({ "t": 1.0, "label": "TODO: the zone", "origin": "mcp" })] {
            let mut after = before.clone();
            set_markers(&mut after, "main", json!([new, old]));
            stamp(&before, &mut after, "ui");
            let origins: Vec<_> = markers(&after, "main").into_iter().map(|m| m.origin).collect();
            assert_eq!(origins, [Some("ui".into()), Some("mcp".into())], "beside {old}");
        }
    }

    /// Moving a marker is not adding one: whoever left it still did.
    #[test]
    fn a_moved_marker_keeps_who_left_it() {
        let mut before: Project = serde_json::from_value(json!({ "master": "main", "bin": { "main": { "source": { "tracks": [] } } } })).unwrap();
        set_markers(&mut before, "main", json!([{ "t": 1.0, "label": "a", "origin": "ui" }, { "t": 2.0, "label": "an older note" }]));
        let mut after = before.clone();
        set_markers(&mut after, "main", json!([{ "t": 2.0, "label": "a" }, { "t": 3.0, "label": "an older note" }, { "t": 4.0, "label": "new" }]));
        stamp(&before, &mut after, "mcp: retime");
        let origins: Vec<_> = markers(&after, "main").into_iter().map(|m| m.origin).collect();
        assert_eq!(origins, [Some("ui".into()), None, Some("mcp".into())]);
    }

    /// What is saved is read back, less the answers whose marker is gone; no file, or one
    /// that does not parse, is no answers.
    #[test]
    fn answers_are_kept_for_the_markers_still_there() {
        let p: Project = serde_json::from_value(json!({
            "master": "main",
            "bin": { "main": { "source": { "tracks": [], "markers": [{ "t": 1.0, "label": "too dark" }] } } }
        }))
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("answers").join("t.kuma.json");
        assert!(load(&path, &p).is_empty(), "nothing kept yet");
        let answers: Answers = [
            ("main@1.000".to_string(), Done { revision: 4, by: "agent".into() }),
            ("main@2.000".to_string(), Done { revision: 5, by: "user".into() }),
        ]
        .into();
        save(&path, &answers).unwrap();
        let back = load(&path, &p);
        assert_eq!(back.len(), 1, "the marker at 2s is gone");
        assert_eq!(back["main@1.000"], Done { revision: 4, by: "agent".into() });
        std::fs::write(&path, "not json").unwrap();
        assert!(load(&path, &p).is_empty());
    }
}
