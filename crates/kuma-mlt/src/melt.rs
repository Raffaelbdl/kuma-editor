//! Driving `melt` as a subprocess. Wraps in `xvfb-run` when there is no display, because
//! MLT's Qt module (qtblend, qtcrop) refuses to load without X11.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::presets::{ExportPreset, Tuning};

#[derive(Debug, thiserror::Error)]
pub enum MeltError {
    #[error("melt not found on PATH (install the `melt` package)")]
    NotFound,
    #[error("melt failed (exit {code:?}): {stderr}")]
    Failed { code: Option<i32>, stderr: String },
    #[error("melt started {STARTS} times without rendering a frame, and wrote nothing")]
    NeverStarted,
    #[error("cancelled")]
    Cancelled,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct RenderJob {
    pub mlt_file: PathBuf,
    pub output: PathBuf,
    pub preset: &'static ExportPreset,
    /// Optional frame range (inclusive) to render.
    pub range: Option<(i64, i64)>,
    /// What this render changes of the preset.
    pub tuning: Tuning,
    /// Consumer properties after the preset's, which they override.
    pub extra: Vec<(String, String)>,
}

/// How many things at once `var` asks for, else half the hardware threads, at most eight:
/// frames of a render (`KUMA_RENDER_THREADS`) and overlay bakes (`KUMA_BAKE_JOBS`), measured
/// in *Bake and render speed* (`docs/decisions.md`).
pub fn threads_from_env(var: &str) -> usize {
    std::env::var(var)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 8))
        .max(1)
}

/// Frames a render builds at once when its tuning does not say.
pub fn render_threads() -> usize {
    threads_from_env("KUMA_RENDER_THREADS")
}

#[derive(Debug, Clone, Copy)]
pub struct RenderProgress {
    pub frame: i64,
    pub percent: u8,
}

pub fn melt_available() -> bool {
    Command::new("melt").arg("-version").output().map(|o| o.status.success()).unwrap_or(false)
}

/// `melt`, wrapped in `xvfb-run -a` when there is no display.
fn melt_command() -> Command {
    let headless = std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none();
    let mut cmd = if headless {
        let mut c = Command::new("xvfb-run");
        c.arg("-a").arg("melt");
        c
    } else {
        Command::new("melt")
    };
    cmd.env("LC_NUMERIC", "C");
    cmd
}

fn command(job: &RenderJob) -> Command {
    let mut args: Vec<String> = Vec::new();
    // Not `-silent`: melt 7.22 takes it to mean no `-progress` lines either, and a render
    // then sits at "rendering with melt" until it is done.
    args.push("-progress".into());
    args.push(job.mlt_file.to_string_lossy().into_owned());
    if let Some((in_, out)) = job.range {
        args.push(format!("in={in_}"));
        args.push(format!("out={out}"));
    }
    args.push("-consumer".into());
    args.push(format!("avformat:{}", job.output.to_string_lossy()));
    // Several frames at once, never dropping one (`real_time` below zero).
    args.push(format!("real_time=-{}", job.tuning.threads.unwrap_or_else(render_threads)));
    // MLT mixes in float but hands the mix over as 16-bit unless told, and does so between a
    // master's gain and its limiter: what the gain took over full scale was clipped there.
    args.push("mlt_audio_format=f32le".into());
    args.extend(job.preset.tuned(&job.tuning).map(|(k, v)| format!("{k}={v}")));
    // Later keys win on melt's command line.
    args.extend(job.extra.iter().map(|(k, v)| format!("{k}={v}")));
    let mut cmd = melt_command();
    cmd.args(&args);
    cmd
}

