//! MCP tools. Each tool is a thin call into the daemon API; the interesting one is
//! `sample_frames`, which returns rendered frames as image content so the agent can look
//! at the actual composite.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ProgressNotificationParam, ProgressToken, ServerCapabilities, ServerInfo};
use rmcp::service::RequestContext;
use rmcp::{schemars, tool, tool_handler, tool_router, ErrorData as McpError, Peer, RoleServer, ServerHandler};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::activity;
use crate::client::{self, Client};

/// What every agent sees. Clients truncate server instructions (Claude Code at 2048
/// characters, which once cut these off mid-rule), so this is the invariants and a pointer;
/// the rest is `timeline_guide`, which a client never truncates. The guide restates these
/// rules in full, so change a rule in both.
const INSTRUCTIONS: &str = r#"kuma-editor: a hybrid video editor. **Call `timeline_guide` before your first edit** and
`overlay_guide` before writing an overlay; these instructions are only what must never be missed.

- The project is JSON (`get_project`, schema from `get_schema`). Edit with `apply_edits` (JSON Patch),
  with `base_revision` and a `note`, or `apply_plan` a whole project a script wrote. Every edit is
  validated atomically and undoable.
- Times are seconds (f64); a clip's `end` is exclusive; `fps` is rational.
- Everything placeable is a `bin` entry (media, overlays, colours, sequences). A clip is a placement:
  `bin`, `start`, `end`, `in`, `speed`, `effects`, never a source. What is shown lives on the entry.
- There is no project-level `tracks`: a timeline is a sequence entry and `master` names the one that
  renders, so a clip lives at `/bin/<sequence>/source/tracks/<i>/clips/<j>`. Track and clip ids are
  unique across the whole project. A sequence cannot contain itself and cannot be sped up.
- `sample_frames` shows you composited frames; `render` exports. Both default to the master; pass
  `sequence` for another, or `overlay` to `sample_frames` to look at one overlay entry on its own.
- Add media with `add_media`. An overlay reaches the bin through `import_overlay` or `add_blueprint`:
  writing a folder does not add it.
"#;

const TIMELINE_GUIDE: &str = include_str!("timeline_guide.md");

#[derive(Clone)]
pub struct KumaServer {
    client: Client,
    note: Option<String>,
    build: Build,
    tool_router: ToolRouter<Self>,
}

/// What an agent is told on every call once the kuma this server runs is not the one on
/// disk any more. A client lists a server's tools once, so a server that outlives a rebuild
/// keeps the old tools and the old options — which a newer daemon would have taken — and
/// an option the old schema lacks is dropped without a word.
const REBUILT: &str = "kuma was rebuilt after this MCP server started, so these tools are the old build's: an option or tool the rebuild added is missing here, and a daemon this server started is the old one too. Tell the user, and ask them to restart the kuma MCP server (in Claude Code: `/mcp`, then reconnect kuma).";

/// The executable a server runs from, as it was when the server started.
#[derive(Clone, Debug)]
struct Build {
    path: Option<std::path::PathBuf>,
    stamp: Option<(u64, std::time::SystemTime)>,
}

impl Build {
    fn of(path: Option<std::path::PathBuf>) -> Self {
        let stamp = path.as_deref().and_then(stamp);
        Build { path, stamp }
    }

    /// This process's executable. Linux names one that has been replaced `<path> (deleted)`,
    /// and the path it had is where the new build is.
    fn current() -> Self {
        let exe = std::env::current_exe().ok().map(|p| std::path::PathBuf::from(p.to_string_lossy().trim_end_matches(" (deleted)")));
        Build::of(exe)
    }

    /// Whether the file at the path is no longer the one this started from: another size or
    /// time, or gone (a build in progress).
    fn replaced(&self) -> bool {
        self.path.as_deref().is_some_and(|p| stamp(p) != self.stamp)
    }
}

fn stamp(path: &std::path::Path) -> Option<(u64, std::time::SystemTime)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// `response`, with `note` put before whatever it says.
fn noted(mut response: Result<CallToolResponse, McpError>, note: &str) -> Result<CallToolResponse, McpError> {
    match &mut response {
        Ok(CallToolResponse::Complete(r)) => r.content.insert(0, ContentBlock::text(note)),
        Err(e) => e.message = format!("{note}\n\n{}", e.message).into(),
        _ => {}
    }
    response
}

impl KumaServer {
    pub fn new(client: Client, note: Option<String>) -> Self {
        Self { client, note, build: Build::current(), tool_router: Self::tool_router() }
    }

    async fn get(&self, path: &str) -> Result<CallToolResult, McpError> {
        Ok(ok_json(&self.client.get(path).await.map_err(err)?))
    }

    async fn post(&self, path: &str, body: &Value) -> Result<CallToolResult, McpError> {
        Ok(ok_json(&self.client.post(path, body).await.map_err(err)?))
    }

    /// Start a background job, stamped as the agent's (`origin: "mcp: <tool>"`) with the
    /// call asking for it (`call`): the daemon records that call in its activity for as long
    /// as the job runs, so this call is not reported again when it answers. A transcript's
    /// edit takes the same origin.
    async fn start_job(&self, path: &str, mut body: Value, ctx: &RequestContext<RoleServer>) -> Result<u64, McpError> {
        let asking = ctx.extensions.get::<Asking>();
        body["origin"] = json!(asking.map_or_else(|| "mcp".to_string(), |a| format!("mcp: {}", a.tool)));
        if let Some(a) = asking {
            body["call"] = json!({ "tool": a.tool, "client": a.client });
        }
        let v = self.client.post(path, &body).await.map_err(err)?;
        let id = v["job"].as_u64().ok_or_else(|| err(anyhow::anyhow!("daemon did not return a job id: {v}")))?;
        if let Some(a) = asking {
            a.started.store(true, Ordering::SeqCst);
        }
        Ok(id)
    }

    /// Start a background job and wait for it (up to `timeout`).
    async fn job(&self, path: &str, body: Value, timeout: Duration, ctx: &RequestContext<RoleServer>) -> Result<CallToolResult, McpError> {
        let id = self.start_job(path, body, ctx).await?;
        let j = self.wait(id, timeout, ctx).await.map_err(err)?;
        if let Some(e) = client::failure(id, &j) {
            return Err(err(e));
        }
        Ok(ok_json(&resumable(j)))
    }

    /// Wait up to `timeout` for job `id` to be final and return it as it then is, telling
    /// the client how it is going on the way when the call asked for progress. Stops early
    /// when the client cancels the call: the job itself runs on in the daemon.
    async fn wait(&self, id: u64, timeout: Duration, ctx: &RequestContext<RoleServer>) -> anyhow::Result<Value> {
        let mut progress = ctx.meta.get_progress_token().map(Progress::new);
        let peer = ctx.peer.clone();
        let poll = self.client.poll_job(id, timeout, |j| {
            let note = progress.as_mut().and_then(|p| p.next(&j, Instant::now()));
            let peer = peer.clone();
            async move {
                if let Some(n) = note {
                    report(&peer, n).await;
                }
            }
        });
        tokio::select! {
            j = poll => j,
            _ = ctx.ct.cancelled() => anyhow::bail!("the call was cancelled; job {id} goes on in the daemon (`job_status` with id {id})"),
        }
    }

    /// Undo/redo: the daemon answers `{"revision": null}` when there is nothing to do. Asked
    /// as `mcp`, so the history says the agent took the step.
    async fn step_history(&self, path: &str) -> Result<CallToolResult, McpError> {
        let v = self.client.post(path, &json!({ "origin": "mcp" })).await.map_err(err)?;
        if v["revision"].is_null() {
            return Err(McpError::invalid_request(format!("nothing to {}", path.rsplit('/').next().unwrap_or("undo")), None));
        }
        Ok(ok_json(&v))
    }
}

/// The tool call being served, as `call_tool` leaves it in the request's extensions: what a
/// job it starts is stamped with, and whether it started one.
#[derive(Clone)]
struct Asking {
    tool: String,
    client: Option<String>,
    started: Arc<AtomicBool>,
}

/// What a waiting tool tells a client about a job, when the call carried a progress token:
/// it names the job (the status of a call a client moved to the background), and a
/// `HEARTBEAT` keeps a client from abandoning a call that has gone quiet.
struct Progress {
    token: ProgressToken,
    /// What was last sent: the progress value, and the message.
    sent: Option<(f64, String)>,
    at: Instant,
}

const HEARTBEAT: Duration = Duration::from_secs(20);

impl Progress {
    fn new(token: ProgressToken) -> Self {
        Progress { token, sent: None, at: Instant::now() }
    }

    /// The notification to send for job `j` polled at `now`, if one is due: the first poll,
    /// a change, or a heartbeat. Progress is the job's percent of 100, but MCP has it rise
    /// with every notification, and a job's percent can fall back when it moves on to its
    /// next stage (a sample bakes, then renders): such a notification, or a heartbeat,
    /// nudges the value up by a hair instead.
    fn next(&mut self, j: &Value, now: Instant) -> Option<ProgressNotificationParam> {
        let percent = j["percent"].as_f64().unwrap_or(0.0);
        let message = format!("job {} ({}), {}: {}", j["id"], j["kind"].as_str().unwrap_or("job"), j["state"].as_str().unwrap_or("?"), j["message"].as_str().unwrap_or(""));
        let value = match &self.sent {
            None => percent,
            Some((last, _)) if percent > *last => percent,
            Some((last, said)) if *said != message || now.duration_since(self.at) >= HEARTBEAT => last + 0.001,
            Some(_) => return None,
        };
        self.sent = Some((value, message.clone()));
        self.at = now;
        Some(ProgressNotificationParam::new(self.token.clone(), value).with_total(100.0).with_message(message))
    }
}

