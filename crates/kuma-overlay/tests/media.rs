//! Probes real files made by ffmpeg. Skips when ffmpeg is unavailable.

use kuma_core::Fps;
use kuma_overlay::media;

fn make(dir: &std::path::Path, name: &str, args: &[&str]) -> std::path::PathBuf {
    let out = dir.join(name);
    let mut a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    a.push(out.to_string_lossy().into_owned());
    media::ffmpeg(&a).unwrap();
    out
}

#[test]
fn a_variable_rate_file_probes_as_its_average() {
    if !media::ffprobe_available() {
        eprintln!("ffmpeg unavailable; skipping probe test");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let vfr = make(tmp.path(), "vfr.mp4", &[
        "-f", "lavfi", "-i", "testsrc=rate=30:duration=2:size=64x48",
        "-vf", "select='not(mod(n,6))+eq(mod(n,6),3)+eq(mod(n,6),5)'", "-fps_mode", "passthrough",
    ]);
    let meta = media::probe(&vfr).unwrap().meta;
    assert_eq!((meta.fps, meta.variable_fps), (Some(Fps::new(15, 1)), true));

    let ntsc = make(tmp.path(), "ntsc.mp4", &["-f", "lavfi", "-i", "testsrc=rate=30000/1001:duration=1:size=64x48"]);
    let meta = media::probe(&ntsc).unwrap().meta;
    assert_eq!((meta.fps, meta.variable_fps), (Some(Fps::new(30000, 1001)), false));
}

#[test]
fn a_recording_is_metered_and_its_pauses_found_in_its_own_seconds() {
    if !media::ffprobe_available() {
        eprintln!("ffmpeg unavailable; skipping loudness test");
        return;
    }
    use kuma_overlay::loudness::{measure, silences, Quiet};
    let tmp = tempfile::tempdir().unwrap();
    let tone = "sine=frequency=440:duration=8:sample_rate=48000:samples_per_frame=48,volume='if(between(t,2,2.5)+between(t,5,5.2),0,if(gt(t,2.5),0.5,1))':eval=frame";
    let file = make(tmp.path(), "talk.m4a", &["-f", "lavfi", "-i", tone, "-ac", "2", "-c:a", "aac", "-b:a", "192k"]);
    let no = std::sync::atomic::AtomicBool::new(false);
    let near = |a: f64, b: f64| (a - b).abs() < 0.03;
    let pauses = |s: &[(f64, f64)], want: &[(f64, f64)]| s.len() == want.len() && s.iter().zip(want).all(|(a, b)| near(a.0, b.0) && near(a.1, b.1));

    let heard = std::sync::Mutex::new(0.0);
    let m = measure(&file, None, Quiet::default(), &no, &|t| *heard.lock().unwrap() = t).unwrap();
    assert!(pauses(&m.silences, &[(2.0, 2.5), (5.0, 5.2)]), "{:?}", m.silences);
    let (loud, quiet) = (m.scan.integrated_over(0.0, 2.0).unwrap(), m.scan.integrated_over(2.5, 5.0).unwrap());
    assert!((loud - quiet - 6.0).abs() < 0.3, "{loud} and {quiet}");
    assert!(*heard.lock().unwrap() > 7.5, "progress reached the end");
    let long = measure(&file, None, Quiet { db: -35.0, min: 0.3 }, &no, &|_| {}).unwrap();
    assert!(pauses(&long.silences, &[(2.0, 2.5)]), "{:?}", long.silences);

    let part = measure(&file, Some((3.0, 7.0)), Quiet::default(), &no, &|_| {}).unwrap();
    assert!(pauses(&part.silences, &[(5.0, 5.2)]), "{:?}", part.silences);
    assert!(near(part.scan.steps[0].t, 3.1) && near(part.scan.steps.last().unwrap().t, 7.0), "{:?}", part.scan.steps.last());
    assert!((part.scan.integrated.unwrap() - quiet).abs() < 0.3);

    assert!(pauses(&silences(&file, Quiet::default()).unwrap(), &[(2.0, 2.5), (5.0, 5.2)]));
    let stop = std::sync::atomic::AtomicBool::new(true);
    assert_eq!(measure(&file, None, Quiet::default(), &stop, &|_| {}).unwrap_err(), "cancelled");
}

#[test]
fn a_measure_leaves_stdin_alone() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    const FILE: &str = "KUMA_TEST_MEASURE";
    if let Some(file) = std::env::var_os(FILE) {
        let no = std::sync::atomic::AtomicBool::new(false);
        kuma_overlay::loudness::measure(file.as_ref(), None, Default::default(), &no, &|_| {}).unwrap();
        assert_eq!(std::io::read_to_string(std::io::stdin()).unwrap(), "-----");
        return;
    }
    if !media::ffprobe_available() {
        eprintln!("ffmpeg unavailable; skipping loudness test");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let tone = make(tmp.path(), "tone.wav", &["-f", "lavfi", "-i", "sine=duration=200:sample_rate=8000"]);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_measure_leaves_stdin_alone"])
        .env(FILE, &tone)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"-----").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
}