/// Encode five black frames with `preset`, all its properties, at a small progressive size:
/// whether this machine can render with it, or the encoder's own reason why not. melt
/// reports a failure by crashing, so the reason is read from its stderr: the last line
/// naming the codec (`[h264_nvenc @ 0x…] … CUDA_ERROR_NO_DEVICE …`).
pub fn try_preset(preset: &ExportPreset) -> Result<(), String> {
    let out = std::env::temp_dir().join(format!("kuma-try-{}-{}.{}", std::process::id(), preset.id, preset.extension));
    // Progressive, as every kuma profile is: NVENC refuses melt's default, interlaced PAL.
    let mut args: Vec<String> = ["-silent", "-profile", "atsc_720p_25", "color:black", "in=0", "out=4", "-consumer"].map(String::from).to_vec();
    args.push(format!("avformat:{}", out.to_string_lossy()));
    args.extend(preset.properties.iter().map(|(k, v)| format!("{k}={v}")));
    args.push("an=1".into());
    let run = run_args(&args, &out);
    let _ = std::fs::remove_file(&out);
    let (code, stderr) = run.map_err(|e| format!("melt could not run: {e}"))?;
    if code == Some(0) {
        return Ok(());
    }
    let codec = preset.properties.iter().find(|(k, _)| *k == "vcodec").map_or("", |(_, v)| v);
    let said = stderr.iter().rfind(|l| !codec.is_empty() && l.contains(codec)).map(|l| l.split_once("] ").map_or(l.as_str(), |(_, rest)| rest).trim().to_string());
    Err(said.unwrap_or_else(|| format!("a test encode failed ({})", code.map_or("killed by a signal".to_string(), |c| format!("exit {c}")))))
}

/// Render synchronously, reporting progress lines as they arrive. Setting `cancel` stops
/// melt and returns [`MeltError::Cancelled`]; the partial output is the caller's to remove.
pub fn render(job: &RenderJob, cancel: &AtomicBool, mut on_progress: impl FnMut(RenderProgress)) -> Result<(), MeltError> {
    if !melt_available() {
        return Err(MeltError::NotFound);
    }
    if let Some(parent) = job.output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Keep the last lines of diagnostics for the error message.
    let mut tail: VecDeque<String> = VecDeque::new();
    let code = run_melt(|| command(job), &job.output, cancel, |line| {
        if let Some(p) = parse_progress(line) {
            on_progress(p);
        } else {
            tail.push_back(line.to_string());
            if tail.len() > 100 {
                tail.pop_front();
            }
        }
    })?;
    if code != Some(0) {
        return Err(MeltError::Failed { code, stderr: tail.into_iter().collect::<Vec<_>>().join("\n") });
    }
    Ok(())
}

/// How many times [`run_melt`] starts melt before it gives up.
const STARTS: usize = 5;

/// How many looks in a row, [`TICK`] apart, must find melt's output abandoned before it is:
/// the file is there a moment before melt holds it open.
const ABANDONED_LOOKS: u32 = 5;

const TICK: Duration = Duration::from_millis(100);

/// Run the melt `make` builds, which writes `output`, and start it again when it lost MLT's
/// start-up race: every melt that encodes goes through here.
///
/// MLT 7's avformat consumer creates its thread and only then sets `running`, which the
/// thread reads before its first frame. A melt whose main thread loses the processor in
/// between encodes nothing: the thread closes the file it had just created and ends, and
/// melt either waits for it forever or exits 0 (*melt's start-up race*,
/// `docs/decisions.md`). Both leave what nothing else does, an empty output nobody holds
/// open and no frame counted, so no working render is ever restarted, however slow.
fn run_melt(make: impl Fn() -> Command, output: &Path, cancel: &AtomicBool, mut on_line: impl FnMut(&str)) -> Result<Option<i32>, MeltError> {
    let empty = || std::fs::metadata(output).ok().filter(|m| m.is_file() && m.len() == 0);
    for _ in 0..STARTS {
        // An empty file from before melt (a caller's temporary) would pass for one it left.
        if empty().is_some() {
            std::fs::remove_file(std::fs::canonicalize(output)?)?;
        }
        let rendering = AtomicBool::new(false);
        let mut looks = 0;
        let abandoned = |pid: u32| {
            let left = !rendering.load(Ordering::SeqCst) && empty().is_some_and(|file| holds_open(pid, &file) == Some(false));
            looks = if left { looks + 1 } else { 0 };
            looks >= ABANDONED_LOOKS
        };
        let code = run_watched(make(), Stdio::null(), cancel, abandoned, |line| {
            if parse_progress(line).is_some() {
                rendering.store(true, Ordering::SeqCst);
            }
            on_line(line);
        })?;
        let wrote_nothing = code == Some(0) && !rendering.load(Ordering::SeqCst) && empty().is_some();
        if looks < ABANDONED_LOOKS && !wrote_nothing {
            return Ok(code);
        }
    }
    Err(MeltError::NeverStarted)
}

