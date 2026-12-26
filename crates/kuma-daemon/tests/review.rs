//! A review of a real cut: rendered by melt, watched by ffmpeg. Skips without them. What
//! each check makes of a timeline is tested beside it (`src/review/tests.rs`).

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use kuma_daemon::review::{review, ReviewRequest};
use kuma_daemon::{AppState, Config, Libraries};
use serde_json::Value;

/// `reel` is two scenes, the second from 2 s on. The first clip runs three frames into it.
/// `tall` is a picture narrower than the frame.
const PROJECT: &str = r##"{
  "version": 12, "name": "t", "master": "main",
  "fps": { "num": 25, "den": 1 }, "width": 640, "height": 360, "sample_rate": 48000,
  "bin": {
    "reel": { "name": "Reel", "source": { "path": "reel.mp4", "kind": "video" }, "meta": { "duration": 4, "width": 640, "height": 360, "fps": { "num": 25, "den": 1 }, "has_audio": false } },
    "tall": { "name": "Tall", "source": { "path": "tall.png", "kind": "image" }, "meta": { "width": 300, "height": 360, "has_audio": false } },
    "main": { "name": "Main", "source": { "tracks": [
      { "id": "v1", "kind": "video", "clips": [
        { "id": "a", "start": 0, "end": 2, "bin": "reel", "in": 0.12 },
        { "id": "b", "start": 2, "end": 4, "bin": "tall" },
        { "id": "c", "start": 4, "end": 5, "bin": "reel", "in": 2.5 }
      ] }
    ] } }
  }
}"##;

fn fixture() -> (Arc<AppState>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = |n: &str| dir.path().join(n).to_string_lossy().into_owned();
    let ff = |args: &[&str]| kuma_overlay::media::ffmpeg(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
    ff(&[
        "-f", "lavfi", "-i", "color=0x305070:size=640x360:rate=25:duration=2", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=2",
        "-filter_complex", "[0:v][1:v]concat=n=2", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", &path("reel.mp4"),
    ]);
    ff(&["-f", "lavfi", "-i", "color=0xd0c0b0:size=300x360", "-frames:v", "1", &path("tall.png")]);
    let project_file = dir.path().join("t.kuma.json");
    std::fs::write(&project_file, PROJECT).unwrap();
    let config = Config {
        project_file,
        repo_root: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."),
        libraries: Libraries::new(dir.path().join("library")),
        bind: "127.0.0.1:0".parse().unwrap(),
    };
    (Arc::new(AppState::load(config).unwrap()), dir)
}

fn run(state: &AppState, req: &ReviewRequest) -> anyhow::Result<Value> {
    review(state, req, &|_, _| {}, &AtomicBool::new(false))
}

fn kinds(out: &Value) -> Vec<(String, f64)> {
    out["findings"].as_array().unwrap().iter().map(|f| (f["kind"].as_str().unwrap().to_string(), f["t"].as_f64().unwrap())).collect()
}

#[test]
fn a_cut_is_rendered_watched_and_written_down() {
    if !kuma_overlay::media::ffprobe_available() || !kuma_mlt::melt::melt_available() {
        eprintln!("ffmpeg/melt not available; skipping");
        return;
    }
    let (state, _dir) = fixture();
    let before = serde_json::to_string(&*state.project.read().unwrap()).unwrap();
    let out = run(&state, &ReviewRequest::default()).expect("a review");
    assert_eq!(serde_json::to_string(&*state.project.read().unwrap()).unwrap(), before, "a review is not an edit");

    // The slip is three frames before the first edit; the narrow picture is a look, with the
    // clip it belongs to.
    assert_eq!(out["shots"], 4, "{out}");
    let found = kinds(&out);
    assert_eq!(found[0], ("stray_frames".to_string(), 1.88), "{out}");
    assert!(found.contains(&("black_edges".to_string(), 2.0)), "{out}");
    let edges = out["findings"].as_array().unwrap().iter().find(|f| f["kind"] == "black_edges").unwrap();
    assert_eq!(edges["clips"], serde_json::json!(["b"]));

    let report = std::fs::read_to_string(out["report"].as_str().unwrap()).unwrap();
    assert!(report.contains("\n## Shot by shot"), "`kuma-mcp` cuts a long report there: {report}");
    assert!(report.contains("**0:01.8** stray_frames") && report.contains("| 0:04.0 | 1.0 | 1 | Reel @2.5 |"), "{report}");
    let sheets = out["sheets"].as_array().unwrap();
    assert_eq!(sheets.len(), 1);
    // Every frame picked is on the sheet: five across, two rows.
    let sheet = kuma_overlay::probe(std::path::Path::new(sheets[0].as_str().unwrap())).unwrap().meta;
    assert_eq!((sheet.width, sheet.height), (Some(5 * 380 + 4 * 4 + 2 * 2), Some(2 * 214 + 4 + 2 * 2)));

    // Asked again, the same video is watched, not rendered twice.
    let video = std::path::PathBuf::from(out["video"].as_str().unwrap());
    let made = std::fs::metadata(&video).unwrap().modified().unwrap();
    let again = run(&state, &ReviewRequest::default()).unwrap();
    assert_eq!((&again["video"], std::fs::metadata(&video).unwrap().modified().unwrap()), (&out["video"], made));

    // A part of it: its own render, times still the sequence's.
    let part = run(&state, &ReviewRequest { range: Some((2.0, 5.0)), ..Default::default() }).unwrap();
    assert_ne!(part["video"], out["video"]);
    assert_eq!((&part["shots"], &part["start"]), (&serde_json::json!(2), &serde_json::json!(2.0)));
    assert!(kinds(&part).contains(&("black_edges".to_string(), 2.0)), "{part}");

    // A video handed over is watched as it is, and only if it can be this cut.
    let given = run(&state, &ReviewRequest { video: Some(video.clone()), ..Default::default() }).unwrap();
    assert_eq!((kinds(&given), &given["shots"]), (found, &out["shots"]));
    let why = run(&state, &ReviewRequest { video: Some(video), range: Some((0.0, 2.0)), ..Default::default() }).unwrap_err().to_string();
    assert!(why.contains("not a render of the cut"), "{why}");

    // A prune takes reviews no one has just made.
    let kept = kuma_daemon::cache::prune(&state, false, &|_, _| {}).unwrap();
    assert_eq!((kept.freed.reviews.entries, kept.kept.reviews.entries), (0, 3));
    assert_eq!(kuma_daemon::cache::prune(&state, true, &|_, _| {}).unwrap().freed.reviews.entries, 3);
}

/// What cannot be reviewed is refused before anything is rendered.
#[test]
fn nonsense_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let project_file = dir.path().join("t.kuma.json");
    std::fs::write(&project_file, PROJECT).unwrap();
    let config = Config { project_file, repo_root: dir.path().to_path_buf(), libraries: Libraries::new(dir.path().join("library")), bind: "127.0.0.1:0".parse().unwrap() };
    let state = AppState::load(config).unwrap();
    let why = |req: ReviewRequest| run(&state, &req).unwrap_err().to_string();
    assert!(why(ReviewRequest { sequence: Some("nope".into()), ..Default::default() }).contains("nope"));
    assert!(why(ReviewRequest { range: Some((9.0, 12.0)), ..Default::default() }).contains("within the 5.00 s"));
    assert!(why(ReviewRequest { video: Some("gone.mp4".into()), ..Default::default() }).contains("no video at"));
}