/// `f`'s answer, or a failure when it has none after 30 s: what it waits on may never come.
fn soon<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(f()));
    rx.recv_timeout(std::time::Duration::from_secs(30)).expect("still waiting on ffmpeg")
}

/// ffmpeg complains of a damaged recording by the hundred kilobytes, far more than a pipe holds.
#[test]
fn a_damaged_recording_is_read_for_what_it_still_holds() {
    if !media::ffprobe_available() {
        eprintln!("ffmpeg unavailable; skipping damaged recording test");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let file = make(tmp.path(), "take.aac", &["-f", "lavfi", "-i", "anoisesrc=duration=300:seed=1", "-c:a", "aac", "-b:a", "64k"]);
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.iter_mut().skip(5000).step_by(397).for_each(|b| *b ^= 0xff);
    std::fs::write(&file, bytes).unwrap();

    let src = file.clone();
    let peaks = soon(move || media::peaks(&src)).unwrap();
    assert!(peaks.len() > 100 * media::PEAK_RATE as usize, "{} peaks of a 300 s recording", peaks.len());
    let found = soon(move || kuma_overlay::sync::align(&file, &file, 600.0, &false.into())).unwrap();
    assert!(found.offset == 0.0 && found.is_match(), "{found:?}");
}

/// A pipe nobody writes to: ffmpeg waits on it for ever.
#[test]
fn a_sync_stops_when_cancelled_while_ffmpeg_waits() {
    let tmp = tempfile::tempdir().unwrap();
    let pipe = tmp.path().join("take.wav");
    if !media::ffprobe_available() || !std::process::Command::new("mkfifo").arg(&pipe).status().is_ok_and(|s| s.success()) {
        eprintln!("ffmpeg or mkfifo unavailable; skipping cancel test");
        return;
    }
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    assert_eq!(soon(move || kuma_overlay::sync::align(&pipe, &pipe, 600.0, &cancel)).unwrap_err(), "cancelled");
}

#[test]
fn a_picture_with_an_alpha_channel_says_so_and_an_opaque_one_does_not() {
    if !media::ffprobe_available() {
        eprintln!("ffmpeg unavailable; skipping probe test");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let clear = make(tmp.path(), "clear.png", &["-f", "lavfi", "-i", "color=c=red@0.5:size=64x48,format=rgba", "-frames:v", "1"]);
    let opaque = make(tmp.path(), "opaque.png", &["-f", "lavfi", "-i", "color=c=red:size=64x48,format=rgb24", "-frames:v", "1"]);
    let jpeg = make(tmp.path(), "photo.jpg", &["-f", "lavfi", "-i", "color=c=red:size=64x48", "-frames:v", "1"]);
    let clip = make(tmp.path(), "clip.mov", &["-f", "lavfi", "-i", "testsrc=duration=1:size=64x48,format=rgba", "-c:v", "qtrle"]);
    let alpha = |p: &std::path::Path| media::probe(p).unwrap().meta.alpha;
    assert!(alpha(&clear) && alpha(&clip));
    assert!(!alpha(&opaque) && !alpha(&jpeg));
}

#[test]
fn a_folder_is_scanned_for_media_by_name() {
    assert!(media::is_media_name(std::path::Path::new("a/Take 1.MOV")) && media::is_media_name(std::path::Path::new("x.wav")));
    assert!(!media::is_media_name(std::path::Path::new("notes.txt")) && !media::is_media_name(std::path::Path::new("logo.svg")) && !media::is_media_name(std::path::Path::new("README")));
}
