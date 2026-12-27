//! Transcriptions run one at a time, first come first served, and stop when cancelled.

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kuma_daemon::jobs::{self, JobState, Lane, New};
use serde_json::{json, Value};

mod common;
use common::{ended, get, post, wait_for};

const FAKE_WHISPER: &str = r#"#!/bin/sh
while [ $# -gt 0 ]; do
  case "$1" in --help) : > "$0.probed"; exit 0 ;; -of) base=$2; shift ;; -l) lang=$2; shift ;; esac
  shift
done
printf 'start %s\n' "$lang" >> "$0.log"
n=0
while [ ! -f "$0.go-$lang" ] && [ $n -lt 1200 ]; do sleep 0.05; n=$((n+1)); done
printf 'end %s\n' "$lang" >> "$0.log"
printf '{ "transcription": [ { "offsets": { "from": 0, "to": 900 }, "text": " Hello" } ] }' > "$base.json"
"#;

fn ask(addr: &str, body: Value) -> u64 {
    post(addr, "/api/transcribe", body)["job"].as_u64().unwrap()
}

fn log(path: &Path, n: usize) -> Vec<String> {
    let start = Instant::now();
    loop {
        let lines: Vec<String> = std::fs::read_to_string(path).unwrap_or_default().lines().map(String::from).collect();
        if lines.len() >= n {
            return lines;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "whisper never got to line {n}: {lines:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn transcriptions_run_one_at_a_time_and_any_of_them_cancels() {
    if !kuma_overlay::media::ffprobe_available() {
        eprintln!("ffmpeg unavailable; skipping transcription queue test");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let media = dir.path().join("talk.wav");
    common::lavfi("sine=frequency=440:duration=1", &[], &media);
    let fake = dir.path().join("whisper-cli");
    common::script(&fake, FAKE_WHISPER);
    std::env::set_var("KUMA_WHISPER_BIN", &fake);
    std::env::set_var("KUMA_WHISPER_MODEL", &fake);
    let (state, addr) = common::daemon_new(dir.path()).await;
    kuma_daemon::media::add(&state, &[media], Default::default(), None, "test").unwrap();
    let health = get(&addr, "/api/health");
    assert!(health["whisper_models"].is_array(), "{health}");
    assert!(!fake.with_extension("probed").exists(), "every client asks for health at startup: it runs nothing");
    let runs = fake.with_extension("log");
    let go = |lang: &str| std::fs::write(fake.with_extension(format!("go-{lang}")), "").unwrap();
    let talk = |lang: &str| ask(&addr, json!({ "bin": "talk", "language": lang }));

    let (release, held) = mpsc::channel::<()>();
    let render = jobs::spawn(&state, New { kind: "render", cancellable: true, lane: Some(Lane::Renders), ..Default::default() }, move |_, _, _| {
        let _ = held.recv();
        Ok(Value::Null)
    });
    wait_for(&state, render, "started", |j| j.state == JobState::Running);

    let (a, b, c) = (talk("fr"), talk("ja"), talk("en"));
    assert_eq!(log(&runs, 1), ["start fr"], "the render is not waited for");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(log(&runs, 1), ["start fr"], "one whisper at a time");
    let shown = |id| state.jobs.get(id).map(|j| (j.state, j.cancellable)).unwrap();
    assert_eq!((shown(a), shown(b), shown(c)), ((JobState::Running, true), (JobState::Queued, true), (JobState::Queued, true)));

    let bad = ask(&addr, json!({ "bin": "nowhere" }));
    let refused = ended(&state, bad);
    assert_eq!((refused.state, refused.message.as_str()), (JobState::Failed, "no bin entry `nowhere`"));

    jobs::cancel(&state, b).unwrap();
    assert_eq!(ended(&state, b).state, JobState::Cancelled);
    let d = talk("de");
    go("de");
    jobs::cancel(&state, a).unwrap();
    assert_eq!(ended(&state, a).state, JobState::Cancelled);
    assert_eq!(log(&runs, 2), ["start fr", "start en"], "the running one is stopped, the waiting one never starts");
    assert!(state.project.read().unwrap().bin.keys().all(|id| !id.starts_with("talk-subs")), "a cancelled transcript is not in the bin");
    assert_eq!(shown(d).0, JobState::Queued);
    go("en");
    for id in [c, d] {
        assert_eq!(ended(&state, id).state, JobState::Done);
    }
    assert_eq!(log(&runs, 5)[2..], ["end en", "start de", "end de"]);

    assert_eq!(shown(render).0, JobState::Running);
    release.send(()).unwrap();
    wait_for(&state, render, "ended", |j| j.state == JobState::Done);
}