/// Best effort: a client that has gone away does not stop the wait, its cancel does.
async fn report(peer: &Peer<RoleServer>, n: ProgressNotificationParam) {
    if let Err(e) = peer.notify_progress(n).await {
        tracing::debug!("progress notification not sent: {e}");
    }
}

/// Every job without its result, which for a sample or a measurement is most of it; with
/// who asked for it (`asked_by`: author, origin, and the tool call when the agent did).
fn job_summaries(all: &[Value]) -> Value {
    let summary = |j: &Value| json!({ "id": j["id"], "kind": j["kind"], "state": j["state"], "percent": j["percent"], "message": j["message"], "params": j["params"], "asked_by": j["asked_by"] });
    Value::Array(all.iter().map(summary).collect())
}

/// A job as a tool returns it, with how to keep waiting when it has not finished.
fn resumable(mut j: Value) -> Value {
    if let (false, Some(id)) = (client::is_final(&j), j["id"].as_u64()) {
        j["next"] = json!(format!("still {}: call job_status with id {id} and wait_seconds (up to about 100) to keep waiting; for a long one (a render, a transcription) run `kuma wait {id}` as a background shell command instead, which ends when the job does; or cancel_job", j["state"].as_str().unwrap_or("running")));
    }
    j
}

/// Each blueprint in brief: its manifest without what makes a library tens of thousands of
/// tokens (each var's default, range and description, leaving its type), with the name of
/// the library it comes from (`libraries`, as `/api/libraries` lists them) and its `create`.
fn blueprint_summaries(all: &[Value], libraries: &[Value]) -> Value {
    let library = |path: &Value| libraries.iter().find(|l| l["path"] == *path).map_or(Value::Null, |l| l["name"].clone());
    let summary = |b: &Value| {
        let m = &b["manifest"];
        let vars: serde_json::Map<String, Value> = m["vars"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v["type"].clone())).collect();
        let mut out = json!({ "id": b["id"], "name": m["name"], "library": library(&b["library"]), "description": m["description"], "tags": m["tags"], "vars": vars });
        if m["static"] == true {
            out["static"] = json!(true);
        }
        if let Some(label) = m["create"].as_str() {
            out["create"] = json!(label);
        }
        out
    };
    Value::Array(all.iter().map(summary).collect())
}

fn ok_json(v: &Value) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(serde_json::to_string_pretty(v).unwrap_or_default())])
}

