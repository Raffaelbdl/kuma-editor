use super::*;

/// A project of 30 fps: `main` plays `tracks`, beside the entries of `bin`.
fn project(tracks: Value, bin: Value) -> Project {
    let mut entries = json!({ "main": { "name": "Main", "source": { "tracks": tracks, "markers": [] } } });
    entries.as_object_mut().unwrap().extend(bin.as_object().unwrap().clone());
    serde_json::from_value(json!({ "version": kuma_core::PROJECT_VERSION, "name": "t", "master": "main", "fps": { "num": 30, "den": 1 }, "width": 1920, "height": 1080, "sample_rate": 48000, "bin": entries })).unwrap()
}

fn film(name: &str, seconds: f64) -> Value {
    json!({ "name": name, "source": { "path": format!("{name}.mp4"), "kind": "video" }, "meta": { "duration": seconds, "has_audio": true } })
}

fn sound(name: &str, seconds: f64) -> Value {
    json!({ "name": name, "source": { "path": format!("{name}.wav"), "kind": "audio" }, "meta": { "duration": seconds, "has_audio": true } })
}

fn track(kind: &str, clips: Value) -> Value {
    json!({ "id": format!("t-{kind}"), "kind": kind, "clips": clips })
}

fn clip(id: &str, bin: &str, start: f64, end: f64, from: f64) -> Value {
    json!({ "id": id, "bin": bin, "start": start, "end": end, "in": from })
}

/// The whole of `main`, the overlay clips named in `texts` having that text on them.
fn cut<'p>(p: &'p Project, texts: &[(&str, &str)]) -> Cut<'p> {
    Cut::of(p, "main", (0.0, f64::INFINITY), BTreeMap::new(), &mut |pl| texts.iter().find(|(id, _)| *id == pl.clip.id).map_or(String::new(), |(_, text)| text.to_string()))
}

fn cues(words: &[(f64, f64, &str)]) -> Captions {
    Captions { cues: words.iter().map(|&(start, end, text)| kuma_overlay::Cue { start, end, text: text.into() }).collect(), offset: 0.0, words_per_line: Some(1) }
}

fn kinds(f: &[Finding]) -> Vec<(&'static str, f64)> {
    f.iter().map(|f| (f.kind, f.t)).collect()
}

fn overlay() -> Value {
    json!({ "name": "Title", "source": { "overlay": "overlays/title", "vars": {} } })
}

#[test]
fn the_clock_reads_as_the_sheets_do() {
    assert_eq!([0.0, 9.96, 62.34, 600.0].map(clock), ["0:00.0", "0:09.9", "1:02.3", "10:00.0"]);
}

/// Three frames of the source's next shot at the end of a clip are a slip; a clip three
/// frames long, cut on purpose at both ends, is not.
#[test]
fn stray_frames_are_at_one_edge_of_a_clip() {
    let p = project(json!([track("video", json!([clip("a", "one", 0.0, 2.0, 5.0), clip("b", "two", 2.0, 4.0, 0.0), clip("c", "one", 4.0, 4.1, 0.0), clip("d", "two", 4.1, 6.0, 5.0)]))]), json!({ "one": film("one", 20.0), "two": film("two", 20.0) }));
    let cut = cut(&p, &[]);
    let edits = cut.edits();
    assert_eq!(edits, [0.0, 2.0, 4.0, 4.1, 6.0]);
    let found = stray_frames(&cut, &[(0.0, 1.9), (1.9, 2.0), (2.0, 4.0), (4.0, 4.1), (4.1, 6.0)], &edits);
    assert_eq!(kinds(&found), [("stray_frames", 1.9)]);
    assert!(found[0].what.starts_with("3 frames of another shot at the end of `one`: its source cuts at 6.90 s"), "{}", found[0].what);
    assert_eq!(found[0].weight, Weight::Problem);
    // A third of a second may be a fast cut.
    let longer = stray_frames(&cut, &[(0.0, 1.7), (1.7, 2.0), (2.0, 4.0), (4.0, 4.1), (4.1, 6.0)], &edits);
    assert_eq!((kinds(&longer), longer[0].weight), (vec![("stray_frames", 1.7)], Weight::Look));
}

