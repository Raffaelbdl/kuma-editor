use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use kuma_daemon::{locate_repo_root, user_library, Config, Libraries, RepoRoot};

mod skill;

const VERSION: &str = kuma_daemon::BUILD;
const DEFAULT_BIND: &str = "127.0.0.1:7455";

#[derive(Parser)]
#[command(name = "kuma", version = VERSION, about = "Hybrid video editor: MLT timeline + HTML overlays + MCP")]
struct Cli {
    /// Project file (`*.kuma.json`). Created if missing.
    #[arg(short, long, global = true, env = "KUMA_PROJECT", default_value = "project.kuma.json")]
    project: PathBuf,
    /// Repository root holding `node_modules/hyperframes`, `ui/dist` and `engine/build`.
    #[arg(long, global = true, env = "KUMA_REPO")]
    repo: Option<PathBuf>,
    /// Address the daemon listens on (and where other commands look for it).
    #[arg(long, global = true, env = "KUMA_BIND", default_value = DEFAULT_BIND)]
    bind: SocketAddr,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum LibraryCmd {
    /// Use a folder of blueprints, presets, fonts and design systems (each in its own subfolder) in this project (`-p`), as one edit; no other project sees it. Nothing is copied until a blueprint is used.
    Add { path: PathBuf },
    /// Stop using one of this project's libraries, as one edit. Its folder, and what the project copied from it, are left alone.
    Remove { path: PathBuf },
    /// The libraries this project reads, lowest precedence first, and where each comes from.
    List,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the daemon (HTTP API, UI, preview) in the foreground.
    Serve,
    /// List the daemons running on this machine: the URL to open each one's editor in a
    /// browser, and the project it serves. Ones that have died are forgotten as they are found.
    #[command(visible_alias = "ps")]
    Servers {
        /// Print them as JSON, for a script.
        #[arg(long)]
        json: bool,
    },
    /// Run as an MCP server on stdio (starts the daemon in-process unless one is running).
    Mcp {
        /// Use an already-running daemon at this URL instead of starting one.
        #[arg(long, env = "KUMA_DAEMON_URL")]
        daemon: Option<String>,
    },
    /// Render the project with an export preset.
    Render {
        #[arg(long, default_value = "youtube-1080p")]
        preset: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Sequence (bin id) to use instead of the project's master.
        #[arg(long)]
        sequence: Option<String>,
    },
    /// Export the text published beside a render: subtitles as SRT, chapters as YouTube
    /// timestamps. Of the master unless `--sequence` names another; warnings on stderr.
    Export {
        #[command(subcommand)]
        what: ExportCmd,
    },
    /// Bake all overlay clips (or the given clip ids).
    Bake { clips: Vec<String> },
    /// Sample composited frames as PNGs.
    Sample {
        #[arg(default_value_t = 0.0)]
        t0: f64,
        t1: Option<f64>,
        /// Frames over [t0, t1]: 1 without t1, 5 across a range.
        #[arg(short, long)]
        count: Option<usize>,
        /// Crop rect `x,y,w,h` in composition pixels.
        #[arg(long)]
        rect: Option<String>,
        #[arg(long)]
        width: Option<u32>,
        /// Sequence (bin id) to use instead of the project's master.
        #[arg(long)]
        sequence: Option<String>,
        /// Sample one overlay bin entry on its own instead of a timeline — what the
        /// editor's overlay workbench shows. Times are seconds into the overlay. Several,
        /// comma-separated, are sampled at the same times: with --tile, a row each.
        #[arg(long, value_delimiter = ',')]
        overlay: Vec<String>,
        /// How long to run that overlay for (default: its manifest's own).
        #[arg(long)]
        duration: Option<f64>,
        /// Colour behind it, e.g. `#102030` or `transparent` (default black).
        #[arg(long)]
        backdrop: Option<String>,
        /// With --overlay: render it into another frame, `WxH` (e.g. 1080x1920), to check
        /// the orientation the project is not in.
        #[arg(long)]
        frame: Option<String>,
        /// Frames at exactly these times, `t,t,…` seconds, instead of t0/t1/--count.
        #[arg(long, value_delimiter = ',')]
        times: Option<Vec<f64>>,
        /// Also tile the frames into one captioned contact sheet.
        #[arg(long)]
        tile: bool,
        /// Columns of the sheet (about square by default).
        #[arg(long)]
        columns: Option<u32>,
        /// Footage only: leave the overlays out, so nothing is baked first.
        #[arg(long, conflicts_with = "overlay")]
        no_overlays: bool,
    },
    /// Review a cut before showing it: renders it small, watches every frame, and writes a
    /// report (likely problems, every shot with what is said and written over it) and sheets
    /// of frames around every cut to `.kuma/reviews/`. Prints the findings and the paths.
    Review {
        /// Sequence (bin id) to use instead of the project's master.
        #[arg(long)]
        sequence: Option<String>,
        /// Only `start,end` seconds of it, e.g. the opening: `0,30`.
        #[arg(long, value_delimiter = ',', num_args = 2)]
        range: Option<Vec<f64>>,
        /// Watch this render of the cut as it is now, rather than rendering it again.
        #[arg(long)]
        video: Option<PathBuf>,
    },
    /// Measure how loud a sequence is (EBU R128): overall, per chapter, its loudest moments
    /// and its silences. Renders the sound only, so no overlay is baked.
    MeasureAudio {
        /// Sequence (bin id) to use instead of the project's master.
        #[arg(long)]
        sequence: Option<String>,
        /// Only `start,end` seconds of it.
        #[arg(long, value_delimiter = ',', num_args = 2)]
        range: Option<Vec<f64>>,
        /// Track ids to silence for this measurement only, `a,b,…`.
        #[arg(long, value_delimiter = ',')]
        mute: Vec<String>,
        /// Track ids to hear alone, wherever they are nested, `a,b,…`.
        #[arg(long, value_delimiter = ',')]
        solo: Vec<String>,
    },
    /// How loud one source is (LUFS, range, true peak, over time) and where it is quiet.
    MeasureMedia {
        /// Bin id of a media entry, or with --path a file in the project.
        bin: Option<String>,
        #[arg(long, conflicts_with = "bin")]
        path: Option<String>,
        /// Only `start,end` source seconds of it.
        #[arg(long, value_delimiter = ',', num_args = 2)]
        range: Option<Vec<f64>>,
        /// `short_term` (default), `momentary` or `none`.
        #[arg(long)]
        curve: Option<String>,
        /// Seconds between curve values (default: about 120 values).
        #[arg(long)]
        step: Option<f64>,
        /// Quiet is every sample under this many dBFS (default -35).
        #[arg(long, allow_hyphen_values = true)]
        silence_db: Option<f64>,
        /// …for at least this many seconds (default 0.15).
        #[arg(long)]
        silence_min: Option<f64>,
    },
    /// Line mic recordings up with the camera clips that heard the same scene: places each
    /// mic under its clip, mutes the camera's sound and groups the two, as one edit.
    SyncAudio {
        /// `CLIP=AUDIO` pairs: a camera clip id and the bin id of the mic recording.
        #[arg(required = true)]
        pairs: Vec<String>,
        /// Only measure the offsets; change nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Bring a media entry to an integrated loudness by setting its `volume`, measured
    /// through the entry's own effects (Audacity's Loudness Normalization).
    NormalizeAudio {
        /// Bin id of the media entry.
        bin: String,
        /// LUFS, e.g. -20.
        #[arg(long, allow_hyphen_values = true)]
        target: f64,
    },
    /// Show how big the project's `.kuma/` cache is, or prune it.
    Cache {
        #[command(subcommand)]
        action: Option<CacheCmd>,
    },
    /// Write the compiled MLT XML to stdout, with every overlay the cache has baked (`--bake` bakes the rest).
    Compile {
        /// Sequence (bin id) to use instead of the project's master.
        #[arg(long)]
        sequence: Option<String>,
        /// Bake the overlays that are not baked yet, rather than leaving them out.
        #[arg(long)]
        bake: bool,
    },
    /// Validate the project and print issues (exit 1 on errors).
    Validate,
    /// Print a project document in the form kuma stores it: upgraded, with every field at
    /// its default left out. A script that builds a project canonicalises its own document
    /// before diffing it against the stored one, so only real differences show.
    Canonical {
        /// The document to read; `-` (the default) is stdin.
        #[arg(default_value = "-")]
        file: PathBuf,
    },
    /// Print the JSON Patch that makes the project the one a document describes: for a
    /// script that builds the whole project. Apply it with `apply_edits` (`patch_path`)
    /// at the revision printed on stderr; run again afterwards, it prints `[]`.
    Diff {
        /// The project the script built; `-` (the default) is stdin.
        #[arg(default_value = "-")]
        file: PathBuf,
        /// Leave bin entries the document does not have, rather than remove them.
        #[arg(long)]
        keep: bool,
        /// The document the script built last time, the one applied: send only what the
        /// script changed since, and keep what was changed in the editor meanwhile.
        #[arg(long)]
        base: Option<PathBuf>,
    },
    /// Make the project the document a script wrote, as one undoable edit: diffed against
    /// the live project (three-way against the plan last applied from this path, so what was
    /// changed in the editor since stays), validated, applied. Through the daemon when one
    /// serves the project. Prints what it did as JSON; `kuma diff` is the same diff, printed.
    Apply {
        /// The plan: a project document in a file inside the project, e.g. `build/plan.json`.
        file: PathBuf,
        /// Leave bin entries the plan does not have, rather than remove them.
        #[arg(long)]
        keep: bool,
        /// Make the project exactly the plan, putting back what was changed in the editor.
        #[arg(long)]
        exact: bool,
        /// Say what would change, with the patch, and change nothing.
        #[arg(long)]
        dry_run: bool,
        /// A label for the undo history, e.g. "chapter 3 b-roll".
        #[arg(long)]
        note: Option<String>,
        /// Ids of the markers this edit answers (`master@8.600`), comma-separated.
        #[arg(long, value_delimiter = ',')]
        answers: Vec<String>,
    },
    /// Wait for a job on the daemon serving this project (one an MCP tool started, say) to
    /// end, its progress on stderr, then print it as JSON. Exit 1 unless it is done. Run in
    /// the background, it is one notification instead of polling `job_status`; Ctrl-C stops
    /// waiting and leaves the job running.
    Wait { id: u64 },
    /// Check the installation: repo, tools, engine, library, daemon, MCP config.
    Doctor,
    /// Scaffold a contract-abiding overlay folder in the project's `overlays/`. It is not
    /// in the bin until `kuma import-overlay` adds it.
    NewOverlay {
        /// Folder name: [A-Za-z_][A-Za-z0-9_-]*
        id: String,
        /// Display name (defaults to the id).
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        description: Option<String>,
        /// Write it to the user library as a blueprint instead of into this project.
        #[arg(long)]
        blueprint: bool,
    },
    /// Add an overlay folder of this project (`overlays/<name>`, or its `overlay.json`) to the bin.
    ImportOverlay {
        path: String,
        /// Bin id (minted from the folder name by default).
        #[arg(long)]
        id: Option<String>,
    },
    /// Check overlays against the contract: project overlay folders (a path holding an
    /// `overlay.json`) or blueprint ids; with none, every blueprint and every folder the bin uses.
    /// Exit 1 on errors.
    Lint { targets: Vec<String> },
    /// Generate `thumb.png` for blueprints (all, or the given ids).
    Thumbs { blueprints: Vec<String> },
    /// Copy a design system into the project for the agent to read (`design-system/`).
    /// With no id, list what is installed.
    DesignSystem {
        id: Option<String>,
        /// Replace the project's current one.
        #[arg(long)]
        force: bool,
    },
    /// Install the starter blueprints, presets, design systems and fonts into the user library (`~/.local/share/kuma`). Adds what is missing and new faces of installed fonts, always refreshes `_vendor/`; `--force` replaces the rest too. `add`, `remove` and `list` manage the libraries a project uses besides it.
    Library {
        /// Overwrite blueprints and presets that already exist in the library.
        #[arg(long)]
        force: bool,
        #[command(subcommand)]
        action: Option<LibraryCmd>,
    },
    /// Probe media files and add them to the project bin, as one edit. A folder adds the
    /// media files directly in it (by extension) and says what it skipped.
    AddMedia {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Bin id, when adding one file (minted from the file name otherwise).
        #[arg(long)]
        id: Option<String>,
        /// Bin id of the entry (usually a folder) to list them under.
        #[arg(long)]
        parent: Option<String>,
        /// Also add what a folder's subfolders hold.
        #[arg(long, short)]
        recursive: bool,
    },
    /// Probe media entries again (the given bin ids, or every one) after their files were
    /// replaced, and write what changed as one edit. Prints each change.
    Reprobe { bins: Vec<String> },
    /// List bin entries the video does not use: placed by no clip, or placed only in
    /// sequences the master never reaches. Changes nothing.
    Unused,
    /// Transcribe a media entry with whisper.cpp and add the subtitles to the bin.
    Transcribe {
        /// Bin id of the media entry (the result is added to the bin, unplaced).
        bin: Option<String>,
        /// Or a clip id: place the subtitles over that clip, aligned.
        #[arg(long, conflicts_with = "bin")]
        clip: Option<String>,
        /// Bin id for the subtitles entry. Left out, one is minted (`<bin>-subs`, then
        /// `<bin>-subs-2`…), so running twice adds a second transcript.
        #[arg(long)]
        id: Option<String>,
        /// Overwrite the transcript that is there (`--id`, else `<bin>-subs`), keeping its
        /// styling and placement.
        #[arg(long)]
        replace: bool,
        /// ISO 639-1 language code, or `auto`.
        #[arg(long)]
        language: Option<String>,
        /// Longest cue in characters: 1 (the default) is one cue per word, 0 keeps whisper's own sentences.
        #[arg(long, default_value_t = 1)]
        max_chars: u32,
        /// Model: a file in the models folder or its size (`large-v3`, `medium`); `kuma doctor` lists them.
        #[arg(long)]
        model: Option<String>,
        /// Seconds of transcript per entry, cut at pauses (default 60; 0 for one entry).
        #[arg(long)]
        split: Option<f64>,
        /// Keep whisper's word times rather than moving cue edges onto the pauses.
        #[arg(long)]
        no_snap: bool,
    },
    /// Create a new empty project file (and, for Claude Code, a project-scoped `.mcp.json`
    /// and the `kuma-video` skill in `.claude/skills/`).
    Init {
        #[arg(long, default_value_t = 1920)]
        width: u32,
        #[arg(long, default_value_t = 1080)]
        height: u32,
        #[arg(long, default_value = "30")]
        fps: String,
        /// Do not write `.mcp.json` or the skill next to the project.
        #[arg(long)]
        no_mcp: bool,
    },
    /// Write (or print) a project-scoped `.mcp.json` so `claude` in this directory gets the kuma
    /// server, and install (or refresh) the `kuma-video` skill in `.claude/skills/`.
    McpConfig {
        /// Print the JSON instead of writing the file.
        #[arg(long)]
        print: bool,
    },
}

#[derive(Subcommand)]
enum ExportCmd {
    /// The subtitles the sequence shows, as SRT in its seconds: what to upload as captions.
    Srt {
        /// Sequence (bin id) to use instead of the project's master.
        #[arg(short, long)]
        sequence: Option<String>,
        /// Write it here instead of printing it.
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Write it beside the renders (`renders/<name>.srt`) when no `--output` names a file.
        #[arg(long)]
        write: bool,
        /// Only this subtitles entry (bin id); repeat for several. Every one shown by default.
        #[arg(long = "entry")]
        entries: Vec<String>,
        /// Words per caption instead of each entry's own `words_per_line`.
        #[arg(long)]
        words_per_line: Option<u32>,
    },
    /// The sequence's chapters as YouTube description timestamps, `M:SS Title`.
    Chapters {
        /// Sequence (bin id) to use instead of the project's master.
        #[arg(short, long)]
        sequence: Option<String>,
        /// Write them here instead of printing them.
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Write them beside the renders (`renders/<name>-chapters.txt`) when no `--output` names a file.
        #[arg(long)]
        write: bool,
    },
}

#[derive(Subcommand)]
enum CacheCmd {
    /// Delete what the project no longer uses. Waits for renders using the cache.
    Prune {
        /// Delete every bake and sampled frame.
        #[arg(long)]
        all: bool,
    },
}

/// `path` as the user meant it: relative to the shell's cwd, normalized when it exists.
fn absolute(path: &Path) -> anyhow::Result<PathBuf> {
    let abs = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir()?.join(path) };
    Ok(abs.canonicalize().unwrap_or(abs))
}

fn repo_root(cli: &Cli) -> anyhow::Result<PathBuf> {
    Ok(repo_root_found(cli)?.path)
}

/// The repository root and where it came from: `--repo` (or `KUMA_REPO`, which clap reads
/// into it) as given, else whatever `locate_repo_root` finds for this project.
fn repo_root_found(cli: &Cli) -> anyhow::Result<RepoRoot> {
    if let Some(path) = &cli.repo {
        return Ok(RepoRoot { path: path.clone(), from: "--repo or KUMA_REPO".into() });
    }
    locate_repo_root(absolute(&cli.project).ok().as_deref()).ok_or_else(|| {
        anyhow::anyhow!("cannot find the kuma repository root (the checkout holding node_modules/hyperframes): pass --repo or set KUMA_REPO, or run `kuma mcp-config` so the project's .mcp.json names it")
    })
}

fn config(cli: &Cli) -> anyhow::Result<Config> {
    let repo_root = repo_root(cli)?;
    Ok(Config { project_file: absolute(&cli.project)?, libraries: Libraries::from_env(&repo_root), repo_root, bind: cli.bind })
}

/// Load the project state for one-shot commands (no server).
fn open(cli: &Cli) -> anyhow::Result<std::sync::Arc<kuma_daemon::AppState>> {
    Ok(std::sync::Arc::new(kuma_daemon::AppState::load(config(cli)?)?))
}

/// Whether a daemon's `/api/health` names `project` (canonical, as `absolute` makes it).
fn serves(health: &serde_json::Value, project: &Path) -> bool {
    health["project"].as_str().and_then(|p| Path::new(p).canonicalize().ok()).is_some_and(|p| p == project)
}

/// The running daemon for *this* project at `--bind`, if any.
async fn running_daemon(cli: &Cli) -> Option<String> {
    let url = format!("http://{}", cli.bind);
    let h = kuma_mcp::client::health(&url).await?;
    serves(&h, &absolute(&cli.project).ok()?).then_some(url)
}

/// Run a job on the daemon serving this project, when one does, so it shows in the editor's
/// queue and waits its turn there, stamped `cli: <command>`: progress on stderr, Ctrl-C
/// cancels it. Its result, or `None` when no daemon serves the project and the caller runs
/// the job itself.
async fn on_daemon(cli: &Cli, path: &str, command: &str, mut body: serde_json::Value) -> anyhow::Result<Option<serde_json::Value>> {
    let Some(url) = running_daemon(cli).await else { return Ok(None) };
    let c = kuma_mcp::client::Client::new(&url);
    body["origin"] = serde_json::json!(origin(command));
    let id = c.post(path, &body).await?["job"].as_u64().ok_or_else(|| anyhow::anyhow!("the daemon at {url} started no job"))?;
    eprintln!("job {id} on the daemon at {url}");
    let j = tokio::select! {
        j = follow(&c, id) => j?,
        _ = tokio::signal::ctrl_c() => {
            c.post(&format!("/api/jobs/{id}/cancel"), &serde_json::json!({})).await?;
            anyhow::bail!("cancelled job {id}");
        }
    };
    if let Some(e) = kuma_mcp::client::failure(id, &j) {
        return Err(e);
    }
    anyhow::ensure!(j["state"] == "done", "job {id} was {}", j["state"]);
    Ok(Some(j["result"].clone()))
}

/// Who a command's edits and jobs are from, for the history, the activity feed and the
/// markers it adds: the agent's when Claude Code runs it (`CLAUDECODE` in its shells), as
/// over MCP, so an agent working from the shell is not taken for someone else; else `cli`.
fn origin(what: &str) -> String {
    if std::env::var_os("CLAUDECODE").is_some_and(|v| !v.is_empty()) {
        format!("agent: cli {what}")
    } else {
        format!("cli: {what}")
    }
}

/// What a diff, or a plan applied, did besides its ops, on stderr: the bin entries it
/// removes, the places the editor's value was kept, the markers a two-way diff removes and
/// `keeps` — what would have kept them.
fn report_diff(removed: &[String], kept: &[String], lost_markers: usize, keeps: &str) {
    if !removed.is_empty() {
        eprintln!("kuma: removes {} bin entries the document does not have ({}); `--keep` leaves them", removed.len(), removed.join(", "));
    }
    if !kept.is_empty() {
        eprintln!("kuma: {} changed in the editor as well as by the script; kept as the editor has them:", kept.len());
        for path in kept {
            eprintln!("  {path}");
        }
    }
    if lost_markers > 0 {
        eprintln!("kuma: removes {lost_markers} markers the document does not have; {keeps} keeps what was changed in the editor");
    }
}

/// Job `id` once it has ended, its progress on stderr as it changes.
async fn follow(c: &kuma_mcp::client::Client, id: u64) -> anyhow::Result<serde_json::Value> {
    let mut said = String::new();
    let each = |j: serde_json::Value| {
        let line = format!("[{:3}%] {}", j["percent"].as_u64().unwrap_or(0), j["message"].as_str().unwrap_or(""));
        if line != said {
            eprintln!("{line}");
            said = line;
        }
        async {}
    };
    c.poll_job(id, std::time::Duration::from_secs(7 * 24 * 3600), each).await
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut cli = Cli::parse();
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,hyper=warn,tower_http=warn".into());
    let builder = tracing_subscriber::fmt().with_env_filter(filter).with_target(false);
    if matches!(cli.cmd, Cmd::Mcp { .. }) {
        builder.with_writer(std::io::stderr).init();
    } else {
        builder.init();
    }

    // The `.mcp.json` of a project folder that has moved names where it was. Opening anything
    // but the file named is said, to the agent as well.
    let mut opened = None;
    if matches!(cli.cmd, Cmd::Mcp { daemon: None } | Cmd::Doctor) {
        if let Some(found) = moved_project(&cli.project, &std::env::current_dir()?) {
            let note = format!("{} does not exist; using {}, beside the .mcp.json that names it: the folder was moved. `kuma mcp-config` there updates it.", cli.project.display(), found.display());
            eprintln!("kuma: {note}");
            opened = Some(note);
            cli.project = found;
        } else if matches!(cli.cmd, Cmd::Mcp { .. }) && matches!(cli.project.try_exists(), Ok(false)) {
            let note = format!("{} did not exist: this is a new, empty project created there.", absolute(&cli.project)?.display());
            eprintln!("kuma: {note}");
            opened = Some(note);
        }
    }

    match &cli.cmd {
        Cmd::Serve => {
            let (state, addr) = kuma_daemon::serve(config(&cli)?).await?;
            println!("kuma: http://{addr}  project={}", state.config.project_file.display());
            #[cfg(unix)]
            {
                // The desktop shell stops its daemons with SIGTERM. Exiting from here rather
                // than returning skips the runtime's wait on blocking work (a render), as the
                // signal's default did; only the note for `kuma servers` is taken first.
                let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
                tokio::select! {
                    r = tokio::signal::ctrl_c() => r?,
                    _ = term.recv() => {
                        kuma_daemon::running::forget_mine();
                        std::process::exit(0);
                    }
                }
            }
            #[cfg(not(unix))]
            tokio::signal::ctrl_c().await?;
        }
        Cmd::Mcp { daemon } => {
            let (url, note) = match daemon {
                Some(u) => (u.clone(), None),
                None => match resolve_daemon(&cli).await {
                    Ok((url, note)) => (url, opened.into_iter().chain(note).reduce(|a, b| format!("{a} {b}"))),
                    Err(e) => {
                        // Never die silently: Claude Code only shows "Connection closed".
                        eprintln!("kuma mcp: {e:#}\nRun `kuma doctor --project <file>` for details.");
                        std::process::exit(2);
                    }
                },
            };
            tracing::info!("kuma mcp serving stdio, daemon at {url}");
            kuma_mcp::run_stdio(url, note).await?;
        }
        Cmd::Doctor => doctor(&cli).await?,
        Cmd::Servers { json } => servers(&cli, *json).await?,
        Cmd::Render { preset, output, sequence } => {
            let req = kuma_daemon::jobs::RenderRequest { preset: preset.clone(), output: output.as_deref().map(absolute).transpose()?, sequence: sequence.clone(), ..Default::default() };
            let out = match on_daemon(&cli, "/api/render", "render", serde_json::to_value(&req)?).await? {
                Some(out) => out,
                None => {
                    let state = open(&cli)?;
                    tokio::task::spawn_blocking(move || kuma_daemon::jobs::render(&state, &req, &|p, m| eprintln!("[{p:3}%] {m}"), &Default::default())).await??
                }
            };
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Cmd::Export { what } => {
            use kuma_daemon::export::{self, ChaptersRequest, Output, SubtitlesRequest};
            let to = |output: &Option<PathBuf>, write: bool| anyhow::Ok(Output { output: output.as_deref().map(absolute).transpose()?, write });
            // The daemon serving this project holds the latest document; else it is read here.
            let daemon = running_daemon(&cli).await.map(|url| kuma_mcp::client::Client::new(&url));
            let out = match what {
                ExportCmd::Srt { sequence, output, write, entries, words_per_line } => {
                    let req = SubtitlesRequest { sequence: sequence.clone(), entries: (!entries.is_empty()).then(|| entries.clone()), words_per_line: *words_per_line, to: to(output, *write)? };
                    match &daemon {
                        Some(c) => c.post("/api/export/subtitles", &serde_json::to_value(&req)?).await?,
                        None => export::subtitles(&*open(&cli)?, &req)?,
                    }
                }
                ExportCmd::Chapters { sequence, output, write } => {
                    let req = ChaptersRequest { sequence: sequence.clone(), to: to(output, *write)? };
                    match &daemon {
                        Some(c) => c.post("/api/export/chapters", &serde_json::to_value(&req)?).await?,
                        None => export::chapters(&*open(&cli)?, &req)?,
                    }
                }
            };
            for w in out["warnings"].as_array().into_iter().flatten() {
                eprintln!("warning: {}", w.as_str().unwrap_or_default());
            }
            match out["path"].as_str() {
                Some(file) => eprintln!("wrote {file}"),
                None => print!("{}", out["text"].as_str().unwrap_or_default()),
            }
        }
        Cmd::Bake { clips } => {
            let only = (!clips.is_empty()).then(|| clips.clone());
            if let Some(out) = on_daemon(&cli, "/api/bake", "bake", serde_json::json!({ "clips": only })).await? {
                for b in out["bakes"].as_array().into_iter().flatten() {
                    println!("{}\t{}", b["clip"].as_str().unwrap_or(""), b["resource"].as_str().unwrap_or(""));
                }
                return Ok(());
            }
            let state = open(&cli)?;
            let (bakes, warnings) = tokio::task::spawn_blocking(move || {
                let project = state.project.read().unwrap().clone();
                kuma_daemon::jobs::bake_all(&state, &project, only.as_deref(), &|p, m| eprintln!("[{p:3}%] {m}"), None)
            })
            .await??;
            for (k, b) in bakes {
                println!("{k}\t{}", b.resource.display());
            }
            warnings.iter().for_each(|w| eprintln!("kuma: {}", w.message));
        }
        Cmd::Sample { t0, t1, count, rect, width, sequence, overlay, duration, backdrop, frame, times, tile, columns, no_overlays } => {
            let rect = rect
                .as_deref()
                .map(|s| {
                    let v: Vec<u32> = s.split(',').map(|x| x.trim().parse()).collect::<Result<_, _>>()?;
                    anyhow::ensure!(v.len() == 4, "rect must be x,y,w,h");
                    Ok::<_, anyhow::Error>(kuma_core::manifest::Region { x: v[0], y: v[1], w: v[2], h: v[3] })
                })
                .transpose()?;
            let frame = frame
                .as_deref()
                .map(|s| {
                    let (w, h) = s.split_once(['x', 'X', ',']).ok_or_else(|| anyhow::anyhow!("--frame takes WxH, e.g. 1080x1920"))?;
                    anyhow::Ok((w.trim().parse::<u32>()?, h.trim().parse::<u32>()?))
                })
                .transpose()?;
            let req = kuma_daemon::jobs::SampleRequest {
                t0: *t0,
                t1: *t1,
                count: *count,
                rect,
                width: *width,
                sequence: sequence.clone(),
                overlay: if overlay.len() == 1 { overlay.first().cloned() } else { None },
                entries: if overlay.len() > 1 { overlay.clone() } else { Vec::new() },
                duration: *duration,
                backdrop: backdrop.clone(),
                frame_width: frame.map(|(w, _)| w),
                frame_height: frame.map(|(_, h)| h),
                times: times.clone(),
                tile: *tile,
                columns: *columns,
                overlays: (!*no_overlays).into(),
                ..Default::default()
            };
            let out = match on_daemon(&cli, "/api/sample/job", "sample", serde_json::to_value(&req)?).await? {
                Some(out) => out,
                None => {
                    let state = open(&cli)?;
                    tokio::task::spawn_blocking(move || kuma_daemon::jobs::sample(&state, &req, &|_, _| {}, None)).await??
                }
            };
            // The list of frames, as it always printed; with a sheet, the sheet beside it.
            let out = if *tile { out } else { out["samples"].clone() };
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Cmd::Review { sequence, range, video } => {
            // A path given on the command line is the shell's, not the project's.
            let video = video.as_deref().map(absolute).transpose()?;
            let req = kuma_daemon::review::ReviewRequest { sequence: sequence.clone(), range: range.as_deref().map(|r| (r[0], r[1])), video };
            let out = match on_daemon(&cli, "/api/review", "review", serde_json::to_value(&req)?).await? {
                Some(out) => out,
                None => {
                    let state = open(&cli)?;
                    tokio::task::spawn_blocking(move || kuma_daemon::review::review(&state, &req, &|p, m| eprintln!("[{p:3}%] {m}"), &Default::default())).await??
                }
            };
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Cmd::MeasureAudio { sequence, range, mute, solo } => {
            let req = kuma_daemon::jobs::MeasureRequest { sequence: sequence.clone(), range: range.as_deref().map(|r| (r[0], r[1])), sections: None, mute: mute.clone(), solo: solo.clone() };
            let out = match on_daemon(&cli, "/api/audio/measure", "measure-audio", serde_json::to_value(&req)?).await? {
                Some(out) => out,
                None => {
                    let state = open(&cli)?;
                    tokio::task::spawn_blocking(move || kuma_daemon::jobs::measure_audio(&state, &req, &|p, m| eprintln!("[{p:3}%] {m}"), &Default::default())).await??
                }
            };
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Cmd::MeasureMedia { bin, path, range, curve, step, silence_db, silence_min } => {
            let req = kuma_daemon::jobs::MediaMeasureRequest {
                bin: bin.clone(),
                path: path.clone(),
                range: range.as_deref().map(|r| (r[0], r[1])),
                curve: curve.clone(),
                step: *step,
                silence_db: *silence_db,
                silence_min: *silence_min,
            };
            let out = match on_daemon(&cli, "/api/media/measure", "measure-media", serde_json::to_value(&req)?).await? {
                Some(out) => out,
                None => {
                    let state = open(&cli)?;
                    tokio::task::spawn_blocking(move || kuma_daemon::jobs::measure_media(&state, &req, &|p, m| eprintln!("[{p:3}%] {m}"), &Default::default())).await??
                }
            };
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Cmd::SyncAudio { pairs, dry_run } => {
            let pairs = pairs
                .iter()
                .map(|p| {
                    let (clip, audio) = p.split_once('=').ok_or_else(|| anyhow::anyhow!("`{p}` is not `CLIP=AUDIO`"))?;
                    Ok(kuma_daemon::sound::SyncPair { clip: clip.to_string(), audio: audio.to_string(), track: None })
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            let req = kuma_daemon::sound::SyncRequest { pairs, dry_run: *dry_run, origin: origin("sync-audio") };
            let out = match on_daemon(&cli, "/api/audio/sync", "sync-audio", serde_json::to_value(&req)?).await? {
                Some(out) => out,
                None => {
                    let state = open(&cli)?;
                    tokio::task::spawn_blocking(move || kuma_daemon::sound::sync(&state, &req, &|p, m| eprintln!("[{p:3}%] {m}"), &Default::default())).await??
                }
            };
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Cmd::NormalizeAudio { bin, target } => {
            let req = kuma_daemon::sound::NormalizeRequest { bin: bin.clone(), target: *target, origin: origin("normalize-audio") };
            let out = match on_daemon(&cli, "/api/audio/normalize", "normalize-audio", serde_json::to_value(&req)?).await? {
                Some(out) => out,
                None => {
                    let state = open(&cli)?;
                    tokio::task::spawn_blocking(move || kuma_daemon::sound::normalize(&state, &req, &|p, m| eprintln!("[{p:3}%] {m}"), &Default::default())).await??
                }
            };
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Cmd::Cache { action } => {
            // Through a running daemon, so the prune waits for its renders.
            let daemon = running_daemon(&cli).await.map(kuma_mcp::client::Client::new);
            let out = match (action, &daemon) {
                (None, Some(c)) => c.get("/api/cache").await?,
                (None, None) => serde_json::to_value(kuma_daemon::cache::usage(&*open(&cli)?)?)?,
                (Some(CacheCmd::Prune { all }), Some(c)) => {
                    let v = c.post("/api/cache/prune", &serde_json::json!({ "all": all, "origin": origin("cache prune") })).await?;
                    c.wait_job(v["job"].as_u64().unwrap_or_default(), std::time::Duration::from_secs(24 * 3600)).await?["result"].take()
                }
                (Some(CacheCmd::Prune { all }), None) => {
                    let (state, all) = (open(&cli)?, *all);
                    serde_json::to_value(tokio::task::spawn_blocking(move || kuma_daemon::cache::prune(&state, all, &|_, m| eprintln!("{m}"))).await??)?
                }
            };
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Cmd::Compile { sequence, bake } => {
            use kuma_daemon::jobs::{self, OverlayScope};
            let state = open(&cli)?;
            let project = state.project.read().unwrap().clone();
            let mut opts = jobs::compile_options(&state);
            opts.sequence = sequence.clone();
            let root = opts.sequence.as_deref().unwrap_or(&project.master);
            // Overlays as the render would have them: every bake the cache holds, and with
            // `--bake` the rest, so the graph printed is the one that would render.
            opts.bakes = if *bake {
                jobs::bake_for(&state, &project, root, OverlayScope::All, None, &|_, m| eprintln!("kuma: {m}"), None)?.0
            } else {
                let (bakes, missing) = jobs::cached_bakes(&state, &project, root);
                if !missing.is_empty() {
                    eprintln!("kuma: left out {} overlay clip(s) not baked yet ({}); `--bake` bakes them", missing.len(), missing.join(", "));
                }
                bakes
            };
            print!("{}", jobs::compile_xml(&project, &opts)?);
        }
        Cmd::Validate => {
            let state = open(&cli)?;
            let project = state.project.read().unwrap().clone();
            let issues = state.validate(&project);
            println!("{}", serde_json::to_string_pretty(&issues)?);
            if kuma_core::validate::has_errors(&issues) {
                std::process::exit(1);
            }
        }
        Cmd::Canonical { file } => {
            // A document, not the project: no repository, no daemon, nothing loaded.
            let text = if file.as_os_str() == "-" { std::io::read_to_string(std::io::stdin())? } else { std::fs::read_to_string(file)? };
            println!("{}", kuma_core::canonical(&text).map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?);
        }
        Cmd::Diff { file, keep, base } => {
            // The file the daemon saves on every edit: no daemon needed, none disturbed.
            let live = kuma_core::parse_project(&std::fs::read_to_string(&cli.project)?)?;
            let text = if file.as_os_str() == "-" { std::io::read_to_string(std::io::stdin())? } else { std::fs::read_to_string(file)? };
            let base_text = base.as_ref().map(std::fs::read_to_string).transpose()?;
            let out = kuma_core::diff(&live, base_text.as_deref(), &text, *keep).map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?;
            println!("{}", serde_json::to_string_pretty(&out.patch)?);
            eprintln!("kuma: {} ops against revision {}", out.patch.0.len(), live.revision);
            report_diff(&out.removed, &out.kept, out.lost_markers, "`--base <last applied document>`");
        }
        Cmd::Wait { id } => {
            let url = running_daemon(&cli).await.ok_or_else(|| anyhow::anyhow!("no daemon serves {} at {}: jobs live in the daemon", cli.project.display(), cli.bind))?;
            let j = follow(&kuma_mcp::client::Client::new(&url), *id).await?;
            println!("{}", serde_json::to_string_pretty(&j)?);
            anyhow::ensure!(j["state"] == "done", "job {id} was {}{}", j["state"], j["message"].as_str().map(|m| format!(": {m}")).unwrap_or_default());
        }
        Cmd::Apply { file, keep, exact, dry_run, note, answers } => {
            let path = absolute(file)?.to_string_lossy().into_owned();
            let origin = origin(note.as_deref().unwrap_or("apply"));
            let req = kuma_daemon::plans::PlanRequest { path, keep: *keep, exact: *exact, dry_run: *dry_run, origin: Some(origin), answers: answers.clone() };
            let out = if let Some(url) = running_daemon(&cli).await {
                kuma_mcp::client::Client::new(&url).post("/api/project/plan", &serde_json::to_value(&req)?).await?
            } else {
                let state = open(&cli)?;
                let applied = kuma_daemon::plans::apply(&state, &req).map_err(|e| match e.downcast_ref::<kuma_core::EditError>() {
                    // The daemon's 422 lists the issues; in-process, say them too.
                    Some(kuma_core::EditError::Invalid(issues)) => anyhow::anyhow!("validation failed:\n{}", issues.iter().map(|i| format!("  {:?} {}: {}", i.severity, i.path, i.message)).collect::<Vec<_>>().join("\n")),
                    _ => e,
                })?;
                serde_json::to_value(applied)?
            };
            let strings = |k: &str| out[k].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect::<Vec<_>>();
            eprintln!(
                "kuma: {} ops{}, revision {} (diffed against {})",
                out["ops"],
                if out["applied"] == true { " applied" } else if *dry_run { " (dry run)" } else { "" },
                out["revision"],
                if out["base"] == "last-applied" { "the plan last applied" } else { "nothing: the project becomes the plan" }
            );
            report_diff(&strings("removed"), &strings("kept"), out["lost_markers"].as_u64().unwrap_or(0) as usize, "leaving out `--exact`");
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Cmd::NewOverlay { id, name, description, blueprint } => {
            let state = open(&cli)?;
            let dir = if *blueprint { state.config.user_blueprint_dir() } else { state.config.overlays_dir() };
            let out = kuma_overlay::new_overlay(&dir, id, name.as_deref().unwrap_or(""), description.as_deref().unwrap_or("")).map_err(anyhow::Error::msg)?;
            println!("{}", out.display());
            let report = kuma_daemon::overlays::lint(&state, &out)?;
            for line in report.lines() {
                println!("  {line}");
            }
            if !*blueprint {
                println!("add it to the bin with `kuma import-overlay overlays/{id}` once it is ready");
            }
        }
        Cmd::ImportOverlay { path, id } => {
            // Absolute and through the daemon when one runs, as `add-media` does.
            let path = absolute(Path::new(path))?.to_string_lossy().into_owned();
            let (id, rev) = if let Some(url) = running_daemon(&cli).await {
                let body = serde_json::json!({ "path": path, "id": id, "origin": origin("import overlay") });
                let v = kuma_mcp::client::Client::new(&url).post("/api/overlays/import", &body).await?;
                (v["id"].as_str().unwrap_or_default().to_string(), v["revision"].as_u64().unwrap_or_default())
            } else {
                let state = open(&cli)?;
                let (id, rev, _) = kuma_daemon::overlays::import_overlay(&state, &path, kuma_daemon::overlays::Import { id: id.clone(), ..Default::default() }, None, "cli")?;
                (id, rev)
            };
            println!("added bin entry `{id}` (revision {rev})");
        }
        Cmd::Lint { targets } => {
            let state = open(&cli)?;
            // With no targets: every blueprint and every folder the bin uses.
            let targets: Vec<String> = if targets.is_empty() {
                let blueprints = state.blueprints.read().unwrap().loaded.keys().cloned().collect::<Vec<_>>();
                let folders: Vec<String> = state.project.read().unwrap().overlay_folders().into_iter().map(str::to_string).collect();
                blueprints.into_iter().chain(folders).collect()
            } else {
                targets.clone()
            };
            let mut errors = 0;
            for target in targets {
                let folder = state.config.project_root().join(&target).join(kuma_core::manifest::MANIFEST).is_file();
                let report = if folder { kuma_daemon::overlays::lint_overlay(&state, &target)? } else { kuma_daemon::overlays::lint_blueprint(&state, &target)? };
                errors += report.errors();
                let status = if report.ok() { "ok" } else { "FAILED" };
                println!("{target}: {status} ({} error(s), {} warning(s))", report.errors(), report.warnings());
                for line in report.lines() {
                    println!("  {line}");
                }
                if let Some(why) = &report.renderer_skipped {
                    println!("  (hyperframes' own linter did not run: {why})");
                }
            }
            if errors > 0 {
                std::process::exit(1);
            }
        }
        Cmd::Thumbs { blueprints } => {
            let state = open(&cli)?;
            let all = state.blueprints.read().unwrap().loaded.clone();
            let empty = serde_json::Map::new();
            for (id, (dir, manifest)) in all.iter().filter(|(id, _)| blueprints.is_empty() || blueprints.contains(id)) {
                let out = dir.join("thumb.png");
                state.baker.thumbnail(dir, manifest, &empty, &out).map_err(|e| anyhow::anyhow!("{id}: {e}"))?;
                println!("{id:16} {}", out.display());
            }
        }
        Cmd::DesignSystem { id, force } => {
            let state = open(&cli)?;
            let Some(id) = id else {
                let listed = kuma_daemon::libraries::design_systems(&state);
                let all = listed["design_systems"].as_array().cloned().unwrap_or_default();
                if all.is_empty() {
                    println!("no design systems in this project's libraries — write one under `<library>/design-systems/<id>/` (`DESIGN.md` + `tokens.css`), or use a library that has one (`kuma library add`)");
                }
                for d in all {
                    let here = if d["this_project"] == true { "  (this project's)" } else { "" };
                    println!("{}\t{}{here}", d["id"].as_str().unwrap_or_default(), d["title"].as_str().unwrap_or_default());
                }
                return Ok(());
            };
            let out = kuma_daemon::libraries::apply_design_system(&state, id, *force)?;
            println!("{} → {}", out["title"].as_str().unwrap_or_default(), out["path"].as_str().unwrap_or_default());
            println!("The agent reads `design-system/DESIGN.md`; overlays copy the `:root` block from `tokens.css`.");
        }
        Cmd::Library { action: Some(action), .. } => {
            // Through the daemon serving the project when one does, else the project is opened here.
            let daemon = running_daemon(&cli).await.map(|url| kuma_mcp::client::Client::new(&url));
            let edit = |route: &'static str, path: PathBuf, what: &str| (route, serde_json::json!({ "path": path, "origin": origin(what) }));
            let (route, body) = match action {
                LibraryCmd::List => {
                    let listed = match &daemon {
                        Some(c) => c.get("/api/libraries").await?["libraries"].take(),
                        None => serde_json::to_value(open(&cli)?.library_infos())?,
                    };
                    for l in listed.as_array().into_iter().flatten() {
                        let missing = if l["missing"] == true { "  (missing)" } else { "" };
                        println!("{:<8} {}{missing}", l["source"].as_str().unwrap_or_default(), l["path"].as_str().unwrap_or_default());
                    }
                    return Ok(());
                }
                LibraryCmd::Add { path } => edit("/api/libraries", absolute(path)?, "library add"),
                // A path to the folder, or the name the project gives it.
                LibraryCmd::Remove { path } => edit("/api/libraries/remove", if path.exists() { absolute(path)? } else { path.clone() }, "library remove"),
            };
            let (path, origin) = (body["path"].as_str().unwrap_or_default().to_string(), body["origin"].as_str().unwrap_or_default());
            let revision = match &daemon {
                Some(c) => c.post(route, &body).await?["revision"].as_u64(),
                None if matches!(action, LibraryCmd::Add { .. }) => kuma_daemon::libraries::add(&*open(&cli)?, Path::new(&path), origin)?.1,
                None => Some(kuma_daemon::libraries::remove(&*open(&cli)?, &path, origin)?),
            };
            match (revision, action) {
                (None, _) => println!("{path} is already one of this project's libraries"),
                (Some(rev), LibraryCmd::Add { .. }) => println!("added {path} (revision {rev})"),
                (Some(rev), _) => println!("removed {path} (revision {rev})"),
            }
        }
        Cmd::Library { force, action: None } => {
            let src = repo_root(&cli)?.join("library");
            let dst = user_library();
            let n = install_library(&src, &dst, *force)?;
            println!("installed {n} entries into {}", dst.display());
        }
        Cmd::AddMedia { paths, id, parent, recursive } => {
            // The daemon owns the project while it runs: route the edit through it rather
            // than writing the file underneath it.
            let paths = paths.iter().map(|p| absolute(p)).collect::<anyhow::Result<Vec<_>>>()?;
            let v = if let Some(url) = running_daemon(&cli).await {
                let body = serde_json::json!({ "paths": paths, "id": id, "parent": parent, "recursive": recursive, "origin": origin("add media") });
                kuma_mcp::client::Client::new(&url).post("/api/bin", &body).await?
            } else {
                let state = open(&cli)?;
                let how = kuma_daemon::media::AddHow { id: id.clone(), parent: parent.clone(), recursive: *recursive, files_only: false };
                serde_json::to_value(kuma_daemon::media::add(&state, &paths, how, None, "cli")?)?
            };
            for s in v["skipped"].as_array().into_iter().flatten() {
                eprintln!("skipped {}: {}", s["path"].as_str().unwrap_or_default(), s["reason"].as_str().unwrap_or_default());
            }
            let ids: Vec<&str> = v["ids"].as_array().into_iter().flatten().filter_map(|i| i.as_str()).collect();
            let rev = v["revision"].as_u64().unwrap_or_default();
            match ids.as_slice() {
                [id] => println!("added bin entry `{id}` (revision {rev})"),
                ids => println!("added {} bin entries: {} (revision {rev})", ids.len(), ids.join(", ")),
            }
        }
        Cmd::Reprobe { bins } => {
            let bins = (!bins.is_empty()).then(|| bins.clone());
            let v = if let Some(url) = running_daemon(&cli).await {
                let body = serde_json::json!({ "bins": bins, "origin": origin("reprobe") });
                kuma_mcp::client::Client::new(&url).post("/api/bin/reprobe", &body).await?
            } else {
                let state = open(&cli)?;
                serde_json::to_value(kuma_daemon::media::reprobe(&state, bins.as_deref(), None, "cli")?)?
            };
            for c in v["changed"].as_array().into_iter().flatten() {
                for (field, change) in c["changes"].as_object().into_iter().flatten() {
                    println!("{}: {field} {} → {}", c["id"].as_str().unwrap_or_default(), change["from"], change["to"]);
                }
            }
            for f in v["failed"].as_array().into_iter().flatten() {
                eprintln!("{}: not probed: {}", f["id"].as_str().unwrap_or_default(), f["reason"].as_str().unwrap_or_default());
            }
            let changed = v["changed"].as_array().map_or(0, Vec::len);
            let unchanged = v["unchanged"].as_array().map_or(0, Vec::len);
            println!("{changed} changed, {unchanged} unchanged (revision {})", v["revision"]);
        }
        Cmd::Unused => {
            let state = open(&cli)?;
            let project = state.project.read().unwrap().clone();
            println!("{}", serde_json::to_string_pretty(&kuma_daemon::media::unused(&project))?);
        }
        Cmd::Transcribe { bin, clip, id, replace, language, max_chars, model, split, no_snap } => {
            let options = kuma_overlay::TranscribeOptions { language: language.clone(), max_chars: Some(*max_chars), model: model.clone(), snap: no_snap.then_some(false), ..Default::default() };
            let body = serde_json::json!({ "bin": bin, "clip": clip, "id": id, "replace": replace, "split": split, "language": options.language, "max_chars": options.max_chars, "model": options.model, "snap": options.snap });
            let out = match on_daemon(&cli, "/api/transcribe", "transcribe", body).await? {
                Some(out) => out,
                None => {
                    let state = open(&cli)?;
                    let req = kuma_daemon::jobs::TranscribeRequest { bin: bin.clone(), clip: clip.clone(), id: id.clone(), replace: *replace, split: *split, options, origin: origin("transcribe") };
                    tokio::task::spawn_blocking(move || kuma_daemon::jobs::transcribe(&state, &req, &|p, m| eprintln!("[{p:3}%] {m}"))).await??
                }
            };
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Cmd::McpConfig { print } => {
            let path = absolute(&cli.project)?;
            let json = mcp_config_json(&path, &repo_root(&cli)?)?;
            if *print {
                println!("{json}");
            } else {
                let out = path.parent().unwrap().join(".mcp.json");
                write_mcp_config(&out, &json)?;
                println!("wrote {}", out.display());
                println!("wrote {}", skill::install(path.parent().unwrap())?.display());
            }
        }
        Cmd::Init { width, height, fps, no_mcp } => {
            let path = absolute(&cli.project)?;
            anyhow::ensure!(!path.exists(), "{} already exists", path.display());
            // Accepts `30`, `29.97`, `30000/1001` or `{"num":30000,"den":1001}`.
            let fps = if fps.contains('/') {
                kuma_core::Fps::parse_ratio(fps).ok_or_else(|| anyhow::anyhow!("bad frame rate {fps:?}"))?
            } else {
                serde_json::from_str::<kuma_core::Fps>(fps)?
            };
            let p = kuma_core::Project::new_default(kuma_core::Project::name_from_path(&path), *width, *height, fps);
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(&path, kuma_core::project_text(&p)?)?;
            println!("created {}", path.display());
            let library = user_library();
            if !library.join("blueprints").is_dir() {
                println!("note: no blueprints at {} — run `kuma library` to install the starter set", library.display());
            }
            if !*no_mcp {
                match repo_root(&cli) {
                    Ok(repo) => {
                        let path = absolute(&path)?;
                        let out = path.parent().unwrap().join(".mcp.json");
                        write_mcp_config(&out, &mcp_config_json(&path, &repo)?)?;
                        println!("wrote {} — run `claude` in this directory to use the kuma MCP server", out.display());
                    }
                    Err(e) => eprintln!("note: {e}; skipping .mcp.json (run `kuma mcp-config` later)"),
                }
                println!("wrote {} — the agent skill for making a video with kuma", skill::install(path.parent().unwrap())?.display());
            }
        }
    }
    Ok(())
}

async fn doctor(cli: &Cli) -> anyhow::Result<()> {
    let cfg = config(cli)?;
    let ok = |b: bool, yes: &str, no: &str| if b { yes.to_string() } else { format!("MISSING — {no}") };
    println!("binary        {} — version {VERSION}", std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default());
    println!("repo root     {} (from {})", cfg.repo_root.display(), repo_root_found(cli)?.from);
    println!("project       {} ({})", cfg.project_file.display(), if cfg.project_file.is_file() { "exists" } else { "will be created" });
    for d in cfg.blueprint_dirs() {
        let (loaded, errors) = kuma_core::OverlayManifest::load_all(&d);
        println!("blueprints    {} — {} loaded{}", d.display(), loaded.len(), if errors.is_empty() { String::new() } else { format!(", {} failed: {}", errors.len(), errors[0]) });
    }
    println!(
        "design system {}",
        cfg.project_design_system()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| format!("none in this project — `kuma design-system` lists {} installed", cfg.installed_design_systems().len()))
    );
    println!("ui            {}", ok(cfg.repo_root.join("ui/dist").is_dir(), "ui/dist", "cd ui && npm run build"));
    println!("engine        {}", ok(cfg.repo_root.join("engine/build/kuma-preview").is_file(), "engine/build/kuma-preview", "cmake -S engine -B engine/build && cmake --build engine/build -j"));
    println!("melt          {}", ok(kuma_mlt::melt::melt_available(), "ok", "apt install melt"));
    println!("ffprobe       {}", ok(kuma_overlay::media::ffprobe_available(), "ok", "apt install ffmpeg"));
    let baker = kuma_overlay::Baker::discover(&cfg.repo_root, cfg.bakes_dir());
    println!("hyperframes   {}", baker.available().map(|v| format!("{v} ({})", baker.hyperframes.display())).unwrap_or_else(|e| format!("MISSING — npm install at the repo root ({e})")));
    let stt = kuma_overlay::Transcriber::discover(&cfg.repo_root, user_library().join("models"));
    println!("whisper       {}", stt.available().map(|m| format!("{} with {}", stt.cli.display(), m.display())).unwrap_or_else(|e| format!("MISSING — {e}")));
    println!("whisper models {}", if stt.models().is_empty() { format!("none in {}", stt.model_dir.display()) } else { stt.models().join(", ") });
    println!("browser       {}", baker.browser.as_ref().map(|p| p.display().to_string()).unwrap_or("not set — hyperframes will download Chrome headless shell on first bake".into()));
    let display = std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some();
    println!("display       {}", if display { "yes" } else if kuma_daemon::preview::has_bin("xvfb-run") { "none; xvfb-run available" } else { "NONE and no xvfb-run — melt/engine will fail (apt install xvfb)" });
    let url = format!("http://{}", cfg.bind);
    match kuma_mcp::client::health(&url).await {
        Some(h) => println!("daemon        running at {url} for {}", h["project"].as_str().unwrap_or("?")),
        None if port_busy(cfg.bind) => println!("daemon        port {} is busy but not answering /api/health", cfg.bind),
        None => println!("daemon        not running (kuma serve, or kuma mcp starts one)"),
    }
    let others = tokio::task::spawn_blocking(kuma_daemon::running::notes).await?.into_iter().filter(|(_, r)| r.url != kuma_daemon::running::url_for(cfg.bind)).count();
    if others > 0 {
        println!("other daemons {others} on other ports — `kuma servers` lists them");
    }
    let mcp = cfg.project_root().join(".mcp.json");
    println!("mcp config    {}", if mcp.is_file() { mcp.display().to_string() } else { "none — run `kuma mcp-config`".into() });
    let skill_dir = skill::dir(&cfg.project_root());
    println!(
        "agent skill   {}",
        match skill::status(&cfg.project_root()) {
            "current" => skill_dir.display().to_string(),
            "stale" => format!("{} is from another kuma — run `kuma mcp-config` to refresh it", skill_dir.display()),
            _ => "none — run `kuma mcp-config`".into(),
        }
    );
    Ok(())
}

/// Copy `<src>/{blueprints,presets,design-systems,fonts,logs}` into the library, skipping
/// entries that already exist unless `force`. Returns the number of entries written.
fn install_library(src: &Path, dst: &Path, force: bool) -> anyhow::Result<usize> {
    let mut n = 0;
    for kind in ["blueprints", "presets", "design-systems", "fonts", "logs"] {
        let Ok(rd) = std::fs::read_dir(src.join(kind)) else { continue };
        for e in rd.flatten() {
            let target = dst.join(kind).join(e.file_name());
            let is_dir = e.path().is_dir();
            // `_vendor/` is kuma's runtime, not an asset of the user's: the blueprints just
            // installed need the one shipped with them, so it is always replaced.
            let runtime = kind == "blueprints" && e.file_name() == "_vendor";
            if target.exists() && !force && !runtime {
                // A font family already there takes the faces it lacks; anything else there
                // is left as it is, since it may be someone's edit.
                if kind == "fonts" && is_dir {
                    n += usize::from(kuma_daemon::add_missing(&e.path(), &target)? > 0);
                }
                continue;
            }
            if is_dir {
                kuma_daemon::copy_tree(&e.path(), &target)?;
            } else {
                std::fs::create_dir_all(target.parent().unwrap())?;
                std::fs::copy(e.path(), &target)?;
            }
            n += 1;
        }
    }
    Ok(n)
}

/// A project-scoped Claude Code MCP entry. Absolute paths, so it works even when `kuma`
/// is not on PATH and regardless of where `claude` resolves relative paths; `moved_project`
/// finds the project once its folder has moved.
fn mcp_config_json(project_file: &Path, repo_root: &Path) -> anyhow::Result<String> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let repo = repo_root.canonicalize().unwrap_or_else(|_| repo_root.to_path_buf());
    let v = serde_json::json!({
        "mcpServers": { "kuma": { "command": exe, "args": ["mcp", "--project", project_file], "env": { "KUMA_REPO": repo } } }
    });
    Ok(serde_json::to_string_pretty(&v)?)
}

/// Where a project whose folder was moved is now: `project` does not exist, the `.mcp.json`
/// of `cwd` or a folder above it gives that very path to the `kuma` server, and a file of the
/// same name sits beside it. Anything looser would be a guess at which project was meant.
fn moved_project(project: &Path, cwd: &Path) -> Option<PathBuf> {
    // A path that cannot be looked at is not one that is gone.
    if !matches!(project.try_exists(), Ok(false)) {
        return None;
    }
    let name = project.file_name()?;
    let names_it = |dir: &Path| {
        let config: Option<serde_json::Value> = std::fs::read_to_string(dir.join(".mcp.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
        config.as_ref().and_then(|c| c["mcpServers"]["kuma"]["args"].as_array()).is_some_and(|args| args.iter().filter_map(|a| a.as_str()).any(|a| Path::new(a.strip_prefix("--project=").unwrap_or(a)) == project))
    };
    cwd.ancestors().find(|dir| dir.join(name).is_file() && names_it(dir)).map(|dir| dir.join(name))
}

/// Write `.mcp.json`, merging into an existing file's `mcpServers` if there is one. A file
/// we cannot read or parse is left alone rather than overwritten.
fn write_mcp_config(out: &Path, json: &str) -> anyhow::Result<()> {
    let new: serde_json::Value = serde_json::from_str(json)?;
    let merged = match std::fs::read_to_string(out) {
        Ok(text) => {
            let bad = |what: &str| anyhow::anyhow!("{}: {what}; fix or delete it and rerun", out.display());
            let mut existing: serde_json::Value = serde_json::from_str(&text).map_err(|e| bad(&format!("not valid JSON ({e})")))?;
            let servers = existing.as_object_mut().ok_or_else(|| bad("top level is not an object"))?.entry("mcpServers").or_insert_with(|| serde_json::json!({}));
            servers.as_object_mut().ok_or_else(|| bad("`mcpServers` is not an object"))?.insert("kuma".into(), new["mcpServers"]["kuma"].clone());
            existing
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => new,
        Err(e) => anyhow::bail!("cannot read {}: {e}", out.display()),
    };
    std::fs::write(out, serde_json::to_string_pretty(&merged)?)?;
    Ok(())
}

/// One running daemon as `kuma servers` reports it.
#[derive(serde::Serialize)]
struct Server {
    url: String,
    project: PathBuf,
    /// Absent for a daemon found on `--bind` that left no note (a kuma from before notes).
    pid: Option<u32>,
    started: Option<u64>,
    revision: Option<u64>,
    /// False when something holds the port but `/api/health` did not answer in time.
    answering: bool,
}

/// `kuma servers`: every daemon's note that still has something on its port, asked what it
/// serves — all at once, so a busy one costs one timeout rather than one each. A note whose
/// address answers for another project is a daemon that was killed, its port since reused:
/// its note is deleted. One that does not answer is listed as such and kept, since a busy
/// daemon is still a daemon. A daemon on `--bind` with no note is listed too.
async fn servers(cli: &Cli, as_json: bool) -> anyhow::Result<()> {
    let notes = tokio::task::spawn_blocking(kuma_daemon::running::notes).await?;
    // Every probe is spawned before any is awaited, so they run at once.
    let probes: Vec<_> = notes.iter().map(|(_, n)| { let url = n.url.clone(); tokio::spawn(async move { kuma_mcp::client::health(&url).await }) }).collect();
    let mut found: Vec<Server> = Vec::new();
    for ((file, note), probe) in notes.into_iter().zip(probes) {
        let health = probe.await?;
        // Both sides are the daemon's own `project_file`, so they are compared as written:
        // canonicalizing one would fail for a file renamed while it is served.
        if health.as_ref().is_some_and(|h| h["project"].as_str() != note.project.to_str()) {
            let _ = std::fs::remove_file(&file);
            continue;
        }
        let revision = health.as_ref().and_then(|h| h["revision"].as_u64());
        found.push(Server { url: note.url, project: note.project, pid: Some(note.pid), started: Some(note.started), revision, answering: health.is_some() });
    }
    let url = kuma_daemon::running::url_for(cli.bind);
    if !found.iter().any(|s| s.url == url) {
        if let Some(h) = kuma_mcp::client::health(&url).await {
            let project = PathBuf::from(h["project"].as_str().unwrap_or("?"));
            found.push(Server { url, project, pid: None, started: None, revision: h["revision"].as_u64(), answering: true });
        }
    }
    if as_json {
        println!("{}", serde_json::to_string_pretty(&found)?);
        return Ok(());
    }
    if found.is_empty() {
        println!("no kuma daemon is running (kuma serve -p <project>, or open one in the app)");
        return Ok(());
    }
    let now = kuma_daemon::history::now_ms() / 1000;
    let width = found.iter().map(|s| s.url.len()).max().unwrap_or(0);
    for s in &found {
        let about: Vec<String> = [s.pid.map(|p| format!("pid {p}")), s.started.map(|t| format!("up {}", since(now.saturating_sub(t)))), (!s.answering).then(|| "not answering".into())].into_iter().flatten().collect();
        let about = if about.is_empty() { String::new() } else { format!("  ({})", about.join(", ")) };
        println!("{:width$}  {}{about}", s.url, s.project.display());
    }
    Ok(())
}

/// `secs` as the largest unit that fits: `40s`, `12m`, `3h`, `2d`.
fn since(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

/// Decide which daemon the MCP server talks to:
/// 1. a running daemon on `--bind` that serves *this* project → use it;
/// 2. a daemon noted as serving it on any other port (the desktop app's second and later
///    windows, another `kuma mcp`'s private one) → use it, rather than be a second writer;
/// 3. a daemon serving another project, a busy port, or a lost bind race → a private
///    daemon on a free port;
/// 4. nothing there → start our own on `--bind`.
async fn resolve_daemon(cli: &Cli) -> anyhow::Result<(String, Option<String>)> {
    let mut cfg = config(cli)?;
    let url = format!("http://{}", cfg.bind);
    let wanted = cfg.project_file.clone();
    let on_bind = kuma_mcp::client::health(&url).await;
    if let Some(h) = on_bind.as_ref().filter(|h| serves(h, &wanted)) {
        return Ok((url.clone(), stale(h, &url)));
    }
    if let Some((theirs, h)) = noted_daemon(&wanted, &kuma_daemon::running::url_for(cfg.bind)).await {
        return Ok((theirs.clone(), stale(&h, &theirs)));
    }
    let note = match on_bind {
        Some(h) => {
            let theirs = h["project"].as_str().unwrap_or("?");
            format!("This MCP server is connected to a PRIVATE daemon for {} because the daemon at {url} (the one behind the browser UI) serves a different project, {theirs}. Edits here will not show in that UI. To unify: run `kuma mcp-config --project {theirs}` and reconnect, or restart `kuma serve -p {}`.", wanted.display(), wanted.display())
        }
        None if port_busy(cfg.bind) => format!("Port {} is busy but not a kuma daemon; this MCP server started a private daemon for {}.", cfg.bind, wanted.display()),
        None => {
            // The project file is loaded before the bind: report its errors as such.
            match kuma_daemon::serve(cfg.clone()).await {
                Ok((_state, addr)) => return Ok((format!("http://{addr}"), None)),
                Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::AddrInUse) => {
                    // Two `kuma mcp` starting at once (two Claude Code windows): join the
                    // winner once it answers, which can take a moment after the bind.
                    for _ in 0..10 {
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                        if let Some(h) = kuma_mcp::client::health(&url).await {
                            if serves(&h, &wanted) {
                                return Ok((url.clone(), stale(&h, &url)));
                            }
                            break;
                        }
                    }
                    format!("Port {} could not be bound; this MCP server started a private daemon for {}.", cfg.bind, wanted.display())
                }
                Err(e) => return Err(e),
            }
        }
    };
    tracing::warn!("{note}");
    cfg.bind = "127.0.0.1:0".parse().unwrap();
    let (_state, addr) = kuma_daemon::serve(cfg).await.map_err(|e| anyhow::anyhow!("starting private daemon: {e:#}"))?;
    Ok((format!("http://{addr}"), Some(format!("{note} Its own UI is at http://{addr}."))))
}

/// The daemon serving `project` on some address other than `skip`, found by the note it
/// left (`kuma servers` reads the same ones), with its `/api/health`. Only notes naming
/// this project are asked, all at once, oldest first; the answer decides, since a note is a
/// claim and its port may have been reused.
async fn noted_daemon(project: &Path, skip: &str) -> Option<(String, serde_json::Value)> {
    let notes = tokio::task::spawn_blocking(kuma_daemon::running::notes).await.ok()?;
    let probes: Vec<_> = notes
        .into_iter()
        .filter(|(_, n)| n.url != skip && n.project.canonicalize().is_ok_and(|p| p == project))
        .map(|(_, n)| tokio::spawn(async move { let h = kuma_mcp::client::health(&n.url).await; (n.url, h) }))
        .collect();
    for probe in probes {
        if let Ok((url, Some(h))) = probe.await {
            if serves(&h, project) {
                return Some((url, h));
            }
        }
    }
    None
}

/// The note for an agent when the daemon this MCP server attaches to was started by another
/// build of kuma: its tools may call routes that daemon lacks. None when the builds agree.
fn stale(health: &serde_json::Value, url: &str) -> Option<String> {
    let theirs = health["build"].as_str();
    (theirs != Some(VERSION)).then(|| {
        let theirs = theirs.map_or("an older kuma".to_string(), |b| format!("kuma {b}"));
        let note = format!("The daemon at {url} runs {theirs}, this MCP server kuma {VERSION}: a tool may fail with \"no such route\". Restart that daemon (the editor window, or `kuma serve`) to run this build.");
        tracing::warn!("{note}");
        note
    })
}

fn port_busy(addr: SocketAddr) -> bool {
    std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(500)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Attaching to a daemon another build started is said, so a tool failing for a route
    /// that daemon lacks is not a mystery; one from before builds were reported is older.
    #[test]
    fn a_daemon_of_another_build_is_noted() {
        let url = "http://127.0.0.1:7455";
        assert_eq!(stale(&serde_json::json!({ "build": VERSION }), url), None);
        let other = stale(&serde_json::json!({ "build": "0.1.0 (abc)" }), url).unwrap();
        assert!(other.contains("kuma 0.1.0 (abc)") && other.contains(VERSION), "{other}");
        assert!(stale(&serde_json::json!({}), url).unwrap().contains("an older kuma"));
    }

    /// The desktop app put this project on a spare port (a second window): `kuma mcp` finds
    /// its note and joins it, whether `--bind` holds another project's daemon or nothing,
    /// and starts no daemon of its own — two would be two writers on one file.
    #[tokio::test]
    async fn mcp_joins_a_daemon_noted_on_another_port() {
        let tmp = tempfile::tempdir().unwrap();
        let notes = tmp.path().join("daemons");
        std::env::set_var("KUMA_DAEMONS_DIR", &notes);
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cli = |project: &Path, bind: &str, cmd: &str| {
            Cli::try_parse_from(["kuma", "--project", &project.to_string_lossy(), "--repo", &repo.to_string_lossy(), "--bind", bind, cmd]).unwrap()
        };
        let project = |name: &str| {
            let p = tmp.path().join(format!("{name}.kuma.json"));
            let doc = kuma_core::Project::new_default(name, 1920, 1080, kuma_core::Fps::default());
            std::fs::write(&p, serde_json::to_vec(&doc).unwrap()).unwrap();
            p
        };
        let (mine, other) = (project("mine"), project("other"));
        let (_app, app) = kuma_daemon::serve(config(&cli(&mine, "127.0.0.1:0", "serve")).unwrap()).await.unwrap();
        let (_bound, bound) = kuma_daemon::serve(config(&cli(&other, "127.0.0.1:0", "serve")).unwrap()).await.unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();

        for bind in [bound, free] {
            let (url, note) = resolve_daemon(&cli(&mine, &bind.to_string(), "mcp")).await.unwrap();
            assert_eq!(url, format!("http://{app}"), "--bind {bind}");
            assert_eq!(note, None, "the same build, and no private daemon to explain");
        }
        let noted = std::fs::read_dir(&notes).unwrap().count();
        std::env::remove_var("KUMA_DAEMONS_DIR");
        assert_eq!(noted, 2, "no daemon was started besides the app's and the one on --bind");
        assert!(std::net::TcpStream::connect(free).is_err(), "nothing took the free --bind");
    }

    /// A moved folder's `.mcp.json` names where the project was: the project beside it is the
    /// one meant, from any folder under it — and nothing less certain is ever opened.
    #[test]
    fn a_moved_project_is_found_beside_the_config_that_names_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (tmp.path().join("old"), tmp.path().join("new"));
        std::fs::create_dir_all(old.join("media")).unwrap();
        let was = old.join("trip.kuma.json");
        std::fs::write(&was, "{}").unwrap();
        write_mcp_config(&old.join(".mcp.json"), &mcp_config_json(&was, tmp.path()).unwrap()).unwrap();
        assert_eq!(moved_project(&was, &old), None, "it is where it was");

        std::fs::rename(&old, &new).unwrap();
        let is = new.join("trip.kuma.json");
        assert_eq!(moved_project(&was, &new), Some(is.clone()));
        assert_eq!(moved_project(&was, &new.join("media")), Some(is.clone()));
        assert_eq!(moved_project(&was, tmp.path()), None, "no config here");
        assert_eq!(moved_project(&tmp.path().join("other/trip.kuma.json"), &new), None, "the config names another path");
        std::fs::rename(&is, new.join("renamed.kuma.json")).unwrap();
        assert_eq!(moved_project(&was, &new), None, "no file of that name");
    }

    #[test]
    fn uptime_reads_in_one_unit() {
        assert_eq!([since(5), since(61), since(7200), since(3 * 86400)], ["5s", "1m", "2h", "3d"]);
    }

    /// `--no-overlays` is the MCP tool's `overlays: false`: footage only, nothing baked.
    #[test]
    fn sample_can_leave_the_overlays_out() {
        let Cmd::Sample { no_overlays, .. } = Cli::try_parse_from(["kuma", "sample", "1.5", "--no-overlays"]).unwrap().cmd else { panic!("a sample") };
        assert!(no_overlays);
        let Cmd::Sample { no_overlays, .. } = Cli::try_parse_from(["kuma", "sample", "1.5"]).unwrap().cmd else { panic!("a sample") };
        assert!(!no_overlays, "overlays are in by default");
        assert!(Cli::try_parse_from(["kuma", "sample", "--overlay", "title", "--no-overlays"]).is_err(), "an overlay without overlays is a picture of the backdrop");
    }
}
