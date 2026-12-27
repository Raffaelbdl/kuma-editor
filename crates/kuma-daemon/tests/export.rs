//! The text published beside a render, over HTTP.

use std::sync::Arc;

use kuma_daemon::AppState;
use serde_json::json;

mod common;
use common::{call, post, repo};

const PROJECT: &str = r##"{
  "version": 9, "name": "t", "master": "main",
  "fps": { "num": 30, "den": 1 }, "width": 320, "height": 240, "sample_rate": 48000,
  "bin": {
    "black": { "name": "Black", "source": { "color": "#000000" } },
    "subs": { "name": "Talk subs", "source": { "overlay": "overlays/subtitles", "vars": { "words_per_line": 2, "offset": 100, "cues": [
      { "start": 100.5, "end": 101.0, "text": "Hello" }, { "start": 101.0, "end": 101.5, "text": "and" },
      { "start": 101.5, "end": 102.0, "text": "welcome." }, { "start": 114.0, "end": 115.0, "text": "Later." }
    ] } } },
    "talk": { "name": "The talk", "source": { "tracks": [
      { "id": "v1", "kind": "video", "clips": [ { "id": "c1", "start": 0, "end": 20, "bin": "black" } ] },
      { "id": "o1", "kind": "overlay", "clips": [ { "id": "s1", "start": 0, "end": 20, "bin": "subs" } ] }
    ] } },
    "outro": { "name": "Outro", "source": { "tracks": [ { "id": "v2", "kind": "video", "clips": [ { "id": "c2", "start": 0, "end": 15, "bin": "black" } ] } ] } },
    "main": { "name": "Main", "source": { "tracks": [ { "id": "v3", "kind": "video", "clips": [
      { "id": "m1", "start": 0, "end": 12, "bin": "talk", "label": "Getting started" },
      { "id": "m2", "start": 12, "end": 24, "bin": "outro" },
      { "id": "m3", "start": 24, "end": 30, "in": 12, "bin": "talk" }
    ] } ] } }
  }
}"##;

async fn daemon() -> (Arc<AppState>, String, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let shipped = repo().join("library/blueprints/subtitles");
    let folder = dir.path().join("overlays/subtitles");
    std::fs::create_dir_all(&folder).unwrap();
    for f in ["overlay.json", "index.html"] {
        std::fs::copy(shipped.join(f), folder.join(f)).unwrap();
    }
    let (state, addr) = common::daemon(dir.path(), PROJECT).await;
    (state, addr, dir)
}

#[tokio::test(flavor = "multi_thread")]
async fn subtitles_come_out_in_master_seconds_whatever_is_open() {
    let (state, addr, dir) = daemon().await;
    // What the editor has open is session state, and must not leak into an export.
    state.open_sequence(Some("talk".into())).unwrap();

    let v = post(&addr, "/api/export/subtitles", json!({}));
    assert_eq!(v["sequence"], "main");
    assert_eq!(
        v["text"],
        "1\n00:00:00,500 --> 00:00:01,500\nHello and\n\n2\n00:00:01,500 --> 00:00:02,000\nwelcome.\n\n3\n00:00:26,000 --> 00:00:27,000\nLater.\n\n"
    );
    assert_eq!((v["cues"].as_u64(), v["entries"].clone()), (Some(3), json!(["subs"])));
    assert_eq!(v["warnings"], json!([]));

    let v = post(&addr, "/api/export/subtitles", json!({ "sequence": "talk", "words_per_line": 8 }));
    assert_eq!(v["text"], "1\n00:00:00,500 --> 00:00:02,000\nHello and welcome.\n\n2\n00:00:14,000 --> 00:00:15,000\nLater.\n\n");

    let v = post(&addr, "/api/export/subtitles", json!({ "write": true }));
    assert_eq!(v["path"], "renders/t.srt");
    assert!(v.get("text").is_none(), "{v}");
    assert!(std::fs::read_to_string(dir.path().join("renders/t.srt")).unwrap().starts_with("1\n00:00:00,500 --> "));
    let mode = |f: &str| std::fs::metadata(dir.path().join(f)).unwrap().permissions();
    std::fs::write(dir.path().join("plain.txt"), "").unwrap();
    assert_eq!(mode("renders/t.srt"), mode("plain.txt"), "readable by whoever a new file is");

    let (status, v) = call(&addr, "POST", "/api/export/subtitles", json!({ "sequence": "nope" }));
    assert!(status.contains("400"), "{status} {v}");
    let (status, v) = call(&addr, "POST", "/api/export/subtitles", json!({ "entries": ["black"] }));
    assert!(status.contains("400") && v["error"].as_str().unwrap().contains("not a subtitles entry"), "{status} {v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn chapters_are_the_masters_sequence_clips() {
    let (state, addr, dir) = daemon().await;
    state.open_sequence(Some("outro".into())).unwrap();

    let v = post(&addr, "/api/export/chapters", json!({}));
    assert_eq!(v["sequence"], "main");
    assert_eq!(v["text"], "0:00 Getting started\n0:12 Outro\n0:24 The talk\n");
    assert_eq!(v["warnings"], json!(["“The talk” (0:24) lasts 6 s; YouTube needs every chapter to last at least 10 s"]));

    let v = post(&addr, "/api/export/chapters", json!({ "output": "desc/chapters.txt" }));
    assert_eq!(v["path"], "desc/chapters.txt");
    assert_eq!(std::fs::read_to_string(dir.path().join("desc/chapters.txt")).unwrap(), "0:00 Getting started\n0:12 Outro\n0:24 The talk\n");

    let v = post(&addr, "/api/export/chapters", json!({ "sequence": "talk" }));
    assert_eq!(v["text"], "");
    assert!(v["warnings"][0].as_str().unwrap().contains("places no sequence"), "{v}");
}
