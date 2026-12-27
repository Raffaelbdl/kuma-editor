//! Sampling an overlay **entry**: the agent's half of the overlay workbench.

use std::sync::Arc;

use kuma_daemon::jobs::{overlay_project, sample_frames, SampleRequest};
use kuma_daemon::{AppState, Config, Libraries};

const PROJECT: &str = r##"{
  "version": 7, "name": "t", "master": "main",
  "fps": { "num": 30, "den": 1 }, "width": 320, "height": 240, "sample_rate": 48000,
  "bin": {
    "tag": { "name": "Tag", "source": { "overlay": "overlays/probe", "vars": {} } },
    "tag2": { "name": "Tag, again", "source": { "overlay": "overlays/probe", "vars": {} } },
    "navy": { "name": "Navy", "source": { "color": "#102030" } },
    "main": { "name": "Main", "source": { "tracks": [
      { "id": "v1", "kind": "video", "name": "V", "muted": false, "hidden": false, "transitions": [],
        "clips": [ { "id": "c1", "start": 0, "end": 2, "bin": "navy", "in": 0,
                     "speed": 1, "volume": 1, "muted": false, "effects": [], "label": "" } ] }
    ], "markers": [] } }
  }
}"##;

fn fixture() -> (Arc<AppState>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let project_file = dir.path().join("t.kuma.json");
    std::fs::write(&project_file, PROJECT).unwrap();

    let tpl = dir.path().join("overlays/probe");
    std::fs::create_dir_all(&tpl).unwrap();
    std::fs::write(tpl.join("overlay.json"), r#"{ "name": "Probe", "duration_default": 3 }"#).unwrap();
    std::fs::write(tpl.join("index.html"), "<html><body data-composition-id=\"root\"></body></html>").unwrap();

    let config = Config {
        project_file,
        repo_root: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."),
        libraries: Libraries::new(dir.path().join("library")),
        bind: "127.0.0.1:0".parse().unwrap(),
    };
    (Arc::new(AppState::load(config).unwrap()), dir)
}

fn req(overlay: Option<&str>, sequence: Option<&str>) -> SampleRequest {
    SampleRequest { t0: 1.0, sequence: sequence.map(str::to_string), overlay: overlay.map(str::to_string), ..Default::default() }
}

/// The reason this is a synthetic project rather than a clip added and removed around the sample: a
/// look must never be an edit.
#[test]
fn sampling_an_overlay_entry_leaves_the_document_alone() {
    let (state, _dir) = fixture();
    let before = serde_json::to_string(&*state.project.read().unwrap()).unwrap();
    let _ = sample_frames(&state, &req(Some("tag"), None), &|_, _| {}, None);
    let after = serde_json::to_string(&*state.project.read().unwrap()).unwrap();
    assert_eq!(before, after, "sampling an entry changed the project");
}

#[test]
fn an_entry_sample_refuses_what_it_cannot_mean() {
    let (state, _dir) = fixture();
    let why = |r: &SampleRequest| format!("{:#}", sample_frames(&state, r, &|_, _| {}, None).expect_err("should have been refused"));

    assert!(why(&req(Some("nope"), None)).contains("no bin entry"), "{}", why(&req(Some("nope"), None)));
    assert!(why(&req(Some("navy"), None)).contains("not an overlay entry"));
    assert!(why(&req(Some("main"), None)).contains("not an overlay entry"));
    // One timeline or one entry, never both: the times would mean different things.
    assert!(why(&req(Some("tag"), Some("main"))).contains("one or the other"));
}

#[test]
fn a_valid_entry_sample_reaches_the_renderer() {
    let (state, _dir) = fixture();
    match sample_frames(&state, &req(Some("tag"), None), &|_, _| {}, None) {
        Ok(samples) => assert_eq!(samples.len(), 1, "one time asked for, one frame back"),
        Err(e) => {
            let msg = format!("{e:#}");
            assert!(
                !msg.contains("no bin entry") && !msg.contains("not an overlay entry") && !msg.contains("one or the other"),
                "refused before rendering: {msg}"
            );
            eprintln!("no renderer on this machine, so only the request was checked: {msg}");
        }
    }
}

#[test]
fn the_synthetic_project_has_the_shape_the_sample_relies_on() {
    let (state, _dir) = fixture();
    let doc = state.project.read().unwrap().clone();

    let (p, seq) = overlay_project(&state, &doc, "tag", &req(Some("tag"), None)).unwrap();
    assert_eq!(p.master, seq);
    assert_eq!(p.bin.len(), 3, "the entry, a backdrop and the sequence: {:?}", p.bin.keys());
    assert_eq!((p.fps, p.revision), (doc.fps, doc.revision), "sampled at the real rate, cached by the real revision");
    assert_eq!((p.width, p.height), (doc.width, doc.height));
    let clips: Vec<_> = p.all_clips().map(|(_, _, c)| c).collect();
    assert_eq!(clips.len(), 2);
    assert!(clips.iter().all(|c| c.start == 0.0 && c.end == 3.0), "both clips run the overlay's default 3 s: {clips:?}");
    assert!(clips.iter().any(|c| c.bin == "tag"));
    assert_eq!(serde_json::to_value(&p.bin["tag"]).unwrap(), serde_json::to_value(&doc.bin["tag"]).unwrap());

    let portrait = SampleRequest { frame_width: Some(1080), frame_height: Some(1920), duration: Some(6.0), ..req(Some("tag"), None) };
    let (q, seq2) = overlay_project(&state, &doc, "tag", &portrait).unwrap();
    assert_eq!((q.width, q.height), (1080, 1920));
    assert!(q.all_clips().all(|(_, _, c)| c.end == 6.0));
    assert_ne!(seq, seq2, "a different view is a different cache key");
    assert_eq!((doc.width, doc.height), (320, 240));

    let clear = SampleRequest { backdrop: Some("transparent".into()), ..req(Some("tag"), None) };
    let (r, seq3) = overlay_project(&state, &doc, "tag", &clear).unwrap();
    let colours: Vec<_> = r.bin.values().filter_map(|i| match &i.source { kuma_core::BinSource::Color { color } => Some(color.clone()), _ => None }).collect();
    assert_eq!(colours, ["#00000000"]);
    assert_ne!(seq, seq3);
}

#[test]
fn an_entry_filed_in_a_folder_can_be_sampled() {
    let (state, _dir) = fixture();
    let mut doc = state.project.read().unwrap().clone();
    doc.bin.insert("titles".into(), serde_json::from_value(serde_json::json!({ "name": "Titles", "source": { "folder": true } })).unwrap());
    doc.bin.get_mut("tag").unwrap().parent = Some("titles".into());
    let (p, _) = overlay_project(&state, &doc, "tag", &req(Some("tag"), None)).unwrap();
    let issues = kuma_core::validate(&p, &kuma_core::ValidationContext { check_files: false, ..Default::default() });
    assert!(!kuma_core::validate::has_errors(&issues), "{issues:?}");
    assert_eq!(p.bin["tag"].parent, None);
}

fn pixel(png: &std::path::Path, x: u32, y: u32) -> Vec<u8> {
    std::process::Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(png).args(["-vf", &format!("crop=1:1:{x}:{y}"), "-pix_fmt", "rgb24", "-f", "rawvideo", "-"]).output().unwrap().stdout
}

#[test]
fn frames_at_chosen_times_tile_into_one_sheet() {
    if !kuma_overlay::media::ffprobe_available() || !kuma_mlt::melt::melt_available() {
        eprintln!("ffmpeg/melt not available; skipping");
        return;
    }
    let (state, _dir) = fixture();
    let req = SampleRequest { times: Some(vec![1.5, 0.5, 1.0]), tile: true, ..Default::default() };
    let out = kuma_daemon::jobs::sample(&state, &req, &|_, _| {}, None).expect("sample");
    let samples = out["samples"].as_array().unwrap();
    assert_eq!(samples.iter().map(|s| s["frame"].as_i64().unwrap()).collect::<Vec<_>>(), [45, 15, 30], "in the order asked: {out}");
    let sheet = std::path::PathBuf::from(out["sheet"].as_str().expect("a sheet"));
    let probe = kuma_overlay::probe(&sheet).unwrap();
    assert_eq!((probe.meta.width, probe.meta.height), (Some(960), Some(720)));
    let navy = |p: Vec<u8>| p.len() == 3 && (p[0] as i32 - 0x10).abs() <= 3 && (p[1] as i32 - 0x20).abs() <= 3 && (p[2] as i32 - 0x30).abs() <= 3;
    for (x, y) in [(240, 300), (720, 300), (240, 660)] {
        assert!(navy(pixel(&sheet, x, y)), "a frame at ({x}, {y}): {:?}", pixel(&sheet, x, y));
    }
    assert!(!navy(pixel(&sheet, 720, 660)), "the cell after the last frame is empty");

    let plain = kuma_daemon::jobs::sample(&state, &SampleRequest { times: Some(vec![0.5]), ..Default::default() }, &|_, _| {}, None).unwrap();
    assert!(plain["sheet"].is_null() && plain["samples"].as_array().unwrap().len() == 1);
    for times in [vec![], vec![-1.0], vec![0.1; 33]] {
        assert!(sample_frames(&state, &SampleRequest { times: Some(times.clone()), ..Default::default() }, &|_, _| {}, None).is_err(), "{times:?}");
    }
}

#[test]
fn a_cancelled_sample_renders_nothing() {
    let (state, dir) = fixture();
    let req = SampleRequest { times: Some(vec![0.5, 1.0]), ..Default::default() };
    let err = kuma_daemon::jobs::sample(&state, &req, &|_, _| {}, Some(&true.into())).expect_err("cancelled");
    assert_eq!(err.to_string(), "cancelled");
    assert_eq!(std::fs::read_dir(dir.path().join(".kuma/samples")).unwrap().count(), 0);
}

#[test]
fn several_entries_sample_as_rows_of_one_sheet() {
    let (state, dir) = fixture();
    let several = |entries: &[&str]| SampleRequest { entries: entries.iter().map(|e| e.to_string()).collect(), times: Some(vec![0.5, 1.5]), tile: true, ..Default::default() };
    let why = |r: &SampleRequest| format!("{:#}", kuma_daemon::jobs::sample(&state, r, &|_, _| {}, None).expect_err("should have been refused"));
    assert!(why(&SampleRequest { overlay: Some("tag".into()), ..several(&["tag", "tag2"]) }).contains("leave out `overlay`"));
    assert!(why(&SampleRequest { sequence: Some("main".into()), ..several(&["tag", "tag2"]) }).contains("leave out `overlay`"));
    assert!(why(&SampleRequest { times: Some(vec![0.1; 17]), ..several(&["tag", "tag2"]) }).contains("at most 32"), "34 frames in all");
    assert!(why(&several(&["tag", "navy"])).contains("not an overlay entry"));

    if !kuma_overlay::media::ffprobe_available() || !kuma_mlt::melt::melt_available() {
        eprintln!("ffmpeg/melt not available; skipping the render");
        return;
    }
    // A page with no animation says so, or hyperframes waits for a timeline that never comes.
    std::fs::write(dir.path().join("overlays/probe/index.html"), "<html><body data-composition-id=\"root\" data-no-timeline></body></html>").unwrap();
    let out = match kuma_daemon::jobs::sample(&state, &several(&["tag", "tag2", "tag"]), &|_, _| {}, None) {
        Ok(out) => out,
        Err(e) => return eprintln!("no overlay renderer on this machine, so only the request was checked: {e:#}"),
    };
    let samples = out["samples"].as_array().unwrap();
    let shown: Vec<(&str, f64)> = samples.iter().map(|s| (s["overlay"].as_str().unwrap(), s["t"].as_f64().unwrap())).collect();
    assert_eq!(shown, [("tag", 0.5), ("tag", 1.5), ("tag2", 0.5), ("tag2", 1.5)], "each entry once, in the order asked, at every time");
    let probe = kuma_overlay::probe(std::path::Path::new(out["sheet"].as_str().expect("a sheet"))).unwrap();
    assert_eq!((probe.meta.width, probe.meta.height), (Some(960), Some(720)));
}
