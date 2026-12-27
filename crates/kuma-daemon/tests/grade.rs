//! Grades in a rendered frame, and `sample_frames`' `before`. Needs melt and ffmpeg; skips without.

use std::path::Path;
use std::sync::Arc;

use kuma_daemon::AppState;
use serde_json::{json, Value};

mod common;
use common::{edit, lavfi, load};

/// A grey and a cool, slightly desaturated clip, a second each.
const PROJECT: &str = r##"{
  "version": 12, "name": "t", "master": "main",
  "fps": { "num": 30, "den": 1 }, "width": 64, "height": 36, "sample_rate": 48000,
  "bin": {
    "grey": { "name": "Grey", "source": { "color": "#808080" } },
    "cool": { "name": "Cool", "source": { "color": "#405068" } },
    "main": { "name": "Main", "source": { "tracks": [
      { "id": "v1", "kind": "video", "name": "V", "clips": [
        { "id": "g", "start": 0, "end": 1, "bin": "grey" },
        { "id": "c", "start": 1, "end": 2, "bin": "cool", "effects": [ { "type": "grade", "saturation": 0.5 } ] }
      ] }
    ], "markers": [] } }
  }
}"##;

fn fixture() -> Option<(Arc<AppState>, tempfile::TempDir)> {
    if !kuma_overlay::media::ffprobe_available() || !kuma_mlt::melt::melt_available() {
        eprintln!("melt/ffmpeg not available; skipping");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    Some((Arc::new(load(dir.path(), PROJECT)), dir))
}

fn sample(state: &AppState, mut req: Value) -> anyhow::Result<Value> {
    req["t0"] = json!(0);
    kuma_daemon::jobs::sample(state, &serde_json::from_value(req).unwrap(), &|_, _| {}, None)
}

/// The middle pixel of a sampled frame.
fn middle(sample: &Value) -> [i32; 3] {
    let png = Path::new(sample["path"].as_str().unwrap());
    let meta = kuma_overlay::probe(png).unwrap().meta;
    let (w, h) = (meta.width.unwrap() as usize, meta.height.unwrap() as usize);
    let bytes = kuma_overlay::media::rgb24(png).unwrap();
    let i = ((h / 2) * w + w / 2) * 3;
    [bytes[i], bytes[i + 1], bytes[i + 2]].map(i32::from)
}

fn pixel(state: &AppState, t: f64) -> [i32; 3] {
    middle(&sample(state, json!({ "times": [t] })).unwrap()["samples"][0])
}

#[test]
fn a_sample_compares_before_and_after() {
    let Some((state, _dir)) = fixture() else { return };
    let doc = serde_json::to_string(&*state.project.read().unwrap()).unwrap();
    let blue = |s: &Value| { let p = middle(s); p[2] - p[0] };

    for without in [json!({ "kinds": ["grade"] }), json!({ "clips": ["c"], "effects": [0] })] {
        let out = sample(&state, json!({ "times": [1.2, 1.8], "tile": true, "before": { "without": without } })).unwrap();
        assert_eq!((out["before"].as_array().unwrap().len(), out["samples"].as_array().unwrap().len()), (2, 2));
        assert!(blue(&out["before"][0]) > blue(&out["samples"][0]) + 8, "the grade takes colour out: {out}");
        let sheet = kuma_overlay::probe(Path::new(out["sheet"].as_str().unwrap())).unwrap().meta;
        assert_eq!((sheet.width, sheet.height), (Some(960), Some(540)), "two columns, two rows");
    }
    assert_eq!(serde_json::to_string(&*state.project.read().unwrap()).unwrap(), doc, "a comparison is not an edit");

    let r = state.project.read().unwrap().revision;
    edit(&state, json!([{ "op": "replace", "path": "/bin/grey/source/color", "value": "#ff0000" }])).unwrap();
    let out = sample(&state, json!({ "times": [0.5], "before": { "revision": r } })).unwrap();
    let (b, a) = (middle(&out["before"][0]), middle(&out["samples"][0]));
    assert!((b[0] - b[1]).abs() < 4 && a[0] > 240 && a[1] < 15, "before grey {b:?}, after red {a:?}");

    for (before, says) in [
        (json!({ "without": { "kinds": ["grad"] } }), "takes nothing out"),
        (json!({ "without": { "clips": ["nope"] } }), "no clip `nope`"),
        (json!({ "without": { "clips": ["c"], "effects": [3] } }), "none at 3"),
        (json!({ "without": { "kinds": ["grade"], "clips": ["c"], "effects": [0] } }), "effects of one clip"),
        (json!({ "revision": 99999 }), "not in the history"),
    ] {
        let e = sample(&state, json!({ "times": [0.5], "before": before })).unwrap_err().to_string();
        assert!(e.contains(says), "{e}");
    }
}

#[test]
fn a_keyed_grade_moves_its_light_in_the_render() {
    let Some((state, _dir)) = fixture() else { return };
    edit(&state, json!([{ "op": "add", "path": "/bin/main/source/tracks/0/clips/0/effects", "value": [
        { "type": "grade", "keyframes": [{ "t": 0, "exposure": -1 }, { "t": 0.5, "exposure": 1 }] }
    ] }])).unwrap();
    let (start, end) = (pixel(&state, 0.0)[0], pixel(&state, 0.9)[0]);
    assert!(start < 110 && end > 150, "darker than mid grey, then brighter: {start} → {end}");
}

/// An entry's own grade is what every placement starts from, and a clip's grade acts on that.
#[test]
fn an_entrys_grade_is_what_its_clips_start_from() {
    let Some((state, dir)) = fixture() else { return };
    let card = dir.path().join("card.png");
    lavfi("color=c=0x808080:s=64x36", &["-frames:v", "1"], &card);
    edit(&state, json!([
        { "op": "add", "path": "/bin/card", "value": { "name": "Card", "source": { "path": "card.png", "kind": "image" }, "effects": [{ "type": "grade", "exposure": -1 }] } },
        { "op": "replace", "path": "/bin/main/source/tracks/0/clips/0/bin", "value": "card" },
    ])).unwrap();
    let entry = pixel(&state, 0.5)[0];
    assert!(entry < 110, "a stop under mid grey: {entry}");
    edit(&state, json!([{ "op": "add", "path": "/bin/main/source/tracks/0/clips/0/effects", "value": [{ "type": "grade", "exposure": 1 }] }])).unwrap();
    let both = pixel(&state, 0.5)[0];
    assert!((both - 128).abs() < 5, "and the clip's stop brings it back: {both}");
}