/// A clip split in place is one shot.
#[test]
fn a_split_is_not_an_edit() {
    let p = project(json!([track("video", json!([clip("a", "one", 0.0, 2.0, 5.0), clip("b", "one", 2.0, 4.0, 7.0), clip("c", "one", 4.0, 5.0, 1.0)]))]), json!({ "one": film("one", 20.0) }));
    assert_eq!(cut(&p, &[]).edits(), [0.0, 4.0, 5.0]);
}

#[test]
fn a_shot_shown_twice_is_said_where_it_comes_back() {
    let p = project(json!([track("video", json!([clip("a", "one", 0.0, 2.0, 5.0), clip("b", "two", 2.0, 4.0, 0.0), clip("c", "one", 4.0, 6.0, 6.0), clip("d", "one", 6.0, 8.0, 12.0)]))]), json!({ "one": film("one", 20.0), "two": film("two", 20.0) }));
    let found = repeats(&cut(&p, &[]));
    assert_eq!(kinds(&found), [("repeated_shot", 4.0)]);
    assert_eq!(found[0].what, "1.0 s of `one` already shown at 0:00.0");
    assert_eq!(found[0].clips, ["c", "a"]);
}

/// A label half a second into the next shot belongs to the one before; one that spans the
/// cut evenly is there for both.
#[test]
fn an_overlay_slightly_past_a_cut_is_worth_a_look() {
    let p = project(
        json!([track("video", json!([clip("a", "one", 0.0, 3.0, 5.0), clip("b", "two", 3.0, 8.0, 0.0)])), track("overlay", json!([clip("label", "title", 0.5, 3.5, 0.0), clip("across", "title", 2.0, 4.0, 0.0), clip("early", "title", 2.8, 6.0, 0.0)]))]),
        json!({ "one": film("one", 20.0), "two": film("two", 20.0), "title": overlay() }),
    );
    let cut = cut(&p, &[]);
    let found = spills(&cut, &cut.edits());
    assert_eq!(kinds(&found), [("overlay_past_cut", 3.0), ("overlay_before_cut", 2.8)]);
}

#[test]
fn text_is_timed_against_reading_it_once() {
    let p = project(json!([track("video", json!([clip("a", "one", 0.0, 9.0, 5.0)])), track("overlay", json!([clip("quick", "title", 0.0, 1.0, 0.0), clip("slow", "title", 1.0, 5.0, 0.0)]))]), json!({ "one": film("one", 20.0), "title": overlay() }));
    let line = "Thirty characters of text here";
    let found = unreadable(&cut(&p, &[("quick", line), ("slow", line)]));
    assert_eq!(kinds(&found), [("short_text", 0.0)]);
    assert!(reading_time("取材協力") > reading_time("abcd"), "a han character takes longer than a letter");
}

#[test]
fn texts_over_each_other_are_found_by_where_they_draw() {
    let p = project(json!([track("video", json!([clip("a", "one", 0.0, 9.0, 5.0)])), track("overlay", json!([clip("x", "title", 0.0, 4.0, 0.0), clip("y", "title", 2.0, 6.0, 0.0)]))]), json!({ "one": film("one", 20.0), "title": overlay() }));
    let cut = cut(&p, &[("x", "one"), ("y", "two")]);
    let at = |y: [f64; 4]| stacked(&cut, &move |asked| asked.iter().map(|(p, _)| Some(if p.clip.id == "x" { [0.1, 0.1, 0.5, 0.3] } else { y })).collect());
    assert_eq!(kinds(&at([0.2, 0.15, 0.6, 0.35])), [("text_over_text", 2.0)]);
    assert!(at([0.1, 0.7, 0.5, 0.9]).is_empty(), "apart");
    assert!(at([0.0, 0.0, 1.0, 1.0]).is_empty(), "a backdrop");
}

