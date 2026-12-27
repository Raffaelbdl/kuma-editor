//! Transcriptions run one at a time, first come first served.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kuma_daemon::jobs::{self, CancelError, Job, JobState};
use kuma_daemon::{serve, AppState, Config, Libraries};
use serde_json::{json, Value};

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
    let body = body.to_string();
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    write!(s, "POST /api/transcribe HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = String::new();
    s.read_to_string(&mut answer).unwrap();
    let v: Value = serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap();
    v["job"].as_u64().unwrap()
}

fn get(addr: &str, path: &str) -> Value {
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").unwrap();
    let mut answer = String::new();
    s.read_to_string(&mut answer).unwrap();
    serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap()
}

fn wait_for(state: &AppState, id: u64, what: &str, done: impl Fn(&Job) -> bool) -> Job {
    let start = Instant::now();
    loop {
        let job = state.jobs.get(id).unwrap();
        if done(&job) {
            return job;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "job {id} never {what}: {job:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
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
async fn transcriptions_run_one_at_a_time_and_a_waiting_one_cancels() {
    if !kuma_overlay::media::ffprobe_available() {
        eprintln!("ffmpeg unavailable; skipping transcription queue test");
        return;
    }
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let media = dir.path().join("talk.wav");
    kuma_overlay::media::ffmpeg(&["-f".into(), "lavfi".into(), "-i".into(), "sine=frequency=440:duration=1".into(), media.to_string_lossy().into_owned()]).unwrap();
    let fake = dir.path().join("whisper-cli");
    std::fs::write(&fake, FAKE_WHISPER).unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::env::set_var("KUMA_WHISPER_BIN", &fake);
    std::env::set_var("KUMA_WHISPER_MODEL", &fake);
    std::env::set_var("KUMA_DAEMONS_DIR", dir.path().join("daemons"));
    let config = Config { project_file: dir.path().join("t.kuma.json"), repo_root: repo.clone(), libraries: Libraries::new(repo.join("library")), bind: "127.0.0.1:0".parse().unwrap() };
    let (state, addr) = serve(config).await.unwrap();
    let addr = addr.to_string();
    kuma_daemon::media::add(&state, &[media], Default::default(), None, "test").unwrap();
    let health = get(&addr, "/api/health");
    assert!(health["whisper_models"].is_array(), "{health}");
    assert!(!fake.with_extension("probed").exists(), "every client asks for health at startup: it runs nothing");
    let runs = fake.with_extension("log");
    let go = |lang: &str| std::fs::write(fake.with_extension(format!("go-{lang}")), "").unwrap();
    let talk = |lang: &str| {
        let id = ask(&addr, json!({ "bin": "talk", "language": lang }));
        std::thread::sleep(Duration::from_millis(100));
        id
    };

    let (release, held) = mpsc::channel::<()>();
    let s2 = state.clone();
    let render = jobs::spawn_cancellable(state.clone(), "render", Value::Null, None, move |progress, cancel| {
        jobs::in_render_lane(&s2, cancel, progress, || {
            let _ = held.recv();
            Ok(Value::Null)
        })
    });
    wait_for(&state, render, "started", |j| j.state == JobState::Running);

    let (a, b, c) = (talk("fr"), talk("ja"), talk("en"));
    assert_eq!(log(&runs, 1), ["start fr"], "the render is not waited for");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(log(&runs, 1), ["start fr"], "one whisper at a time");
    let shown = |id| state.jobs.get(id).map(|j| (j.state, j.cancellable)).unwrap();
    assert_eq!((shown(a), shown(b), shown(c)), ((JobState::Running, false), (JobState::Queued, true), (JobState::Queued, true)));

    let bad = ask(&addr, json!({ "bin": "nowhere" }));
    let refused = wait_for(&state, bad, "failed", |j| j.state.is_final());
    assert_eq!((refused.state, refused.message.as_str()), (JobState::Failed, "no bin entry `nowhere`"));

    assert!(matches!(jobs::cancel(&state, a), Err(CancelError::NotCancellable(_))), "nothing can stop a running whisper");
    jobs::cancel(&state, b).unwrap();
    assert_eq!(wait_for(&state, b, "ended", |j| j.state.is_final()).state, JobState::Cancelled);

    let d = talk("de");
    go("de");
    go("fr");
    assert_eq!(wait_for(&state, a, "ended", |j| j.state.is_final()).state, JobState::Done);
    assert_eq!(log(&runs, 3), ["start fr", "end fr", "start en"], "the cancelled one never starts");
    assert_eq!(shown(d).0, JobState::Queued);
    go("en");
    for id in [c, d] {
        assert_eq!(wait_for(&state, id, "ended", |j| j.state.is_final()).state, JobState::Done);
    }
    assert_eq!(log(&runs, 6)[3..], ["end en", "start de", "end de"]);

    assert_eq!(shown(render).0, JobState::Running);
    release.send(()).unwrap();
    wait_for(&state, render, "ended", |j| j.state == JobState::Done);
}