fn err(e: anyhow::Error) -> McpError {
    McpError::internal_error(format!("{e:#}"), None)
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ApplyEdits {
    /// RFC 6902 JSON Patch operations against the project document.
    #[serde(default)]
    pub patch: Option<Vec<Value>>,
    /// Or a file inside the project holding the operations (a JSON array), e.g.
    /// `patches/diff.json`: the daemon reads it, so a large patch is applied exactly as a
    /// script wrote it, in one call. One of `patch` or `patch_path`.
    #[serde(default)]
    pub patch_path: Option<String>,
    /// The `revision` of the project you read. Rejected (409) if someone edited since.
    #[serde(default)]
    pub base_revision: Option<u64>,
    /// Short human-readable label for the undo history, e.g. "add callout at 12s".
    #[serde(default)]
    pub note: Option<String>,
    /// Ids of the markers (from `list_markers`) this edit answers — a person's comments,
    /// `waiting` there — e.g. `["master@8.600"]`.
    #[serde(default)]
    pub answers: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ApplyPlan {
    /// The plan: the whole project document your script wrote, in a file inside the
    /// project, e.g. `build/plan.json`.
    pub path: String,
    /// Leave bin entries the plan does not have, rather than remove them.
    #[serde(default)]
    pub keep: Option<bool>,
    /// Make the project exactly the plan: ignore the plan last applied from this path, so
    /// what the person changed in the editor since goes back too. Rarely what you want.
    #[serde(default)]
    pub exact: Option<bool>,
    /// Say what would change, with the patch, and change nothing.
    #[serde(default)]
    pub dry_run: Option<bool>,
    /// Short human-readable label for the undo history, e.g. "chapter 3 b-roll".
    #[serde(default)]
    pub note: Option<String>,
    /// Ids of the markers (from `list_markers`) this edit answers, as `apply_edits` takes them.
    #[serde(default)]
    pub answers: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct NewOverlay {
    /// Folder name under `overlays/`: `[A-Za-z_][A-Za-z0-9_-]*`.
    pub id: String,
    /// Display name; defaults to the id.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct OverlayPath {
    /// The overlay folder or its `overlay.json`, e.g. `overlays/title`.
    pub path: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ImportOverlay {
    /// The overlay folder or its `overlay.json`, e.g. `overlays/title`.
    pub path: String,
    /// Bin id; minted from the folder name when omitted.
    #[serde(default)]
    pub id: Option<String>,
    /// Display name; the manifest's `name` when omitted.
    #[serde(default)]
    pub name: Option<String>,
    /// Var overrides, checked against the manifest.
    #[serde(default)]
    pub vars: Option<serde_json::Map<String, Value>>,
    #[serde(default)]
    pub base_revision: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ListBlueprints {
    /// A blueprint id: return its whole manifest rather than every blueprint's summary.
    #[serde(default)]
    pub id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct LibraryArg {
    /// The library's folder: absolute, or relative to the project. To remove, also the name
    /// the project gives it (as `get_project` lists it in `libraries`).
    pub path: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ApplyDesignSystem {
    /// A design system id, as `list_libraries` lists them.
    pub id: String,
    /// Replace the design system the project already carries.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct AddBlueprint {
    /// Blueprint id, from `list_blueprints`.
    pub blueprint: String,
    /// Folder name for the copy under `overlays/` ([A-Za-z_][A-Za-z0-9_-]*), so it says
    /// what it holds (`kanji-title`, not `title-2`). The blueprint's id when omitted; a
    /// taken name gets a numeric suffix either way.
    #[serde(default)]
    pub folder: Option<String>,
    /// Bin id; minted from the folder name when omitted.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// Var overrides, checked against the manifest.
    #[serde(default)]
    pub vars: Option<serde_json::Map<String, Value>>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct BinArg {
    /// Bin id of an overlay entry.
    pub bin: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SaveBlueprint {
    /// The overlay bin entry to save; its vars become the blueprint's defaults.
    pub bin: String,
    /// The blueprint's id (its folder name in the library).
    pub id: String,
    /// Replace an existing blueprint of that id; only when the user said so.
    #[serde(default)]
    pub force: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SampleFrames {
    /// Start time, seconds.
    #[serde(default)]
    pub t0: f64,
    /// End time, seconds. Defaults to t0 (single frame).
    #[serde(default)]
    pub t1: Option<f64>,
    /// Number of evenly spaced frames in [t0, t1], 1..32. Default 1 for a single time and
    /// 5 across a range.
    #[serde(default)]
    pub count: Option<usize>,
    /// Frames at exactly these times (seconds, up to 32) instead of `t0`/`t1`/`count`:
    /// every cut and a moment either side, the key beat of each scene.
    #[serde(default)]
    pub times: Option<Vec<f64>>,
    /// Return the frames as one contact sheet, left to right then down, each captioned with
    /// its time, instead of one image per frame. Frames on it are 480 px wide unless `width` says.
    #[serde(default)]
    pub tile: Option<bool>,
    /// Columns of the sheet; about square when omitted.
    #[serde(default)]
    pub columns: Option<u32>,
    /// Crop rectangle in composition pixels `{x, y, w, h}`.
    #[serde(default)]
    pub rect: Option<Rect>,
    /// Output width in pixels (aspect kept). Default 960 for one full frame and 480 each
    /// for several, the size a sheet's frames are; a `rect` crop keeps its own pixels.
    #[serde(default)]
    pub width: Option<u32>,
    /// Include baked overlays (default true). Set false for a faster footage-only look.
    #[serde(default)]
    pub overlays: Option<bool>,
    /// Bin id of the sequence to sample. The project's `master` when omitted.
    #[serde(default)]
    pub sequence: Option<String>,
    /// Compare with another version of the document, to see what an edit did: each moment
    /// comes back as a pair, before then after (with `tile`, one row each). `{"revision": N}`
    /// is the document at revision N — before an edit, its revision less one; `{"without":
    /// {"kinds"?: ["grade", "color"], "clips"?: ["c1"]}}` is the document now with those
    /// effects taken out (every picture effect, on every clip, when a list is omitted); with
    /// one clip, `"effects": [i]` takes out the effects at those indexes instead — one masked
    /// window among several.
    #[serde(default)]
    pub before: Option<Value>,
    /// Bin id of an overlay **entry** to sample on its own, with no placement; `t0`/`t1`
    /// are then seconds into the overlay. Not with `sequence`.
    #[serde(default)]
    pub overlay: Option<String>,
    /// Several overlay entries instead of one, at the same times: variants of a design side
    /// by side, in one call: one sheet with a row per entry (`tile` defaults to true here).
    /// At most 32 frames in all (entries × times).
    #[serde(default)]
    pub entries: Option<Vec<String>>,
    /// With `overlay`: how long to run it for (the manifest's `duration_default` by default).
    #[serde(default)]
    pub duration: Option<f64>,
    /// With `overlay`: the colour behind it (`#102030`, black by default), or `transparent`
    /// for straight alpha.
    #[serde(default)]
    pub backdrop: Option<String>,
    /// With `overlay`: `[width, height]` to render it into instead of the project's frame,
    /// to check the other orientation without editing the project.
    #[serde(default)]
    pub frame: Option<(u32, u32)>,
    /// How long to wait for the frames, seconds (default 90). A sample that is still
    /// baking the overlays it shows then returns its job id and progress instead.
    #[serde(default)]
    pub wait_seconds: Option<u64>,
    /// The job id of an earlier sample that was still baking: wait for it again and return
    /// its frames. Every other field is ignored.
    #[serde(default)]
    pub job: Option<u64>,
}


#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct PruneCache {
    /// Delete every bake and sampled frame, not only unused ones. Only when the user asks.
    #[serde(default)]
    pub all: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Render {
    /// Export preset id (see `list_export_presets`). Default `youtube-1080p`.
    #[serde(default)]
    pub preset: Option<String>,
    /// Output path, relative to the project directory. Defaults to `renders/<name>-<preset>.<ext>`.
    #[serde(default)]
    pub output: Option<String>,
    /// Optional `[start, end]` seconds to render only part of the timeline.
    #[serde(default)]
    pub range: Option<(f64, f64)>,
    /// Bin id of the sequence to render. The project's `master` when omitted.
    #[serde(default)]
    pub sequence: Option<String>,
    /// Frames rendered at once (1–64); the machine's default when omitted. The file is the
    /// same however many; fewer leaves the machine responsive.
    #[serde(default)]
    pub threads: Option<usize>,
    /// Rate factor within the preset's `quality` (see `list_export_presets`): lower is better and
    /// larger. The preset's own when omitted.
    #[serde(default)]
    pub quality: Option<u32>,
    /// One of the preset's `speed.options`: faster is larger at the same quality. The
    /// preset's own when omitted.
    #[serde(default)]
    pub speed: Option<String>,
    /// Seconds to wait for completion before returning the job id (default 900).
    #[serde(default)]
    pub wait_seconds: Option<u64>,
}

impl Render {
    /// The `POST /api/render` body: what was given, the rest left to the daemon.
    fn body(&self) -> Value {
        json!({
            "preset": self.preset.clone().unwrap_or_else(|| "youtube-1080p".into()),
            "output": self.output, "range": self.range, "sequence": self.sequence,
            "threads": self.threads, "quality": self.quality, "speed": self.speed,
        })
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ExportSubtitles {
    /// Bin id of the sequence whose seconds the SRT is in. The project's `master` when omitted.
    #[serde(default)]
    pub sequence: Option<String>,
    /// Only these subtitles entries (bin ids). Every one the sequence shows when omitted.
    #[serde(default)]
    pub entries: Option<Vec<String>>,
    /// Words (cues) per caption instead of each entry's own `words_per_line`: captions for
    /// an upload are usually longer than the lines drawn on the picture (8 to 12 reads well).
    #[serde(default)]
    pub words_per_line: Option<u32>,
    /// Write the file here, relative to the project. Without it (and without `write`) the
    /// SRT comes back as text.
    #[serde(default)]
    pub output: Option<String>,
    /// Write the file at `output`, or at `renders/<name>.srt` beside the renders.
    #[serde(default)]
    pub write: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ExportChapters {
    /// Bin id of the sequence whose chapters to list. The project's `master` when omitted.
    #[serde(default)]
    pub sequence: Option<String>,
    /// Write the file here, relative to the project. Without it (and without `write`) the
    /// timestamps come back as text.
    #[serde(default)]
    pub output: Option<String>,
    /// Write the file at `output`, or at `renders/<name>-chapters.txt`.
    #[serde(default)]
    pub write: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct MeasureAudio {
    /// Bin id of the sequence to measure. The project's `master` when omitted.
    #[serde(default)]
    pub sequence: Option<String>,
    /// Optional `[start, end]` seconds to measure only part of it.
    #[serde(default)]
    pub range: Option<(f64, f64)>,
    /// Parts to measure one by one, `{start, end, label}` in seconds. By default, every
    /// clip of the sequence that places another sequence (its chapters).
    #[serde(default)]
    pub sections: Option<Vec<Value>>,
    /// Track ids to silence for this measurement only (the project is not edited).
    #[serde(default)]
    pub mute: Option<Vec<String>>,
    /// Track ids to hear alone, for this measurement only. A track inside a nested sequence
    /// is heard through the clips that place it; every other track, and every other clip on
    /// a track on the way, is silenced. Tracks or clips the project mutes stay muted.
    #[serde(default)]
    pub solo: Option<Vec<String>>,
    /// Seconds to wait before returning the job id instead (default 600).
    #[serde(default)]
    pub wait_seconds: Option<u64>,
}

/// The most sheets of frames a review returns as images rather than as paths.
const REVIEW_SHEETS: usize = 3;
/// The longest review report returned whole, in bytes: a long video's table of shots is read
/// from its file, by whoever judges it.
const REVIEW_REPORT: usize = 16_000;

/// A review's report as its tool returns it: whole, or without the table of shots.
fn report_shown(report: String) -> String {
    match report.find("\n## Shot by shot") {
        Some(at) if report.len() > REVIEW_REPORT => format!("{}\n(Every shot, with what is said and written over it, is in the file at `report`.)\n", &report[..at]),
        _ => report,
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ReviewCut {
    /// Bin id of the sequence to review. The project's `master` when omitted.
    #[serde(default)]
    pub sequence: Option<String>,
    /// Only `[start, end]` seconds of it: `[0, 30]` for the opening.
    #[serde(default)]
    pub range: Option<(f64, f64)>,
    /// A render of the cut as it is now (of `range` alone, when given) to watch instead of
    /// rendering one, relative to the project or absolute.
    #[serde(default)]
    pub video: Option<String>,
    /// Seconds to wait before returning the job id instead (default 600).
    #[serde(default)]
    pub wait_seconds: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct MeasureColor {
    /// Bin id of the sequence to measure. The master when omitted; with `match`, the
    /// clip's own sequence.
    #[serde(default)]
    pub sequence: Option<String>,
    /// Moments to measure, seconds in that sequence (up to 32), pooled into `stats`.
    /// Default: `t0`.
    #[serde(default)]
    pub times: Option<Vec<f64>>,
    #[serde(default)]
    pub t0: f64,
    /// The region in composition pixels `{x, y, w, h}`: a face, a white wall, the sky.
    /// The whole frame when omitted.
    #[serde(default)]
    pub region: Option<Rect>,
    /// Measure with the overlays in the picture. Off by default.
    #[serde(default)]
    pub overlays: Option<bool>,
    /// Solve a grade: `{clip, reference}`, where `reference` is `{"neutral": true}` (the
    /// region is white or grey in life), `{"color": "#rrggbb"}`, or `{"t", "region"?,
    /// "sequence"?}` (another moment of the video, as it shows now; the region defaults to
    /// this one and the sequence to the clip's).
    #[serde(default, rename = "match")]
    pub matching: Option<Value>,
    /// Also measure the same frames of another version, as `sample_frames` takes it:
    /// `{"revision": N}` or `{"without": {"kinds"?, "clips"?}}`. Answers `before` beside the
    /// measurement, so what an edit did to a region is numbers too.
    #[serde(default)]
    pub before: Option<Value>,
    /// Seconds to wait before returning the job id instead (default 600).
    #[serde(default)]
    pub wait_seconds: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct MeasureMedia {
    /// Bin id of a media entry (audio or video) to measure.
    #[serde(default)]
    pub bin: Option<String>,
    /// Or a file in the project (relative to it). One of the two.
    #[serde(default)]
    pub path: Option<String>,
    /// Optional `[start, end]` source seconds to measure only that stretch.
    #[serde(default)]
    pub range: Option<(f64, f64)>,
    /// Loudness over time: `short_term` (3 s windows, default), `momentary` (400 ms) or `none`.
    #[serde(default)]
    pub curve: Option<String>,
    /// Seconds between curve values (a multiple of 0.1). Default: 0.1, 0.2, 0.5, 1, 2, 5,
    /// 10… whichever keeps the curve to about 120 values; at most 1200 values.
    #[serde(default)]
    pub step: Option<f64>,
    /// Quiet means every sample under this many dBFS. Default -35 (speech pauses); lower
    /// it (-50, -60) to find only near-silence, e.g. before a sound effect's onset.
    #[serde(default)]
    pub silence_db: Option<f64>,
    /// …for at least this many seconds. Default 0.15 (a pause between sentences); 1 or
    /// more to find the gaps between takes.
    #[serde(default)]
    pub silence_min: Option<f64>,
    /// Seconds to wait before returning the job id instead (default 600).
    #[serde(default)]
    pub wait_seconds: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct SyncAudioPair {
    /// The camera clip: a placed video whose own sound heard the scene. At speed 1.
    pub clip: String,
    /// Bin id of the better recording of the same scene (the mic): an audio or video file.
    pub audio: String,
    /// Audio track id for the mic's clip, on the camera clip's sequence. Default: the first
    /// audio track with room over that stretch, else a new one.
    #[serde(default)]
    pub track: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SyncAudio {
    /// Each camera clip and the mic recording to line up with it; several are one edit.
    pub pairs: Vec<SyncAudioPair>,
    /// Only measure the offsets; change nothing.
    #[serde(default)]
    pub dry_run: Option<bool>,
    /// Seconds to wait before returning the job id instead (default 600).
    #[serde(default)]
    pub wait_seconds: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct NormalizeAudio {
    /// Bin id of the media entry whose `volume` is set.
    pub bin: String,
    /// Integrated loudness to bring it to, LUFS (-50..-5): a voice is usually -16 to -23.
    pub target: f64,
    /// Seconds to wait before returning the job id instead (default 600).
    #[serde(default)]
    pub wait_seconds: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct AddMedia {
    /// A media file, or a folder of them, relative to the project directory (or absolute).
    #[serde(default)]
    pub path: Option<String>,
    /// Several files and folders, added with `path` in one edit.
    #[serde(default)]
    pub paths: Option<Vec<String>>,
    /// Also add what a folder's subfolders hold. Off by default.
    #[serde(default)]
    pub recursive: Option<bool>,
    /// Bin id, only when adding exactly one file; otherwise each id is minted from its file name.
    #[serde(default)]
    pub id: Option<String>,
    /// Bin id of the entry (usually a folder) to list every new entry under.
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub base_revision: Option<u64>,
    /// Probe the named files (`path`, `paths`) and say what each is — kind, duration, size,
    /// fps, audio — adding nothing: to decide what to add, or where a clip can read to.
    #[serde(default)]
    pub dry_run: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ReprobeMedia {
    /// Bin ids of the media entries to probe again. Left out: every media file entry.
    #[serde(default)]
    pub bins: Option<Vec<String>>,
    #[serde(default)]
    pub base_revision: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Transcribe {
    /// Bin id of the media entry (video or audio) to transcribe: the result is added to the bin, unplaced.
    #[serde(default)]
    pub bin: Option<String>,
    /// Or a clip id: transcribe what it plays and place the subtitles over it, aligned. One of the two.
    #[serde(default)]
    pub clip: Option<String>,
    /// Bin id for the subtitles entry (several pieces are `<id>-1`, `<id>-2`…). Defaults to `<bin>-subs`.
    #[serde(default)]
    pub id: Option<String>,
    /// Overwrite the transcript of an entry that already exists (keeping its styling and
    /// its placement) instead of failing. Re-running otherwise refuses.
    #[serde(default)]
    pub replace: Option<bool>,
    /// ISO 639-1 language code, or `auto` (default).
    #[serde(default)]
    pub language: Option<String>,
    /// Longest cue in characters. Default 1: one cue per word, which the `subtitles` overlay groups into lines itself; 0 keeps whisper's own sentences.
    #[serde(default)]
    pub max_chars: Option<u32>,
    /// Model: a file in the models folder or its size (`large-v3`, `medium`, `small`); `health` lists `whisper_models`. The default model when omitted; a larger one is much better outside English.
    #[serde(default)]
    pub model: Option<String>,
    /// Seconds of transcript per entry, cut at pauses (default 60; 0 for one entry). Several pieces are `<id>-1`, `<id>-2`…; refused with `replace`, which defaults it to 0.
    #[serde(default)]
    pub split: Option<f64>,
    /// Move cue edges onto the pauses in the sound (default true): whisper's word cues are contiguous, so without it a pause is part of a word.
    #[serde(default)]
    pub snap: Option<bool>,
    /// A pause, for snapping, is every sample under this many dBFS (default -35)…
    #[serde(default)]
    pub silence_db: Option<f64>,
    /// …for at least this many seconds (default 0.15).
    #[serde(default)]
    pub silence_min: Option<f64>,
    /// Seconds to wait for the model before returning the job id (default 600).
    #[serde(default)]
    pub wait_seconds: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct AddFont {
    /// A `.ttf`, `.otf`, `.woff` or `.woff2` file, or a `.ttc`/`.otc` collection, relative to the project or absolute.
    pub path: String,
    /// Into the user's library for every project, instead of this project's `fonts/`.
    /// Only when the user asks: the library is theirs.
    #[serde(default)]
    pub shared: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct JobArg {
    pub id: u64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct JobStatus {
    /// The job's id. Every job the daemon remembers, briefly, when omitted.
    #[serde(default)]
    pub id: Option<u64>,
    /// Wait up to this many seconds for the job to finish, then return it either way
    /// (default 0: return it as it is now). Waiting in calls of about 100 s keeps each one
    /// short of a client moving it to the background.
    #[serde(default)]
    pub wait_seconds: Option<u64>,
}

#[tool_router]
impl KumaServer {
    #[tool(description = "Read the whole project document (bin, tracks, clips, effects) including its current revision.")]
    async fn get_project(&self) -> Result<CallToolResult, McpError> {
        self.get("/api/project").await
    }

    #[tool(description = "JSON Schema for project files (`project`) and overlay manifests, `overlay.json` (`overlay`). Validate your edits against it.")]
    async fn get_schema(&self) -> Result<CallToolResult, McpError> {
        self.get("/api/schema").await
    }

    #[tool(description = "Apply a JSON Patch to the project: `patch` inline, or `patch_path`, a file in the project holding it (for a patch a script wrote, of any size). Atomic: rejected entirely if the result is invalid or the base_revision is stale. Returns the new revision, the number of operations applied and any warnings.")]
    async fn apply_edits(&self, Parameters(p): Parameters<ApplyEdits>) -> Result<CallToolResult, McpError> {
        let origin = format!("mcp: {}", p.note.unwrap_or_else(|| "edit".into()));
        let body = json!({ "patch": p.patch, "patch_path": p.patch_path, "base_revision": p.base_revision, "origin": origin, "answers": p.answers.unwrap_or_default() });
        self.post("/api/project/patch", &body).await
    }

    #[tool(description = "Make the project the document your script wrote (`path`, a file in the project), as one undoable edit: kuma diffs it against the live project, validates and applies it — no `kuma diff`, patch file or base_revision to carry. Three-way against the plan last applied from that path (kuma keeps it), so what the person changed in the editor since stays; where both of you changed one value theirs stays and `kept` lists it. Returns `revision`, `ops`, `applied`, `kept`, `removed` (bin entries the plan lacks; `keep` leaves them) and `warnings`. Refused whole, with the validator's issues, if the result is invalid. `dry_run` returns the patch and changes nothing.")]
    async fn apply_plan(&self, Parameters(p): Parameters<ApplyPlan>) -> Result<CallToolResult, McpError> {
        let origin = format!("mcp: {}", p.note.unwrap_or_else(|| format!("apply {}", p.path)));
        let body = json!({ "path": p.path, "keep": p.keep.unwrap_or(false), "exact": p.exact.unwrap_or(false), "dry_run": p.dry_run.unwrap_or(false), "origin": origin, "answers": p.answers.unwrap_or_default() });
        self.post("/api/project/plan", &body).await
    }

    #[tool(description = "The markers of every sequence (the master's first), each with an id (`<sequence>@<t>`), its sequence, number, time, label, who left it (`origin`, `author`: `user`, `agent` or `other`) and whether a revision answered it (`done`, `done_by`). The ones a person left with a comment are requests for you: `waiting` until answered — answer them by passing their ids in `apply_edits`' `answers`. Markers with `author: \"agent\"` are yours (notes, TODOs, zone edges — two markers for a zone; the daemon marks the ones your edits add): never answer your own.")]
    async fn list_markers(&self) -> Result<CallToolResult, McpError> {
        self.get("/api/markers").await
    }

    #[tool(description = "Undo the last edit (yours or the user's). Returns the new revision; fails when there is nothing to undo.")]
    async fn undo(&self) -> Result<CallToolResult, McpError> {
        self.step_history("/api/project/undo").await
    }

    #[tool(description = "Redo the last undone edit. Returns the new revision; fails when there is nothing to redo.")]
    async fn redo(&self) -> Result<CallToolResult, McpError> {
        self.step_history("/api/project/redo").await
    }

    #[tool(description = "Validate the project and list issues (errors and warnings) with JSON pointers.")]
    async fn validate_project(&self) -> Result<CallToolResult, McpError> {
        self.get("/api/project/validate").await
    }

    #[tool(description = "Rescan the libraries and list their blueprints (reusable overlays): id, name, the `library` it comes from, description, tags, each var's type, and `create` — the label it offers under New — when it has one. With `id`, that blueprint's whole manifest: every var's default, range, options and description. Failed manifests are listed by `health`.")]
    async fn list_blueprints(&self, Parameters(p): Parameters<ListBlueprints>) -> Result<CallToolResult, McpError> {
        let scan = self.client.post("/api/libraries/rescan", &json!({})).await.map_err(err)?;
        let all = scan["blueprints"].as_array().map(Vec::as_slice).unwrap_or_default();
        let Some(id) = p.id else {
            return Ok(ok_json(&blueprint_summaries(all, scan["libraries"].as_array().map(Vec::as_slice).unwrap_or_default())));
        };
        match all.iter().find(|b| b["id"] == id.as_str()) {
            Some(b) => Ok(ok_json(b)),
            None => Err(McpError::invalid_params(format!("no blueprint `{id}` in the library; `list_blueprints` without an id names them"), None)),
        }
    }

    #[tool(description = "Copy a blueprint into the project's `overlays/` and add it to the bin. Returns the bin id; the copy is the project's to edit.")]
    async fn add_blueprint(&self, Parameters(p): Parameters<AddBlueprint>) -> Result<CallToolResult, McpError> {
        let copied = self.client.post(&format!("/api/blueprints/{}/copy", p.blueprint), &json!({ "folder": p.folder })).await.map_err(err)?;
        let body = json!({ "path": copied["overlay"], "id": p.id, "name": p.name, "vars": p.vars.unwrap_or_default(), "origin": format!("mcp: add {}", p.blueprint) });
        self.post("/api/overlays/import", &body).await
    }

    #[tool(description = "The asset libraries this project reads, lowest precedence first: the user's own (`user`, every project's), the starter set standing in for it, the ones this project names (`project`, from its `libraries`), and KUMA_LIBRARY's. Each with what it holds — blueprints, effect presets, design systems, font families — and `docs`: the files it carries about itself (README.md, CLAUDE.md…), to read before using it. Also `design_systems`, the ones they offer (id, title, library, the `DESIGN.md` to read), and `design_system`, the one this project carries in its `design-system/`, if any.")]
    async fn list_libraries(&self) -> Result<CallToolResult, McpError> {
        let out = self.client.get("/api/libraries?detail=true").await.map_err(err)?;
        let systems = self.client.get("/api/design-systems").await.map_err(err)?;
        Ok(ok_json(&json!({ "libraries": out["libraries"], "design_systems": systems["design_systems"], "design_system": systems["project"] })))
    }

    #[tool(description = "Use a library in this project — a folder holding any of `blueprints/`, `presets/`, `fonts/`, `design-systems/` (its `blueprints/` folder names it too) — as one edit; nothing is copied and no other project sees it. Returns the `library` with its `contents`, among them the `docs` to read next, and the `revision` (null when the project already used it). When the user names a library for a video, call this first.")]
    async fn add_library(&self, Parameters(p): Parameters<LibraryArg>) -> Result<CallToolResult, McpError> {
        self.post("/api/libraries", &json!({ "path": p.path, "origin": "mcp: add library" })).await
    }

    #[tool(description = "Stop using one of this project's libraries, as one edit. Its folder is left as it is, and so are the overlays already copied from it — though one reading its `_vendor/` helpers or fonts needs it, which `check_overlay` and `validate_project` then report. The user's own library and KUMA_LIBRARY's are not a project's to remove.")]
    async fn remove_library(&self, Parameters(p): Parameters<LibraryArg>) -> Result<CallToolResult, McpError> {
        let out = self.client.post("/api/libraries/remove", &json!({ "path": p.path, "origin": "mcp: remove library" })).await.map_err(err)?;
        Ok(ok_json(&json!({ "revision": out["revision"] })))
    }

    #[tool(description = "Copy a design system into the project's `design-system/`, where you read it from: `DESIGN.md` says how the videos look and move, `tokens.css` holds the `:root` block overlays copy. Nothing applies it for you — it is a document, and following it is your edits to overlays and vars. Refused over the one the project carries unless `force`. Not an edit of the document.")]
    async fn apply_design_system(&self, Parameters(p): Parameters<ApplyDesignSystem>) -> Result<CallToolResult, McpError> {
        self.post(&format!("/api/design-systems/{}", p.id), &json!({ "force": p.force })).await
    }

    #[tool(description = "The effect presets this project can use, from its libraries and its own `presets/`, with typed `params` and the `effects` each expands to. A preset is not applied by name: write its `effects` onto a clip with `apply_edits`, working out each `\"$…\"` value; how, in `timeline_guide`.")]
    async fn list_effect_presets(&self) -> Result<CallToolResult, McpError> {
        self.get("/api/presets/effects").await
    }

    #[tool(description = "List the font families a `font` var can name, each with where it comes from (`project` fonts/ or the `library`), the writing systems it can set (`scripts`: latin, han, kana, hangul, …) and its faces (weight range, italic). A family not listed renders in the overlay's fallback stack, and so does text in a script the family lacks: that fallback is whatever the baking machine has, so pick (or add) a family that covers the text.")]
    async fn list_fonts(&self) -> Result<CallToolResult, McpError> {
        self.get("/api/fonts").await
    }

    #[tool(description = "Copy a font file (.ttf/.otf) into the project's `fonts/` (or, with `shared`, the user's library) so `font` vars can name it. A collection (.ttc/.otc, how most CJK fonts ship) is split into one file per face; a web font (.woff/.woff2) is unwrapped and kept as the .ttf/.otf it holds. Returns the family it reads as, and every face with its family and scripts. Not an edit: nothing to undo. Add a family's weights and italics as separate calls.")]
    async fn add_font(&self, Parameters(p): Parameters<AddFont>) -> Result<CallToolResult, McpError> {
        self.post("/api/fonts", &json!({ "path": p.path, "shared": p.shared })).await
    }

    #[tool(description = "How the timeline works: the bin and placements, effects and keyframes, nested sequences, sampling, overlays, subtitles, portrait. Read it before your first edit.")]
    async fn timeline_guide(&self) -> Result<CallToolResult, McpError> {
        Ok(CallToolResult::success(vec![ContentBlock::text(TIMELINE_GUIDE)]))
    }

    #[tool(description = "The overlay authoring contract (root attributes, kuma.js helper, vars, seekable animation rules, manifest format). Read it before writing an overlay.")]
    async fn overlay_guide(&self) -> Result<CallToolResult, McpError> {
        Ok(CallToolResult::success(vec![ContentBlock::text(include_str!("../../../library/blueprints/CLAUDE.md"))]))
    }

    #[tool(description = "List export presets (YouTube 1080p/4K, YouTube on the NVIDIA GPU, draft, VP9, ProRes); a 9:16 project renders vertical with any. Each has `quality` {min, max, default} and `speed` {options fastest first, default} that `render` may override (null where the codec has none), and `unavailable`: why this machine cannot use it, else null.")]
    async fn list_export_presets(&self) -> Result<CallToolResult, McpError> {
        self.get("/api/presets").await
    }

    #[tool(description = "Probe media and add it to the bin as one undoable edit: a file (`path`), a list (`paths`) or a folder (its media files; `recursive` for subfolders). What is skipped is said, and a file already in the bin is skipped, so adding a folder again adds what is new. Returns `ids` to reference from clips. `dry_run` probes the files and adds nothing. More in `timeline_guide`.")]
    async fn add_media(&self, Parameters(p): Parameters<AddMedia>) -> Result<CallToolResult, McpError> {
        if p.dry_run.unwrap_or(false) {
            let mut probed = Vec::new();
            for path in p.path.iter().chain(p.paths.iter().flatten()) {
                let mut one = self.client.get_query("/api/media/probe", &[("path", path)]).await.map_err(|e| err(anyhow::anyhow!("`{path}`: {e:#} (a dry run probes files, not folders)")))?;
                one["path"] = json!(path);
                probed.push(one);
            }
            return Ok(ok_json(&json!({ "probed": probed })));
        }
        let body = json!({ "path": p.path, "paths": p.paths.unwrap_or_default(), "recursive": p.recursive.unwrap_or(false), "id": p.id, "parent": p.parent, "base_revision": p.base_revision, "origin": "mcp: add media" });
        self.post("/api/bin", &body).await
    }

    #[tool(description = "Read media entries' files again (`bins`, or every one) after a file was replaced on disk, and write what changed (`meta`, `kind`) as one undoable edit; nothing changed, nothing written. More in `timeline_guide`.")]
    async fn reprobe_media(&self, Parameters(p): Parameters<ReprobeMedia>) -> Result<CallToolResult, McpError> {
        self.post("/api/bin/reprobe", &json!({ "bins": p.bins, "base_revision": p.base_revision, "origin": "mcp: reprobe media" })).await
    }

    #[tool(description = "List bin entries the video does not use: `unplaced` (no clip anywhere places them) and `unreached` (placed only in sequences the master never reaches, with `placed_in`). Folders, the master and entries something is listed under (`parent`) are never listed, so removing every listed entry (with `apply_edits`) leaves the bin valid. Reads only.")]
    async fn unused_entries(&self) -> Result<CallToolResult, McpError> {
        self.get("/api/bin/unused").await
    }

    #[tool(description = "Transcribe a media entry's audio with a local whisper.cpp model into `subtitles` overlay entries listed under it: cues in source seconds, an entry per stretch of about `split` s, cue edges on the pauses. `clip` also places them over that clip; `bin` makes the entries alone. Takes no base_revision. One runs at a time, the rest wait `queued`. More in `timeline_guide`.")]
    async fn transcribe(&self, Parameters(p): Parameters<Transcribe>, ctx: RequestContext<RoleServer>) -> Result<CallToolResult, McpError> {
        let body = json!({
            "bin": p.bin, "clip": p.clip, "id": p.id, "replace": p.replace.unwrap_or(false), "language": p.language, "max_chars": p.max_chars,
            "model": p.model, "split": p.split, "snap": p.snap, "silence_db": p.silence_db, "silence_min": p.silence_min,
        });
        self.job("/api/transcribe", body, Duration::from_secs(p.wait_seconds.unwrap_or(600)), &ctx).await
    }

    #[tool(description = "Scaffold `overlays/<id>/`, a contract-abiding skeleton to edit, and return its lint report. Does not touch the bin: `import_overlay` it when ready. Refuses an existing id.")]
    async fn new_overlay(&self, Parameters(p): Parameters<NewOverlay>) -> Result<CallToolResult, McpError> {
        let body = json!({ "id": p.id, "name": p.name.unwrap_or_default(), "description": p.description.unwrap_or_default() });
        self.post("/api/overlays/new", &body).await
    }

    #[tool(description = "Check an overlay folder against the authoring contract (plus hyperframes' linter) without rendering. Run it after every edit: a contract break otherwise shows up as a 45 s bake timeout or a wrong frame.")]
    async fn check_overlay(&self, Parameters(p): Parameters<OverlayPath>) -> Result<CallToolResult, McpError> {
        Ok(ok_json(&self.client.get_query("/api/overlays/lint", &[("path", &p.path)]).await.map_err(err)?))
    }

    #[tool(description = "Add an overlay folder to the bin, optionally with vars; one outside the project is copied into `overlays/` first. Returns the bin id. Import one folder twice, with other vars, for a second wording.")]
    async fn import_overlay(&self, Parameters(p): Parameters<ImportOverlay>) -> Result<CallToolResult, McpError> {
        let body = json!({ "path": p.path, "id": p.id, "name": p.name, "vars": p.vars.unwrap_or_default(), "base_revision": p.base_revision, "origin": "mcp: import overlay" });
        self.post("/api/overlays/import", &body).await
    }

    #[tool(description = "Give an overlay entry its own copy of the folder it shares, so editing it changes that entry alone. Returns the new folder.")]
    async fn make_overlay_unique(&self, Parameters(p): Parameters<BinArg>) -> Result<CallToolResult, McpError> {
        self.post("/api/overlays/unique", &json!({ "bin": p.bin, "origin": "mcp: make overlay unique" })).await
    }

    #[tool(description = "Save an overlay entry into the user's library as a blueprint, its vars as the defaults. Only when the user asks. Refuses to replace one unless `force`.")]
    async fn save_blueprint(&self, Parameters(p): Parameters<SaveBlueprint>) -> Result<CallToolResult, McpError> {
        self.post("/api/overlays/save-blueprint", &json!({ "bin": p.bin, "id": p.id, "force": p.force.unwrap_or(false) })).await
    }

    #[tool(description = "Render exact composited frames through the real MLT graph (overlays included) and return them as images: evenly over `t0`..`t1` or at the `times` given, as one captioned sheet with `tile`. Look at a nested `sequence`, at one overlay entry on its own (`overlay`, times into the overlay: check an animation before it is in the cut) or at several side by side (`entries`). `before` compares with an earlier revision or with effects taken out. Changed overlays bake first, a minute or more each: a sample still baking after `wait_seconds` returns its job id, and calling again with `job` picks it up.")]
    async fn sample_frames(&self, Parameters(p): Parameters<SampleFrames>, ctx: RequestContext<RoleServer>) -> Result<CallToolResult, McpError> {
        let id = match p.job {
            Some(id) => id,
            None => {
                // Several entries are compared on one sheet unless asked otherwise: one image,
                // where each frame alone would be up to 32.
                let tile = p.tile.unwrap_or(p.entries.as_ref().is_some_and(|e| e.len() > 1));
                let body = json!({
                    "t0": p.t0, "t1": p.t1, "count": p.count, "times": p.times, "tile": tile, "columns": p.columns,
                    "rect": p.rect,
                    "width": p.width,
                    "overlays": p.overlays.unwrap_or(true),
                    "sequence": p.sequence,
                    "overlay": p.overlay, "entries": p.entries.unwrap_or_default(), "duration": p.duration, "backdrop": p.backdrop,
                    "frame_width": p.frame.map(|f| f.0), "frame_height": p.frame.map(|f| f.1),
                    "before": p.before,
                });
                self.start_job("/api/sample/job", body, &ctx).await?
            }
        };
        let j = self.wait(id, Duration::from_secs(p.wait_seconds.unwrap_or(90)), &ctx).await.map_err(err)?;
        if j["kind"] != "sample" {
            return Err(McpError::invalid_params(format!("job {id} is a {} job, not a sample", j["kind"]), None));
        }
        if let Some(e) = client::failure(id, &j) {
            return Err(err(e));
        }
        match j["state"].as_str() {
            Some("done") => {}
            Some("cancelled") => return Err(McpError::internal_error(format!("sample job {id} was cancelled"), None)),
            _ => {
                let status = json!({
                    "job": id, "state": j["state"], "percent": j["percent"], "message": j["message"],
                    "next": format!("still baking: call sample_frames with job: {id} to keep waiting. Bakes are cached as each one finishes."),
                });
                return Ok(ok_json(&status));
            }
        }
        let mut content = Vec::new();
        let samples = j["result"]["samples"].as_array().cloned().unwrap_or_default();
        let earlier = j["result"]["before"].as_array().cloned();
        let list = |frames: &[Value]| -> Vec<Value> { frames.iter().map(|s| json!({ "t": s["t"], "frame": s["frame"], "path": s["path"], "overlay": s.get("overlay") })).collect() };
        // A sample of several entries tags each frame with its own; the sheet's rows follow them.
        let mut rows: Vec<&str> = samples.iter().filter_map(|s| s["overlay"].as_str()).collect();
        rows.dedup();
        let entries = (!rows.is_empty() && p.overlay.is_none()).then(|| rows.join(", "));
        let sheet = j["result"]["sheet"].as_str();
        // `warnings`: an overlay that baked blank is why a frame is empty, and nothing else says so.
        content.push(ContentBlock::text(serde_json::to_string_pretty(&json!({ "samples": list(&samples), "before": earlier.as_deref().map(list), "sheet": sheet, "warnings": j["result"]["warnings"] })).unwrap()));
        // The PNGs live on the daemon's disk; say so when this process cannot see them.
        let mut image = |label: String, path: &str| match std::fs::read(path) {
            Ok(bytes) => {
                content.push(ContentBlock::text(label));
                content.push(ContentBlock::image(base64::engine::general_purpose::STANDARD.encode(bytes), "image/png"));
            }
            Err(e) => content.push(ContentBlock::text(format!("{label}: cannot read {path}: {e}"))),
        };
        let at = |s: &Value| s["t"].as_f64().unwrap_or(0.0);
        match (sheet, &earlier) {
            (Some(path), Some(_)) => image(format!("before and after, one row per moment ({}), before on the left", samples.len()), path),
            (Some(path), None) => match &entries {
                Some(ids) => image(format!("contact sheet, one row per overlay entry ({ids}), its times left to right"), path),
                None => image(format!("contact sheet, {} frames in the order listed, left to right then down", samples.len()), path),
            },
            (None, Some(earlier)) => {
                for (b, a) in earlier.iter().zip(&samples) {
                    image(format!("t={:.3}s before", at(b)), b["path"].as_str().unwrap_or_default());
                    image(format!("t={:.3}s after", at(a)), a["path"].as_str().unwrap_or_default());
                }
            }
            (None, None) => {
                for s in &samples {
                    let of = s["overlay"].as_str().map(|id| format!("{id} ")).unwrap_or_default();
                    image(format!("{of}t={:.3}s", at(s)), s["path"].as_str().unwrap_or_default());
                }
            }
        }
        Ok(CallToolResult::success(content))
    }

    #[tool(description = "Render the timeline to a video file with an export preset. Renders the master unless `sequence` names another one. `threads`, `quality` and `speed` change this render only and default to the preset's (see `list_export_presets`). Renders run one at a time: a render asked for while another encodes waits `queued`. `cancel_job` stops it.")]
    async fn render(&self, Parameters(p): Parameters<Render>, ctx: RequestContext<RoleServer>) -> Result<CallToolResult, McpError> {
        self.job("/api/render", p.body(), Duration::from_secs(p.wait_seconds.unwrap_or(900)), &ctx).await
    }

    #[tool(description = "A sequence's subtitles (the master's by default) as SRT for YouTube captions, through every cut and nesting; hidden tracks count. Returns `text`, or writes the file with `output` or `write`. Reads only. More in `timeline_guide`.")]
    async fn export_subtitles(&self, Parameters(p): Parameters<ExportSubtitles>) -> Result<CallToolResult, McpError> {
        let body = json!({ "sequence": p.sequence, "entries": p.entries, "words_per_line": p.words_per_line, "output": p.output, "write": p.write });
        self.post("/api/export/subtitles", &body).await
    }

    #[tool(description = "A sequence's chapters (the master's by default) as YouTube description lines, `M:SS Title`, one per clip placing another sequence; `warnings` say where YouTube would not read them as chapters. Reads only. More in `timeline_guide`.")]
    async fn export_chapters(&self, Parameters(p): Parameters<ExportChapters>) -> Result<CallToolResult, McpError> {
        let body = json!({ "sequence": p.sequence, "output": p.output, "write": p.write });
        self.post("/api/export/chapters", &body).await
    }

    #[tool(description = "Review a cut before anyone sees it: renders it small, watches every frame and returns a report — likely problems (stray frames, words cut, repeated shots, text over text, two voices…), then every shot with what is said and written over it — and sheets of frames around every cut. Run it on each finished cut and fix what it shows before handing over. Nothing in the project changes. How to judge with it: the kuma-video skill's `references/review.md`.")]
    async fn review_cut(&self, Parameters(p): Parameters<ReviewCut>, ctx: RequestContext<RoleServer>) -> Result<CallToolResult, McpError> {
        let id = self.start_job("/api/review", json!({ "sequence": p.sequence, "range": p.range, "video": p.video }), &ctx).await?;
        let j = self.wait(id, Duration::from_secs(p.wait_seconds.unwrap_or(600)), &ctx).await.map_err(err)?;
        if let Some(e) = client::failure(id, &j) {
            return Err(err(e));
        }
        if j["state"] != "done" {
            return Ok(ok_json(&resumable(j)));
        }
        let mut out = j["result"].clone();
        let report = out["report"].as_str().and_then(|path| std::fs::read_to_string(path).ok());
        let sheets: Vec<String> = out["sheets"].as_array().into_iter().flatten().filter_map(|s| Some(s.as_str()?.to_string())).collect();
        if let (Some(_), Some(o)) = (&report, out.as_object_mut()) {
            // The report has them, with their times as the sheets caption them.
            o.remove("findings");
        }
        let mut content = vec![ContentBlock::text(serde_json::to_string_pretty(&out).unwrap_or_default())];
        content.extend(report.map(|r| ContentBlock::text(report_shown(r))));
        // A short stretch comes with its frames; a whole video's are read from their files.
        if sheets.len() <= REVIEW_SHEETS {
            content.extend(sheets.iter().filter_map(|s| std::fs::read(s).ok()).map(|b| ContentBlock::image(base64::engine::general_purpose::STANDARD.encode(b), "image/jpeg")));
        }
        Ok(CallToolResult::success(content))
    }

    #[tool(description = "Meter a sequence's sound (the master by default) to EBU R128, through the real graph and after its own effects, no bakes: integrated loudness, loudness range and true peak, overall and per chapter, the loudest moments and the silences. `solo` and `mute` tracks for this measurement only. Check it before a final render. More in `timeline_guide`.")]
    async fn measure_audio(&self, Parameters(p): Parameters<MeasureAudio>, ctx: RequestContext<RoleServer>) -> Result<CallToolResult, McpError> {
        let body = json!({ "sequence": p.sequence, "range": p.range, "sections": p.sections, "mute": p.mute.unwrap_or_default(), "solo": p.solo.unwrap_or_default() });
        self.job("/api/audio/measure", body, Duration::from_secs(p.wait_seconds.unwrap_or(600)), &ctx).await
    }

    #[tool(description = "Measure the colour of a region (the whole frame by default) at some moments: levels, `exposure`, `balance` as the grade's own `temperature`/`tint`, saturation, clipping. With `match: {clip, reference}` it also solves that clip's `grade` to look like the reference and returns the `patch` for `apply_edits`. Nothing is stored. How to read it in `timeline_guide`.")]
    async fn measure_color(&self, Parameters(p): Parameters<MeasureColor>, ctx: RequestContext<RoleServer>) -> Result<CallToolResult, McpError> {
        let body = json!({
            "sequence": p.sequence, "times": p.times, "t0": p.t0, "overlays": p.overlays.unwrap_or(false), "match": p.matching, "before": p.before,
            "region": p.region,
        });
        self.job("/api/color/measure", body, Duration::from_secs(p.wait_seconds.unwrap_or(600)), &ctx).await
    }

    #[tool(description = "Meter one source, a media entry (`bin`) or a file in the project (`path`), optionally over a `range` of its own seconds: loudness, loudness range, true peak, a loudness `curve`, and its quiet stretches, whose ends are where a take or a sentence starts. Nothing is stored. More in `timeline_guide`.")]
    async fn measure_media(&self, Parameters(p): Parameters<MeasureMedia>, ctx: RequestContext<RoleServer>) -> Result<CallToolResult, McpError> {
        let body = json!({ "bin": p.bin, "path": p.path, "range": p.range, "curve": p.curve, "step": p.step, "silence_db": p.silence_db, "silence_min": p.silence_min });
        self.job("/api/media/measure", body, Duration::from_secs(p.wait_seconds.unwrap_or(600)), &ctx).await
    }

    #[tool(description = "Line a separately recorded mic (`audio`) up with the camera `clip` that heard the same scene, by cross-correlating the two sounds, then in one edit place it under the clip, mute the camera and group the two. Sync before cutting (the camera clip whole, at speed 1); several `pairs` are one edit; `dry_run` only measures. More in `timeline_guide`.")]
    async fn sync_audio(&self, Parameters(p): Parameters<SyncAudio>, ctx: RequestContext<RoleServer>) -> Result<CallToolResult, McpError> {
        let body = json!({ "pairs": p.pairs, "dry_run": p.dry_run.unwrap_or(false) });
        self.job("/api/audio/sync", body, Duration::from_secs(p.wait_seconds.unwrap_or(600)), &ctx).await
    }

    #[tool(description = "Set a media entry's `volume` so it reaches an integrated loudness (`target`, LUFS), measured through its own effects, for every placement at once; one edit. Put the entry's chain on first. More in `timeline_guide`.")]
    async fn normalize_audio(&self, Parameters(p): Parameters<NormalizeAudio>, ctx: RequestContext<RoleServer>) -> Result<CallToolResult, McpError> {
        let body = json!({ "bin": p.bin, "target": p.target });
        self.job("/api/audio/normalize", body, Duration::from_secs(p.wait_seconds.unwrap_or(600)), &ctx).await
    }

    #[tool(description = "Delete what the project's `.kuma/` cache no longer uses: superseded bakes, sampled frames, thumbnails of removed entries. sample_frames leaves PNGs behind, so prune after a long session. Returns what was freed and what is left.")]
    async fn prune_cache(&self, Parameters(p): Parameters<PruneCache>, ctx: RequestContext<RoleServer>) -> Result<CallToolResult, McpError> {
        self.job("/api/cache/prune", json!({ "all": p.all }), Duration::from_secs(3600), &ctx).await
    }

    #[tool(description = "A background job's state (queued, running, done, failed, cancelled), percent, message and result; with `wait_seconds`, waits up to that long. Without `id`, lists the jobs and who asked for each (`asked_by.author`: `agent` is you). More in `timeline_guide`.")]
    async fn job_status(&self, Parameters(p): Parameters<JobStatus>, ctx: RequestContext<RoleServer>) -> Result<CallToolResult, McpError> {
        let Some(id) = p.id else {
            let all = self.client.get("/api/jobs").await.map_err(err)?;
            return Ok(ok_json(&job_summaries(all["jobs"].as_array().map(Vec::as_slice).unwrap_or_default())));
        };
        let j = self.wait(id, Duration::from_secs(p.wait_seconds.unwrap_or(0)), &ctx).await.map_err(err)?;
        Ok(ok_json(&resumable(j)))
    }

    #[tool(description = "Cancel a render job, whether it is queued or encoding, an audio or media measurement, a bake or a sample still baking, or a transcription still queued (a running one cannot be stopped). melt is stopped and the partial file removed; a bake's renderers are stopped and what they had not finished is dropped (finished bakes stay cached). The job ends in state `cancelled`. Refused for a job that has finished or cannot be stopped.")]
    async fn cancel_job(&self, Parameters(p): Parameters<JobArg>) -> Result<CallToolResult, McpError> {
        self.post(&format!("/api/jobs/{}/cancel", p.id), &json!({})).await
    }

    #[tool(description = "Daemon health: project path and revision, hyperframes/browser/preview-engine availability, whisper and the models `transcribe` can name, blueprint library dirs and any blueprint manifest that failed to load.")]
    async fn health(&self) -> Result<CallToolResult, McpError> {
        let mut h = self.client.get("/api/health").await.map_err(err)?;
        if let Some(obj) = h.as_object_mut() {
            if let Some(n) = &self.note {
                obj.insert("note".into(), Value::String(n.clone()));
            }
            if obj.get("browser").map(Value::is_null).unwrap_or(true) {
                obj.insert("browser_note".into(), Value::String("no Chrome headless shell configured; hyperframes downloads one on the first bake (or set HYPERFRAMES_BROWSER_PATH)".into()));
            }
        }
        Ok(ok_json(&h))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for KumaServer {
    /// Every tool, through the router, and told when this server is an old build. For the
    /// editor's activity feed, a call that starts a job stamps the job with itself
    /// ([`KumaServer::start_job`]) and the daemon follows it from there; any other call is
    /// reported once it has answered, naming the revision it made, and that report is not
    /// waited on. Nothing is sent before a call runs, so nothing is left to finish: a call
    /// the client cancels is a job that runs on, or nothing reported at all.
    async fn call_tool(&self, request: CallToolRequestParams, mut context: RequestContext<RoleServer>) -> Result<CallToolResponse, McpError> {
        let tool = request.name.to_string();
        let client = context.peer.peer_info().map(|i| i.client_info.name.clone());
        let (args, started_at) = (activity::trim_args(request.arguments.as_ref()), activity::now_ms());
        let started = Arc::new(AtomicBool::new(false));
        context.extensions.insert(Asking { tool: tool.clone(), client: client.clone(), started: started.clone() });
        let response = self.tool_router.call(ToolCallContext::new(self, request, context)).await;
        if !started.load(Ordering::SeqCst) {
            let (reporter, report) = (self.client.clone(), activity::call(&tool, client.as_deref(), args, started_at, &response));
            tokio::spawn(async move { reporter.report(&report).await });
        }
        if self.build.replaced() { noted(response, REBUILT) } else { response }
    }

    fn get_info(&self) -> ServerInfo {
        let instructions = match &self.note {
            // First: a client keeps only the start of long instructions.
            Some(n) => format!("IMPORTANT — tell the user at the start: {n}\n\n{INSTRUCTIONS}"),
            None => INSTRUCTIONS.to_string(),
        };
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(instructions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A long video's review comes back without its table of shots, and says where that is.
    #[test]
    fn a_long_report_is_returned_without_its_shots() {
        let report = |shots: usize| format!("# Review\n\n- **0:01.0** black\n\n## Shot by shot\n\n{}", "| 0:00.0 | 1.0 |\n".repeat(shots));
        assert_eq!(report_shown(report(10)), report(10));
        let long = report_shown(report(2000));
        assert!(long.contains("0:01.0") && !long.contains("| 0:00.0") && long.contains("`report`"), "{long}");
    }

    /// Claude Code keeps the first 2048 characters of a server's instructions. Measured on
    /// what the client receives, with a note as long as the longest the CLI writes (the
    /// private-daemon one, which names the project twice).
    #[test]
    fn instructions_fit_the_client_limit() {
        const CLIENT_LIMIT: usize = 2048;
        let path = "/home/someone/videos/a-project-with-a-long-name/a-project-with-a-long-name.kuma.json";
        let note = format!("This MCP server is connected to a PRIVATE daemon for {path} because the daemon at http://127.0.0.1:7455 (the one behind the browser UI) serves a different project, {path}. Edits here will not show in that UI. To unify: run `kuma mcp-config --project {path}` and reconnect, or restart `kuma serve -p {path}`. Its own UI is at http://127.0.0.1:41234.");
        let s = KumaServer::new(Client::new("http://127.0.0.1:1"), Some(note));
        let n = s.get_info().instructions.unwrap().chars().count();
        assert!(n <= CLIENT_LIMIT, "instructions and note are {n} characters; move detail into timeline_guide.md");
    }

    /// The render options reach the daemon as given, and what is left out stays null for
    /// the daemon to fill in — the preset's own, or the machine's.
    #[test]
    fn render_passes_its_options_to_the_daemon() {
        let given: Render = serde_json::from_value(json!({ "preset": "draft", "threads": 2, "quality": 30, "speed": "veryfast" })).unwrap();
        let body = given.body();
        assert_eq!((&body["preset"], &body["threads"], &body["quality"], &body["speed"]), (&json!("draft"), &json!(2), &json!(30), &json!("veryfast")));
        let bare = serde_json::from_value::<Render>(json!({})).unwrap().body();
        assert_eq!(bare["preset"], "youtube-1080p");
        assert!(bare["threads"].is_null() && bare["quality"].is_null() && bare["speed"].is_null(), "{bare}");
    }

    /// The binary a server started from, replaced under it, is noticed, the way a rebuild
    /// replaces `target/release/kuma`; left alone, it is not.
    #[test]
    fn a_rebuilt_binary_is_noticed() {
        let path = std::env::temp_dir().join(format!("kuma-mcp-build-{}", std::process::id()));
        std::fs::write(&path, b"old build").unwrap();
        let build = Build::of(Some(path.clone()));
        assert!(!build.replaced());
        std::fs::write(&path, b"the new build").unwrap();
        assert!(build.replaced(), "a different size");
        std::fs::remove_file(&path).unwrap();
        assert!(build.replaced(), "gone, mid-build");
        assert!(!Build::of(None).replaced(), "an executable it cannot name is not a rebuild");
        assert!(!Build::current().replaced(), "the test binary is the one running");
    }

    /// A summary keeps what picks a blueprint — the library it comes from and the label it
    /// offers under New included — and drops what configures one.
    #[test]
    fn a_blueprint_summary_names_its_vars_by_type() {
        let all = json!([{ "id": "title", "library": "/lib/house", "manifest": {
            "name": "Title", "description": "A big title", "duration_default": 4.0, "static": false, "tags": ["text"], "create": "Title",
            "vars": { "text": { "type": "string", "default": "Hello", "description": "What it says" },
                      "accent": { "type": "color", "default": "#ff0000" } } } },
            { "id": "logo", "library": "/elsewhere", "manifest": { "name": "Logo", "description": "", "duration_default": 4.0, "static": true, "tags": [], "vars": {} } }]);
        let libraries = json!([{ "path": "/lib/house", "name": "house" }]);
        assert_eq!(blueprint_summaries(all.as_array().unwrap(), libraries.as_array().unwrap()), json!([
            { "id": "title", "name": "Title", "library": "house", "description": "A big title", "tags": ["text"], "vars": { "text": "string", "accent": "color" }, "create": "Title" },
            { "id": "logo", "name": "Logo", "library": null, "description": "", "tags": [], "vars": {}, "static": true },
        ]));
    }

    /// The note goes first in a result, and into an error's message, so it is read whatever
    /// the tool said.
    #[test]
    fn a_stale_server_says_so_before_the_answer() {
        let ok: Result<CallToolResponse, McpError> = Ok(CallToolResult::success(vec![ContentBlock::text("answer")]).into());
        let Ok(CallToolResponse::Complete(r)) = noted(ok, REBUILT) else { panic!("still a result") };
        let texts: Vec<String> = r.content.iter().filter_map(|c| c.as_text().map(|t| t.text.clone())).collect();
        assert_eq!(texts, [REBUILT, "answer"]);
        let Err(e) = noted(Err(McpError::invalid_params("bad", None)), REBUILT) else { panic!("still an error") };
        assert!(e.message.starts_with("kuma was rebuilt") && e.message.ends_with("bad"), "{}", e.message);
    }

    /// A wait reports the job's percent as it moves, nothing while it does not, and a
    /// heartbeat once it has been quiet for a while — always rising, as MCP asks, even when
    /// the job's own percent falls back for its next stage.
    #[test]
    fn a_wait_reports_progress_that_only_rises() {
        let job = |percent: u8, message: &str| json!({ "id": 7, "kind": "render", "state": "running", "percent": percent, "message": message });
        let t0 = Instant::now();
        let mut p = Progress::new(ProgressToken(rmcp::model::NumberOrString::Number(1)));
        let first = p.next(&job(10, "encoding"), t0).expect("the first poll is reported");
        assert_eq!((first.progress, first.total), (10.0, Some(100.0)));
        assert!(first.message.as_deref().unwrap().starts_with("job 7 (render), running"), "names the job to resume: {:?}", first.message);
        assert!(p.next(&job(10, "encoding"), t0 + Duration::from_secs(1)).is_none(), "nothing new, nothing sent");
        assert_eq!(p.next(&job(40, "encoding"), t0 + Duration::from_secs(2)).unwrap().progress, 40.0);
        let back = p.next(&job(5, "baking title"), t0 + Duration::from_secs(3)).expect("a new stage is news");
        assert!(back.progress > 40.0, "{}", back.progress);
        assert!(p.next(&job(5, "baking title"), t0 + Duration::from_secs(4)).is_none());
        let beat = p.next(&job(5, "baking title"), t0 + Duration::from_secs(3) + HEARTBEAT).expect("a heartbeat");
        assert!(beat.progress > back.progress && beat.progress < 41.0, "{}", beat.progress);
    }


    /// A listed job says who asked for it, and leaves its result out.
    #[test]
    fn a_job_summary_says_who_asked() {
        let agent = json!({ "author": "agent", "origin": "mcp: render", "tool": "render", "client": "claude-code" });
        let user = json!({ "author": "user", "origin": "ui: render", "tool": null, "client": null });
        let jobs = json!([{ "id": 2, "kind": "render", "state": "running", "result": { "big": true }, "asked_by": agent }, { "id": 3, "kind": "render", "asked_by": user }, { "id": 4, "kind": "bake" }]);
        let listed = job_summaries(jobs.as_array().unwrap());
        assert_eq!((&listed[0]["asked_by"], listed[0].get("result")), (&agent, None));
        assert_eq!(listed[1]["asked_by"], user);
        assert_eq!(listed[2]["asked_by"], Value::Null);
    }

    /// A job that has not finished says how to keep waiting; one that has, does not.
    #[test]
    fn an_unfinished_job_says_how_to_resume() {
        let running = resumable(json!({ "id": 3, "state": "queued" }));
        assert!(running["next"].as_str().unwrap().contains("job_status with id 3"), "{running}");
        assert!(resumable(json!({ "id": 3, "state": "done" })).get("next").is_none());
    }

    #[test]
    fn the_note_comes_before_the_instructions() {
        let s = KumaServer::new(Client::new("http://127.0.0.1:1"), Some("attached".into()));
        let text = s.get_info().instructions.unwrap();
        assert!(text.starts_with("IMPORTANT"), "{text}");
    }
}