/// A bake's files are its clip's frames, the first numbered 1: blank here, then a box.
#[test]
fn where_a_title_draws_is_read_off_its_bake() {
    if !kuma_overlay::media::ffprobe_available() {
        eprintln!("ffmpeg not available; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    for (n, filter) in [(1, "null"), (2, "drawbox=x=32:y=18:w=64:h=36:color=white@1:t=fill:replace=1")] {
        let args = ["-f", "lavfi", "-i", &format!("color=black@0:size=320x180,format=rgba,{filter}"), "-frames:v", "1", &dir.path().join(format!("frame_{n:06}.png")).to_string_lossy()].map(String::from);
        kuma_overlay::media::ffmpeg(&args).unwrap();
    }
    let p = project(json!([track("overlay", json!([clip("x", "title", 1.0, 1.0 + 2.0 / 30.0, 0.0), clip("unbaked", "title", 2.0, 3.0, 0.0)]))]), json!({ "title": overlay() }));
    let bakes = Bakes::from([("x".to_string(), kuma_mlt::OverlayBake { resource: dir.path().join("frame_%06d.png"), is_still: false })]);
    let places = placements(&p, "main");
    let ask = |t: f64| (&places[0], t);
    let second = 1.0 + 1.0 / 30.0;
    let found = drawn_at(&p, &bakes, &[ask(second), ask(1.0), (&places[1], 2.5), ask(second)], &AtomicBool::new(false));
    assert_eq!(found, [Some([0.1, 0.1, 0.3, 0.3]), None, None, Some([0.1, 0.1, 0.3, 0.3])]);
}

/// A nested sequence whose `in` starts it a second into its titles shows them from there,
/// whatever its speed and theirs, and played backwards too.
#[test]
fn a_title_cut_at_its_start_is_looked_at_where_it_plays() {
    let title = |id: &str, speed: f64| json!({ "id": id, "bin": "title", "start": 0.0, "end": 6.0, "speed": speed });
    let part = json!({ "name": "Part", "source": { "tracks": [track("overlay", json!([title("plain", 1.0)])), { "id": "t2", "kind": "overlay", "clips": [title("quick", 2.0)] }, { "id": "t3", "kind": "overlay", "clips": [title("back", -2.0)] }] } });
    let p = project(json!([track("video", json!([{ "id": "n", "bin": "part", "start": 10.0, "end": 12.0, "in": 1.0, "speed": 2.0 }]))]), json!({ "part": part, "title": overlay() }));
    let found = placements(&p, "main");
    assert_eq!(found.iter().map(|p| (p.clip.id.as_str(), p.from, p.to)).collect::<Vec<_>>(), [("plain", 10.0, 12.0), ("quick", 10.0, 12.0), ("back", 10.0, 12.0)]);
    for p in &found {
        for (t, second) in [(10.0, 1.0), (11.0, 3.0), (12.0, 5.0)] {
            assert!((p.clip_time(t) - second).abs() < 1e-9, "`{}` at {t}: {}", p.clip.id, p.clip_time(t));
        }
    }
}

/// An edge inside a word that sounds on both sides of it; not one in the pause beside it,
/// nor one the next clip carries on from.
#[test]
fn a_cut_inside_a_word_is_heard_in_the_source() {
    let p = project(json!([track("audio", json!([clip("a", "voice", 0.0, 1.5, 0.0), clip("b", "voice", 1.5, 2.0, 1.5), clip("c", "voice", 2.0, 3.0, 5.0)]))]), json!({ "voice": sound("voice", 30.0) }));
    let mut cut = cut(&p, &[]);
    cut.captions.insert("voice-subs".into(), cues(&[(1.2, 1.8, "Toaru"), (1.85, 2.6, "Anbu"), (5.0, 5.4, "non"), (6.5, 6.9, "plus")]));
    let loud: Peaks = vec![0.8; 3000];
    let found = cut_sound(&cut, &BTreeMap::from([("voice", loud.clone())]));
    assert_eq!(kinds(&found), [("cut_word", 2.0)], "{found:?}");
    assert!(found[0].what.contains("ends in the middle of “Anbu”"), "{}", found[0].what);
    let mut paused = loud;
    paused[190..210].fill(0.0);
    assert!(cut_sound(&cut, &BTreeMap::from([("voice", paused)])).is_empty(), "whisper's times are rough; the waveform says it is a pause");
}

#[test]
fn a_sound_effect_is_checked_for_its_attack_and_its_tail() {
    let p = project(json!([track("audio", json!([clip("a", "stamp", 1.0, 3.0, 0.0), clip("b", "horn", 5.0, 6.0, 0.0)]))]), json!({ "stamp": sound("stamp", 2.0), "horn": sound("horn", 4.0) }));
    let cut = cut(&p, &[]);
    let stamp: Peaks = (0..200).map(|i| if (100..120).contains(&i) { 0.9 } else { 0.0 }).collect();
    let peaks = BTreeMap::from([("stamp", stamp), ("horn", vec![0.7; 400])]);
    assert_eq!(kinds(&late_sounds(&cut, &peaks)), [("late_sound", 1.0)]);
    let cutoff = cut_sound(&cut, &peaks);
    assert_eq!(kinds(&cutoff), [("cut_sound", 6.0)]);
    assert!(cutoff[0].what.contains("3.0 s of it left"), "{}", cutoff[0].what);
}

#[test]
fn two_recordings_speaking_at_once_are_one_finding_a_stretch() {
    let w = |start: f64, bin: &str, gain: f64| Word { start, end: start + 0.4, text: "mot".into(), bin: bin.into(), gain };
    assert_eq!(kinds(&two_voices(&[w(1.0, "mic", 1.0), w(1.1, "cam", 1.0), w(1.6, "mic", 1.0), w(1.7, "cam", 1.0)])), [("two_voices", 1.1)]);
    assert!(two_voices(&[w(1.0, "mic", 1.0), w(1.1, "extract", 0.2)]).is_empty(), "a bed under the voice");
}

/// Two transcripts of one recording (`voice-subs`, `voice-subs-2`) are its words once, a
/// piece of a split one (`voice-subs-3-1`) is among them, and
/// another recording's whose id starts the same are not its words.
#[test]
fn a_recording_is_transcribed_by_its_own_entries() {
    let all = BTreeMap::from([
        ("voice-subs".to_string(), cues(&[(0.0, 0.5, "un"), (0.6, 1.0, "deux")])),
        ("voice-subs-2".to_string(), cues(&[(0.0, 0.5, "un"), (0.6, 1.0, "deux"), (1.1, 1.5, "trois")])),
        ("voice-subs-3-1".to_string(), cues(&[(2.0, 2.5, "quatre")])),
        ("voice2-subs".to_string(), cues(&[(0.0, 9.0, "autre")])),
    ]);
    assert_eq!(transcript(&all, "voice").iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["un", "deux", "trois", "quatre"]);
}

#[test]
fn what_names_a_file_is_not_text_on_screen() {
    assert!(["../captures/a.png", "photo.jpg", "https://x.y/z", "#ff0000"].into_iter().all(names_a_file));
    assert!(!["80 %", "Ville : ???", "Satō vs. Oshio", "3e", "取材協力"].into_iter().any(names_a_file));
}

#[test]
fn a_shot_is_seen_at_both_ends() {
    assert_eq!(picks(0, 15, 30.0), [7], "half a second: once");
    assert_eq!(picks(30, 90, 30.0), [34, 59, 85]);
    assert!(picks(0, 300, 30.0).len() == 7);
}