/// [`run_melt`] with these arguments, for a melt too short to cancel or to follow: its exit
/// code and the lines it wrote to stderr.
fn run_args(args: &[String], output: &Path) -> Result<(Option<i32>, Vec<String>), MeltError> {
    let make = || {
        let mut cmd = melt_command();
        cmd.args(args);
        cmd
    };
    let mut stderr = Vec::new();
    let code = run_melt(make, output, &AtomicBool::new(false), |line| stderr.push(line.to_string()))?;
    Ok((code, stderr))
}

/// Whether `pid` or a process under it (melt may run under `xvfb-run`) has `file` open, or
/// `None` when that cannot be told: off Linux, or a process that ended meanwhile.
fn holds_open(pid: u32, file: &std::fs::Metadata) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    let proc = PathBuf::from(format!("/proc/{pid}"));
    for fd in std::fs::read_dir(proc.join("fd")).ok()?.flatten() {
        if std::fs::metadata(fd.path()).is_ok_and(|m| (m.dev(), m.ino()) == (file.dev(), file.ino())) {
            return Some(true);
        }
    }
    for task in std::fs::read_dir(proc.join("task")).ok()?.flatten() {
        for child in std::fs::read_to_string(task.path().join("children")).ok()?.split_whitespace() {
            if holds_open(child.parse().ok()?, file)? {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// Run `cmd`, handing each non-empty stderr line to `on_line`, and return its exit code.
/// Public for the other long subprocesses a job can stop: ffmpeg metering a long file.
pub fn run_cancellable(cmd: Command, cancel: &AtomicBool, on_line: impl FnMut(&str)) -> Result<Option<i32>, MeltError> {
    run_cancellable_into(cmd, Stdio::null(), cancel, on_line)
}

/// [`run_cancellable`], its stdout going to `stdout` rather than nowhere: a bake keeps what
/// the renderer printed for the error it may have to report.
pub fn run_cancellable_into(cmd: Command, stdout: Stdio, cancel: &AtomicBool, on_line: impl FnMut(&str)) -> Result<Option<i32>, MeltError> {
    run_watched(cmd, stdout, cancel, |_| false, on_line)
}

/// [`run_cancellable_into`], also stopping the process once `give_up`, asked every [`TICK`]
/// with its pid, says so. Being given up on is not an error here: the caller knows it asked.
fn run_watched(mut cmd: Command, stdout: Stdio, cancel: &AtomicBool, mut give_up: impl FnMut(u32) -> bool + Send, mut on_line: impl FnMut(&str)) -> Result<Option<i32>, MeltError> {
    cmd.stdout(stdout).stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let pid = child.id();
    let stderr = child.stderr.take().expect("piped stderr");
    let finished = AtomicBool::new(false);
    // Set however the reading ends, a panic in `on_line` included: the watcher waits for it,
    // and the scope for the watcher, so a callback that panicked used to hang the caller.
    // It is woken rather than left to sleep its tick out: a sampled frame is a short run.
    struct Finished<'a>(&'a AtomicBool, std::thread::Thread);
    impl Drop for Finished<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
            self.1.unpark();
        }
    }
    std::thread::scope(|scope| -> Result<(), MeltError> {
        // The reader blocks on stderr, so the flag is watched beside it. Killing the child
        // closes the pipe, which ends the read.
        let watcher = scope.spawn(|| {
            let done = || finished.load(Ordering::SeqCst);
            let tick = || std::thread::park_timeout(TICK);
            while !done() && !cancel.load(Ordering::SeqCst) && !give_up(pid) {
                tick();
            }
            if done() {
                return;
            }
            kill_tree(pid, "TERM");
            for _ in 0..30 {
                if done() {
                    return;
                }
                tick();
            }
            kill_tree(pid, "KILL");
        });
        // melt writes progress as "Current Frame: N, percentage: P" on stderr, using \r.
        let _finished = Finished(&finished, watcher.thread().clone());
        for chunk in BufReader::new(stderr).split(b'\r') {
            for line in chunk?.split(|b| *b == b'\n') {
                let line = String::from_utf8_lossy(line);
                if !line.trim().is_empty() {
                    on_line(line.trim());
                }
            }
        }
        Ok(())
    })?;
    let status = child.wait()?;
    if cancel.load(Ordering::SeqCst) {
        return Err(MeltError::Cancelled);
    }
    Ok(status.code())
}

