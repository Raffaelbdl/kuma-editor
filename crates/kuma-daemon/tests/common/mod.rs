//! What the tests share: a project in a folder of its own, a daemon on it, and a client for that.
// Each test file is its own crate and uses a part of this.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kuma_daemon::jobs::Job;
use kuma_daemon::{serve, AppState, Config, Libraries};
use serde_json::Value;

pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn config(dir: &Path, library: PathBuf) -> Config {
    Config { project_file: dir.join("t.kuma.json"), repo_root: repo(), libraries: Libraries::new(library), bind: "127.0.0.1:0".parse().unwrap() }
}

/// `project` in `dir`, whose library is `dir/library`.
pub fn load(dir: &Path, project: &str) -> AppState {
    std::fs::write(dir.join("t.kuma.json"), project).unwrap();
    AppState::load(config(dir, dir.join("library"))).unwrap()
}

/// A new project in `dir`, with the library kuma ships.
pub fn load_new(dir: &Path) -> AppState {
    AppState::load(config(dir, repo().join("library"))).unwrap()
}

/// As `load`, served. Its UI and its shipped files are those of `dir/repo`.
pub async fn daemon(dir: &Path, project: &str) -> (Arc<AppState>, String) {
    std::fs::write(dir.join("t.kuma.json"), project).unwrap();
    start(Config { repo_root: dir.join("repo"), ..config(dir, dir.join("library")) }).await
}

/// As `load_new`, served.
pub async fn daemon_new(dir: &Path) -> (Arc<AppState>, String) {
    start(config(dir, repo().join("library"))).await
}

async fn start(config: Config) -> (Arc<AppState>, String) {
    std::env::set_var("KUMA_DAEMONS_DIR", config.project_root().join("daemons"));
    let (state, addr) = serve(config).await.unwrap();
    (state, addr.to_string())
}

/// One request: the status line, the headers (lowercased) and the body.
pub fn request(addr: &str, method: &str, path: &str, body: &str, extra: &str) -> (String, HashMap<String, String>, String) {
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let typed = if body.is_empty() { "" } else { "Content-Type: application/json\r\n" };
    write!(s, "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{typed}{extra}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = BufReader::new(s);
    let mut line = || {
        let mut line = String::new();
        answer.read_line(&mut line).unwrap_or_else(|e| panic!("{path}: reading the response headers: {e}"));
        line.trim_end().to_string()
    };
    let status = line();
    let headers: HashMap<_, _> = std::iter::from_fn(|| line().split_once(':').map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_ascii_lowercase()))).collect();
    let mut body = vec![0; headers.get("content-length").map_or(0, |n| n.parse().unwrap())];
    answer.read_exact(&mut body).unwrap_or_else(|e| panic!("{path}: reading the body: {e}"));
    (status, headers, String::from_utf8_lossy(&body).into_owned())
}

/// `body` null sends none; an answer that is not JSON is null.
pub fn call(addr: &str, method: &str, path: &str, body: Value) -> (String, Value) {
    let text = if body.is_null() { String::new() } else { body.to_string() };
    let (status, _, answer) = request(addr, method, path, &text, "");
    (status, serde_json::from_str(&answer).unwrap_or(Value::Null))
}

pub fn get(addr: &str, path: &str) -> Value {
    let (status, v) = call(addr, "GET", path, Value::Null);
    assert!(status.contains("200"), "{path}: {status} {v}");
    v
}

pub fn post(addr: &str, path: &str, body: Value) -> Value {
    let (status, v) = call(addr, "POST", path, body.clone());
    assert!(status.contains("200"), "{path} {body}: {status} {v}");
    v
}

pub fn revision(state: &AppState) -> u64 {
    state.project.read().unwrap().revision
}

/// Applies a JSON Patch.
pub fn edit(state: &AppState, patch: Value) -> Result<(u64, Vec<kuma_core::Issue>), kuma_core::EditError> {
    let ops: json_patch::Patch = serde_json::from_value(patch).unwrap();
    state.apply_patch(&ops, None, "test", &[])
}

pub fn wait_for(state: &AppState, id: u64, what: &str, done: impl Fn(&Job) -> bool) -> Job {
    let start = Instant::now();
    loop {
        let job = state.jobs.get(id).unwrap();
        if done(&job) {
            return job;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "job {id} never {what}: {job:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn ended(state: &AppState, id: u64) -> Job {
    wait_for(state, id, "ended", |j| j.state.is_final())
}

/// An overlay folder: a manifest and a page that draws nothing.
pub fn overlay(folder: &Path, manifest: &str) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join("overlay.json"), manifest).unwrap();
    std::fs::write(folder.join("index.html"), "<html><body data-composition-id=\"root\"></body></html>").unwrap();
}

/// An executable shell script, standing in for a tool.
pub fn script(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

/// Bakes with `text`, a script given hyperframes' arguments: `$2` the page, `$6` the frames' folder.
pub fn bake_with(state: &mut AppState, text: &str) {
    state.baker.hyperframes = state.config.project_root().join("hyperframes");
    state.baker.version = Some("stand-in".into());
    script(&state.baker.hyperframes, text);
}

/// What an ffmpeg `source` filter makes, in a file.
pub fn lavfi(source: &str, args: &[&str], out: &Path) {
    let out = out.to_string_lossy();
    let args: Vec<String> = ["-f", "lavfi", "-i", source].iter().chain(args).chain([&out.as_ref()]).map(|a| a.to_string()).collect();
    kuma_overlay::media::ffmpeg(&args).unwrap();
}