/// Signal a process's children, then the process (`pkill`/`kill`, no `libc`). Children
/// first: melt may run under `xvfb-run`. Not a process group of its own, which would stop
/// a terminal's Ctrl-C from reaching melt.
fn kill_tree(pid: u32, signal: &str) {
    let quiet = |c: &mut Command| {
        let _ = c.stdout(Stdio::null()).stderr(Stdio::null()).status();
    };
    quiet(Command::new("pkill").arg(format!("-{signal}")).arg("-P").arg(pid.to_string()));
    quiet(Command::new("kill").arg(format!("-{signal}")).arg(pid.to_string()));
}

fn parse_progress(line: &str) -> Option<RenderProgress> {
    let rest = line.strip_prefix("Current Frame:")?;
    let (frame, pct) = rest.split_once(", percentage:")?;
    Some(RenderProgress {
        frame: frame.trim().parse().ok()?,
        percent: pct.trim().parse().ok()?,
    })
}

/// Extract a single frame (as PNG) at a timeline frame index, for previews and MCP
/// sampling. Uses the avformat consumer with the `image2pipe` muxer: `image2` writes the
/// same bytes but opens its file itself, frame by frame, so a start that was lost
/// ([`run_melt`]) would leave nothing to know it by.
pub fn snapshot(mlt_file: &Path, frame: i64, out_png: &Path) -> Result<(), MeltError> {
    if !melt_available() {
        return Err(MeltError::NotFound);
    }
    if let Some(parent) = out_png.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let args = [
        "-silent".to_string(),
        mlt_file.to_string_lossy().into_owned(),
        format!("in={frame}"),
        format!("out={frame}"),
        "-consumer".into(),
        format!("avformat:{}", out_png.to_string_lossy()),
        "f=image2pipe".into(),
        "vcodec=png".into(),
        "an=1".into(),
    ];
    let (code, stderr) = run_args(&args, out_png)?;
    if code != Some(0) || !out_png.is_file() {
        return Err(MeltError::Failed { code, stderr: stderr.join("\n") });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A render's tuning reaches melt once each: its threads, and its quality and speed in
    /// place of the preset's own; the machine's threads when it does not say.
    #[test]
    fn a_render_passes_its_tuning_once() {
        let job = |tuning| RenderJob { mlt_file: "p.mlt".into(), output: "o.mp4".into(), preset: crate::presets::find("youtube-1080p").unwrap(), range: None, tuning, extra: vec![] };
        let args = |j: &RenderJob| command(j).get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let with = |args: &[String], key: &str| args.iter().filter(|a| a.starts_with(&format!("{key}="))).cloned().collect::<Vec<_>>();
        let tuned = args(&job(Tuning { threads: Some(3), quality: Some(20), speed: Some("medium".into()) }));
        assert_eq!((with(&tuned, "real_time"), with(&tuned, "crf"), with(&tuned, "preset")), (vec!["real_time=-3".into()], vec!["crf=20".into()], vec!["preset=medium".into()]));
        let own = args(&job(Tuning::default()));
        assert_eq!((with(&own, "real_time"), with(&own, "crf")), (vec![format!("real_time=-{}", render_threads())], vec!["crf=18".into()]));
    }

    /// An encoder melt does not have is not available, and says so in the encoder's words.
    #[test]
    fn a_preset_whose_encoder_is_missing_cannot_be_tried() {
        if !melt_available() {
            eprintln!("skipping: no melt");
            return;
        }
        static NONE: ExportPreset = ExportPreset {
            id: "no-such-encoder",
            description: "",
            extension: "mp4",
            properties: &[("f", "mp4"), ("vcodec", "h264_no_such_encoder")],
            quality: None,
            speed: None,
            needs: Some("nothing that exists"),
        };
        let why = try_preset(&NONE).expect_err("an encoder that does not exist");
        assert!(why.contains("h264_no_such_encoder"), "{why}");
        assert!(try_preset(crate::presets::find("draft").unwrap()).is_ok(), "a software preset encodes");
    }

    #[test]
    fn parses_progress() {
        let p = parse_progress("Current Frame:        120, percentage:         26").unwrap();
        assert_eq!((p.frame, p.percent), (120, 26));
        assert!(parse_progress("something else").is_none());
    }

    #[test]
    fn cancelling_kills_the_child_and_its_children() {
        // A shell with a child of its own, like `xvfb-run` with melt under it.
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30 & wait"]);
        let cancel = AtomicBool::new(false);
        let started = std::time::Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                cancel.store(true, Ordering::SeqCst);
            });
            // The backgrounded sleep holds stderr open too: returning at all means it died.
            assert!(matches!(run_cancellable(cmd, &cancel, |_| {}), Err(MeltError::Cancelled)));
        });
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    /// A stand-in for melt whose script reads its output's path in `$1` and the number of
    /// this start in `$n`, run as melt is. What it returned, what the output holds, and how
    /// many times it was started.
    fn run_script(script: &str) -> (Result<Option<i32>, MeltError>, String, usize) {
        let dir = tempfile::tempdir().unwrap();
        let (out, starts) = (dir.path().join("out"), dir.path().join("starts"));
        // As a caller's temporary file is: there, and empty, before melt starts.
        std::fs::write(&out, "").unwrap();
        let make = || {
            let mut cmd = Command::new("sh");
            cmd.arg("-c").arg(format!("echo >> \"$2\"; n=$(($(wc -l < \"$2\"))); {script}")).arg("sh").args([&out, &starts]);
            cmd
        };
        let code = run_melt(make, &out, &AtomicBool::new(false), |_| {});
        let count = std::fs::read_to_string(&starts).unwrap().lines().count();
        (code, std::fs::read_to_string(&out).unwrap_or_default(), count)
    }

    /// Both ways a melt that lost MLT's start-up race ends — waiting forever, and exiting 0
    /// — leave an empty file nobody holds, and it is started again, here once each.
    #[test]
    fn a_melt_that_lost_its_start_is_started_again() {
        let (code, out, starts) = run_script(r#"case $n in 1) : > "$1"; sleep 60;; 2) : > "$1";; *) echo sound > "$1";; esac"#);
        assert_eq!((code.unwrap(), out.as_str(), starts), (Some(0), "sound\n", 3));
    }

    /// One that loses every time is an error, never an empty file called a render.
    #[test]
    fn a_melt_that_never_starts_is_an_error() {
        let (code, _, starts) = run_script(r#": > "$1""#);
        assert!(matches!(code, Err(MeltError::NeverStarted)), "{code:?}");
        assert_eq!(starts, STARTS);
    }

    /// A slow melt is left alone: before it opens its output, while it holds it open and
    /// empty (from a process of its own, as under `xvfb-run`), and once it has counted a
    /// frame. So is one that fails, whose exit code is its caller's.
    #[test]
    fn a_melt_that_is_only_slow_is_not_started_again() {
        let slow = [
            r#"sleep 1; echo late > "$1""#,
            r#"(exec > "$1"; sleep 1; echo late) & wait"#,
            r#": > "$1"; printf 'Current Frame: 1, percentage: 1\r' >&2; sleep 1; echo late > "$1""#,
        ];
        std::thread::scope(|s| {
            for script in slow {
                s.spawn(move || {
                    let (code, out, starts) = run_script(script);
                    assert_eq!((code.unwrap(), out.as_str(), starts), (Some(0), "late\n", 1), "{script}");
                });
            }
        });
        let (code, _, starts) = run_script(r#": > "$1"; exit 3"#);
        assert_eq!((code.unwrap(), starts), (Some(3), 1));
    }

    /// A callback that panics fails the run instead of hanging it: the watcher beside the
    /// reader is told the reading is over however it ended.
    #[test]
    fn a_panicking_callback_does_not_hang_the_run() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo one >&2"]);
        let started = std::time::Instant::now();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_cancellable(cmd, &AtomicBool::new(false), |_| panic!("a bad callback"))));
        assert!(outcome.is_err(), "the panic reaches the caller");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn an_uncancelled_run_reports_its_exit_and_lines() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo one >&2; printf 'two\\rthree\\n' >&2; exit 3"]);
        let mut lines = vec![];
        let code = run_cancellable(cmd, &AtomicBool::new(false), |l| lines.push(l.to_string())).unwrap();
        assert_eq!(code, Some(3));
        assert_eq!(lines, ["one", "two", "three"]);
    }
}
