//! End-to-end: generate synthetic media with ffmpeg, compile the reference project, render
//! with melt, and check the output. Skips (with a message) when ffmpeg/melt are missing.

use std::path::Path;
use std::process::Command;

use kuma_mlt::melt::snapshot;
use kuma_mlt::{compile, presets, render, CompileOptions, OverlayBake, RenderJob, Streams, Tuning};

fn have(bin: &str) -> bool {
    Command::new(bin).arg("-version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn ffmpeg(args: &[&str]) {
    let st = Command::new("ffmpeg").args(["-v", "error", "-y"]).args(args).status().unwrap();
    assert!(st.success(), "ffmpeg {args:?}");
}

/// The RGB of one pixel of a PNG.
fn pixel(png: &Path, x: u32, y: u32) -> Vec<u8> {
    Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(png)
        .args(["-vf", &format!("crop=1:1:{x}:{y}"), "-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
        .output()
        .unwrap()
        .stdout
}

/// The packet lines of a `framemd5` render of `mlt` with the `draft` preset and `tuning`,
/// each ending in the MD5 of one packet; `extra` says which streams and how.
fn framemd5(mlt: &Path, out: &Path, tuning: Tuning, extra: &[(&str, &str)]) -> Vec<String> {
    let mut props = vec![("f".to_string(), "framemd5".to_string())];
    props.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let job = RenderJob { mlt_file: mlt.to_path_buf(), output: out.to_path_buf(), preset: presets::find("draft").unwrap(), range: None, tuning, extra: props };
    render(&job, &std::sync::atomic::AtomicBool::new(false), |_| {}).expect("melt render");
    std::fs::read_to_string(out).unwrap().lines().filter(|l| !l.starts_with('#')).map(str::to_string).collect()
}

fn make_media(root: &Path) {
    std::fs::create_dir_all(root.join("media")).unwrap();
    let m = |n: &str| root.join("media").join(n).to_string_lossy().into_owned();
    ffmpeg(&["-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=30:duration=14", "-f", "lavfi", "-i", "sine=frequency=440:duration=14",
        "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac", &m("screen.mp4")]);
    ffmpeg(&["-f", "lavfi", "-i", "smptebars=size=1920x1080:rate=30:duration=6", "-f", "lavfi", "-i", "sine=frequency=220:duration=6",
        "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac", &m("cam.mp4")]);
    ffmpeg(&["-f", "lavfi", "-i", "color=c=red@0.8:size=640x360:rate=1,format=rgba", "-frames:v", "1", &m("logo.png")]);
    // A fake overlay bake: 90 RGBA frames of a half-transparent blue box (600,400 500×300)
    // padded onto a fully transparent frame. (`drawbox` would leave alpha at 0.)
    std::fs::create_dir_all(root.join("bake")).unwrap();
    ffmpeg(&["-f", "lavfi", "-i", "color=c=blue@0.5:size=500x300:rate=30:duration=3,format=rgba,pad=1920:1080:600:400:color=black@0.0",
        "-pix_fmt", "rgba", &root.join("bake/frame_%06d.png").to_string_lossy()]);
}

#[test]
fn renders_reference_project_with_melt() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping render test");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    make_media(&root);

    let p = kuma_core::parse_project(include_str!("fixtures/reference.kuma.json")).unwrap();
    let mut opts = CompileOptions::new(&root);
    opts.bakes.insert(
        "o_c1".into(),
        OverlayBake { resource: root.join("bake/frame_%06d.png"), is_still: false },
    );
    let xml = compile(&p, &opts).unwrap();
    let mlt_file = root.join("project.mlt");
    std::fs::write(&mlt_file, &xml).unwrap();

    let out = root.join("out.mp4");
    let job = RenderJob { mlt_file: mlt_file.clone(), output: out.clone(), preset: presets::find("draft").unwrap(), range: None, tuning: Tuning::default(), extra: vec![] };
    let mut last = 0;
    render(&job, &std::sync::atomic::AtomicBool::new(false), |p| last = p.percent).expect("melt render");
    assert!(out.is_file());
    // `-silent` once swallowed these, and a render sat at 50% until it finished.
    assert!(last > 0, "melt reported no progress");

    // Duration is 15 s (450 frames) and the file has audio.
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=codec_type:format=duration", "-of", "csv=p=0"])
        .arg(&out)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&probe.stdout);
    assert!(text.contains("video") && text.contains("audio"), "{text}");
    let dur: f64 = text.lines().last().unwrap().trim().parse().unwrap();
    assert!((dur - 15.0).abs() < 0.2, "duration {dur}");

    // A frame at t=3.5 s must contain the semi-transparent blue overlay box over the test
    // pattern: the same frame compiled without the bake must differ inside the box and
    // match outside it, which proves the overlay is composited (with alpha) where it belongs.
    let with = root.join("f105.png");
    snapshot(&mlt_file, 105, &with).expect("snapshot");
    let bare_mlt = root.join("bare.mlt");
    std::fs::write(&bare_mlt, compile(&p, &CompileOptions::new(&root)).unwrap()).unwrap();
    let without = root.join("f105-bare.png");
    snapshot(&bare_mlt, 105, &without).expect("snapshot without overlay");
    if let Some(out) = std::env::var_os("KUMA_TEST_OUT") {
        let _ = std::fs::create_dir_all(&out);
        for f in ["f105.png", "f105-bare.png", "project.mlt"] {
            let _ = std::fs::copy(root.join(f), Path::new(&out).join(f));
        }
    }
    let inside = (pixel(&with, 850, 550), pixel(&without, 850, 550));
    let outside = (pixel(&with, 200, 950), pixel(&without, 200, 950));
    assert_eq!(inside.0.len(), 3);
    assert_ne!(inside.0, inside.1, "overlay must change the pixels under it");
    // Half-transparent blue over the footage: blue goes up, the others halve.
    let (r, g, b) = (inside.1[0] as i32, inside.1[1] as i32, inside.1[2] as i32);
    let expect = [r / 2, g / 2, (b + 255) / 2];
    for (i, e) in expect.iter().enumerate() {
        assert!((inside.0[i] as i32 - e).abs() <= 8, "channel {i}: expected ≈{e}, got {:?} over {:?}", inside.0, inside.1);
    }
    assert_eq!(outside.0, outside.1, "overlay must not change pixels outside its box");

    // A trimmed clip must move: two frames of `c1` (source in = 3 s, a moving test
    // pattern) must differ. (`in` on the producer element used to freeze the cut.)
    let (a, b) = (root.join("f120.png"), root.join("f150.png"));
    snapshot(&bare_mlt, 120, &a).unwrap();
    snapshot(&bare_mlt, 150, &b).unwrap();
    assert_ne!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap(), "trimmed clip renders as a still");

    // A nested sequence must render as itself. `s1` places the whole `intro` sequence on
    // the master's top track at t=9, so the master at 9+x has to show what `intro` shows
    // at x — through the transparent base, with the inner sequence's own track stack
    // composited, and with the master's other tracks hidden underneath rather than
    // bleeding through. Compiling `intro` as its own root is the same thing the preview
    // does when you open a sub-sequence.
    let mut inner_opts = CompileOptions::new(&root);
    inner_opts.sequence = Some("intro".into());
    let inner_mlt = root.join("intro.mlt");
    std::fs::write(&inner_mlt, compile(&p, &inner_opts).unwrap()).unwrap();
    // intro t=0.5 s is bare colour; t=2.0 s also has the inner sequence's own logo track.
    for (offset, probes) in [(15i64, vec![(200u32, 950u32)]), (60, vec![(200, 950), (960, 340)])] {
        let outer = root.join(format!("outer{offset}.png"));
        let inner = root.join(format!("inner{offset}.png"));
        snapshot(&bare_mlt, 9 * 30 + offset, &outer).unwrap();
        snapshot(&inner_mlt, offset, &inner).unwrap();
        for (x, y) in probes {
            let (o, i) = (pixel(&outer, x, y), pixel(&inner, x, y));
            assert_eq!(o.len(), 3);
            for c in 0..3 {
                assert!((o[c] as i32 - i[c] as i32).abs() <= 2, "nested sequence differs at ({x},{y}) frame {offset}: {o:?} vs {i:?}");
            }
        }
    }
}

/// The preview's two half graphs must each play exactly what the full graph plays of
/// their stream: every video frame identical, every audio frame identical. That is what
/// lets the split be a preview optimisation rather than a second renderer. The reference
/// project gains an audio track with a volume ramp, so a track that only sounds is covered.
#[test]
fn each_half_graph_matches_the_full_graph() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping stream split test");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    make_media(&root);

    let mut doc: serde_json::Value = serde_json::from_str(include_str!("fixtures/reference.kuma.json")).unwrap();
    doc["bin"]["main"]["source"]["tracks"].as_array_mut().unwrap().push(serde_json::json!({
        "id": "a1", "kind": "audio", "name": "Music",
        "clips": [ { "id": "m1", "start": 1.0, "end": 12.0, "bin": "screen", "in": 2.0,
            "effects": [ { "type": "volume", "keyframes": [ { "t": 0, "gain": 0 }, { "t": 3, "gain": 0.8 } ] } ] } ]
    }));
    let p = kuma_core::parse_project(&doc.to_string()).unwrap();

    // Preview scale, as the engine would get it; framemd5 keeps the outputs small.
    let graph = |name: &str, streams: Streams| {
        let mut opts = CompileOptions::new(&root);
        opts.size = Some((480, 270));
        opts.streams = streams;
        opts.bakes.insert("o_c1".into(), OverlayBake { resource: root.join("bake/frame_%06d.png"), is_still: false });
        let file = root.join(format!("{name}.mlt"));
        std::fs::write(&file, compile(&p, &opts).unwrap()).unwrap();
        file
    };
    let md5s = |mlt: &Path, name: &str, props: &[(&str, &str)]| -> Vec<String> {
        let lines = framemd5(mlt, &root.join(format!("{name}.framemd5")), Tuning { threads: Some(1), ..Tuning::default() }, props);
        assert!(!lines.is_empty(), "{name}: no frames");
        lines
    };
    let as_video = [("vcodec", "rawvideo"), ("pix_fmt", "rgb24"), ("an", "1")];
    let as_audio = [("acodec", "pcm_s16le"), ("ar", "48000"), ("ac", "2"), ("vn", "1")];

    let full = graph("full", Streams::Both);
    let video = graph("video", Streams::Video);
    let audio = graph("audio", Streams::Audio);
    assert_eq!(md5s(&video, "video", &as_video), md5s(&full, "full-video", &as_video), "the video graph's picture differs");
    let sound = md5s(&full, "full-audio", &as_audio);
    assert_eq!(md5s(&audio, "audio", &as_audio), sound, "the audio graph's sound differs");
    // Not silence: the comparison would pass vacuously if both sides were empty.
    assert!(sound.iter().collect::<std::collections::HashSet<_>>().len() > 10, "the reference sound is silent");
}

/// A render builds several frames at once (`real_time` below -1), which is only an
/// optimisation if it plays exactly what one frame at a time does: every video frame and
/// every audio frame of the reference timeline, which covers every service the compiler
/// emits (timewarp, luma dissolves, blur, colour, fades, crop, blend modes, stills, nested
/// sequences, a moving overlay). Not every MLT service is thread-safe, so a new effect or
/// an MLT upgrade that breaks this is caught here.
#[test]
fn parallel_frames_render_what_serial_frames_do() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping parallel frames test");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    make_media(&root);
    // An overlay that moves, so frames delivered out of order would show; and a still.
    std::fs::create_dir_all(root.join("moving")).unwrap();
    ffmpeg(&["-f", "lavfi", "-i", "testsrc2=size=500x300:rate=30:duration=3,format=rgba,colorchannelmixer=aa=0.6,pad=1920:1080:600:400:color=black@0.0",
        "-pix_fmt", "rgba", &root.join("moving/frame_%06d.png").to_string_lossy()]);

    let p = kuma_core::parse_project(include_str!("fixtures/reference.kuma.json")).unwrap();
    let mut opts = CompileOptions::new(&root);
    opts.size = Some((480, 270));
    opts.bakes.insert("o_c1".into(), OverlayBake { resource: root.join("moving/frame_%06d.png"), is_still: false });
    opts.bakes.insert("o_c2".into(), OverlayBake { resource: root.join("media/logo.png"), is_still: true });
    let mlt = root.join("reference.mlt");
    std::fs::write(&mlt, compile(&p, &opts).unwrap()).unwrap();

    // Picture and sound in one pass, as a render has them; each line is one packet of
    // stream 0 (video) or 1 (audio), ending in its MD5.
    let md5s = |threads: usize| -> [Vec<String>; 2] {
        let props = [("vcodec", "rawvideo"), ("pix_fmt", "rgb24"), ("acodec", "pcm_s16le"), ("ar", "48000"), ("ac", "2")];
        let lines = framemd5(&mlt, &root.join(format!("threads{threads}.framemd5")), Tuning { threads: Some(threads), ..Tuning::default() }, &props);
        let stream = |i: &str| lines.iter().filter(|l| l.split(',').next().map(str::trim) == Some(i)).cloned().collect();
        [stream("0"), stream("1")]
    };

    let [picture, sound] = md5s(1);
    // Not vacuous: a timeline that barely changes would pass whatever the order.
    let distinct = |v: &[String]| v.iter().map(|l| l.rsplit(',').next().unwrap()).collect::<std::collections::HashSet<_>>().len();
    assert!(picture.len() == 450 && distinct(&picture) > 200, "{} frames, {} distinct", picture.len(), distinct(&picture));
    assert!(distinct(&sound) > 10, "the reference sound is silent");
    let [parallel_picture, parallel_sound] = md5s(4);
    assert_eq!(parallel_picture, picture, "four frames at once: the picture differs");
    assert_eq!(parallel_sound, sound, "four frames at once: the sound differs");
}

/// The GPU preset renders where there is a GPU: an H.264 file with every frame, and its
/// quality reaches NVENC (a CQ of 45 makes a smaller file than the preset's 21). Elsewhere
/// it says why it is not available, and this skips.
#[test]
fn the_nvenc_preset_renders_where_there_is_a_gpu() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping");
        return;
    }
    let preset = presets::find("youtube-nvenc").unwrap();
    if let Err(why) = kuma_mlt::presets::available(preset) {
        eprintln!("skipping: youtube-nvenc is not available here: {why}");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    make_media(&root);
    let p = kuma_core::parse_project(include_str!("fixtures/reference.kuma.json")).unwrap();
    let mut opts = CompileOptions::new(&root);
    opts.size = Some((640, 360));
    let mlt = root.join("reference.mlt");
    std::fs::write(&mlt, compile(&p, &opts).unwrap()).unwrap();
    let encode = |name: &str, tuning: Tuning| {
        let out = root.join(name);
        let job = RenderJob { mlt_file: mlt.clone(), output: out.clone(), preset, range: Some((0, 89)), tuning, extra: vec![] };
        render(&job, &std::sync::atomic::AtomicBool::new(false), |_| {}).expect("nvenc render");
        out
    };
    let own = encode("own.mp4", Tuning::default());
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries", "stream=codec_name,nb_read_frames", "-of", "csv=p=0"])
        .arg(&own)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&probe.stdout).trim(), "h264,90");
    let coarse = encode("coarse.mp4", Tuning { quality: Some(45), ..Tuning::default() });
    let size = |f: &Path| std::fs::metadata(f).unwrap().len();
    assert!(size(&coarse) < size(&own), "CQ 45 ({}) should be smaller than CQ 21 ({})", size(&coarse), size(&own));
}

/// A bake is one PNG per timeline frame and plays at the project's rate, not 25 fps, which
/// once played every overlay at five sixths speed in a 30 fps project (docs/decisions.md).
/// Frame k of this bake is grey level 4k, so the frame the timeline shows says which one it read.
#[test]
fn a_baked_overlay_plays_at_the_project_rate() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("bake")).unwrap();
    ffmpeg(&["-f", "lavfi", "-i", "color=c=black:size=320x180:rate=30:duration=2,format=gray,geq=lum='N*4',format=rgba",
        "-pix_fmt", "rgba", &root.join("bake/frame_%06d.png").to_string_lossy()]);
    let p = kuma_core::parse_project(&serde_json::json!({
        "version": 7, "name": "rate", "master": "main",
        "fps": { "num": 30, "den": 1 }, "width": 320, "height": 180, "sample_rate": 48000,
        "bin": {
            "tag": { "name": "Tag", "source": { "overlay": "overlays/location-tag" } },
            "main": { "name": "Main", "source": { "tracks": [
                { "id": "o1", "kind": "overlay", "clips": [ { "id": "o", "start": 0, "end": 2, "bin": "tag" } ] }
            ], "markers": [] } }
        }
    }).to_string()).unwrap();
    let mut opts = CompileOptions::new(root);
    opts.bakes.insert("o".into(), OverlayBake { resource: root.join("bake/frame_%06d.png"), is_still: false });
    let mlt = root.join("rate.mlt");
    std::fs::write(&mlt, compile(&p, &opts).unwrap()).unwrap();

    for frame in [15i64, 45] {
        let png = root.join(format!("f{frame}.png"));
        snapshot(&mlt, frame, &png).expect("snapshot");
        let out = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&png)
            .args(["-vf", "crop=1:1:160:90,format=gray", "-f", "rawvideo", "-"])
            .output()
            .unwrap();
        let grey = out.stdout[0] as i64;
        assert!((grey - 4 * frame).abs() <= 3, "timeline frame {frame} shows bake frame ≈{}", grey / 4);
    }
}

/// A blend mode has to reach the pixels, not just the XML: qtblend reads `compositing` as
/// a plain integer, and when it was written as discrete keyframes (`0|=14`) every mode
/// rendered as normal while the compiler test on the string passed. Two opaque colours,
/// the top one screened: screen inside a blended span, the top colour outside it.
#[test]
fn a_blend_mode_changes_the_pixels() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let screen = serde_json::json!([ { "type": "blend", "mode": "screen" } ]);
    // screen(a, b) = 255 − (255 − a)(255 − b)/255: (160, 160, 160) under (64, 96, 192) → (184, 196, 232).
    let (top, screened) = ([64, 96, 192], [184, 196, 232]);
    // Screened for one second of three (a transition per span), then for the whole track
    // (one transition throughout): the compiler writes the two differently.
    let layouts = [
        (serde_json::json!([
            { "id": "b", "start": 0, "end": 1, "bin": "blue" },
            { "id": "c", "start": 1, "end": 2, "bin": "blue", "effects": screen },
            { "id": "d", "start": 2, "end": 3, "bin": "blue" }
        ]), [top, screened, top]),
        (serde_json::json!([ { "id": "c", "start": 0, "end": 3, "bin": "blue", "effects": screen } ]), [screened; 3]),
    ];
    let near = |got: &[u8], want: [u8; 3]| got.iter().zip(want).all(|(g, w)| (*g as i32 - w as i32).abs() <= 3);
    for (n, (clips, wants)) in layouts.into_iter().enumerate() {
        let p = kuma_core::parse_project(&serde_json::json!({
            "version": 7, "name": "blend", "master": "main",
            "fps": { "num": 30, "den": 1 }, "width": 64, "height": 36, "sample_rate": 48000,
            "bin": {
                "grey": { "name": "Grey", "source": { "color": "#a0a0a0" } },
                "blue": { "name": "Blue", "source": { "color": "#4060c0" } },
                "main": { "name": "Main", "source": { "tracks": [
                    { "id": "v1", "kind": "video", "clips": [ { "id": "a", "start": 0, "end": 3, "bin": "grey" } ] },
                    { "id": "v2", "kind": "video", "clips": clips }
                ], "markers": [] } }
            }
        }).to_string()).unwrap();
        let mlt = root.join(format!("blend{n}.mlt"));
        std::fs::write(&mlt, compile(&p, &CompileOptions::new(root)).unwrap()).unwrap();
        for (frame, want) in [15, 45, 75].into_iter().zip(wants) {
            let png = root.join(format!("blend{n}-{frame}.png"));
            snapshot(&mlt, frame, &png).expect("snapshot");
            let got = pixel(&png, 32, 18);
            assert!(near(&got, want), "layout {n}, frame {frame}: {got:?}, expected ≈{want:?}");
        }
    }
}

/// A project document of the current version from its bin, at a small frame size.
fn small_project(bin: serde_json::Value) -> kuma_core::Project {
    kuma_core::parse_project(&serde_json::json!({
        "version": kuma_core::PROJECT_VERSION, "name": "t", "master": "main",
        "fps": { "num": 30, "den": 1 }, "width": 64, "height": 36, "sample_rate": 48000,
        "bin": bin
    }).to_string()).unwrap()
}

/// The sound of `p`'s master through its own audio graph, as a measurement renders it:
/// float, so nothing over full scale is clipped before it is read. Both channels,
/// interleaved.
fn sound(root: &Path, p: &kuma_core::Project, name: &str) -> Vec<f32> {
    let mut opts = CompileOptions::new(root);
    opts.streams = Streams::Audio;
    let mlt = root.join(format!("{name}.mlt"));
    std::fs::write(&mlt, compile(p, &opts).unwrap()).unwrap();
    let wav = root.join(format!("{name}.wav"));
    let job = RenderJob { mlt_file: mlt, output: wav.clone(), preset: &presets::AUDIO_ONLY, range: None, tuning: Tuning { threads: Some(1), ..Tuning::default() }, extra: vec![] };
    render(&job, &std::sync::atomic::AtomicBool::new(false), |_| {}).expect("melt render");
    let raw = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&wav).args(["-f", "f32le", "-"]).output().unwrap().stdout;
    raw.chunks_exact(4).map(|s| f32::from_le_bytes([s[0], s[1], s[2], s[3]])).collect()
}

fn peak(s: &[f32]) -> f32 {
    s.iter().fold(0.0, |m, x| m.max(x.abs()))
}

/// A master stage is the document's: a gain in front of a limiter, on the master's mix.
/// The limiter holds every sample at the ceiling it is given, where the same gain without
/// it goes well over. And a sequence's stage acts on each placement on its own: two
/// placements playing at once sound exactly as the two do one at a time, added — which a
/// limiter on the one shared tractor would not, since it keeps state from frame to frame.
#[test]
fn a_limiter_holds_its_ceiling_on_the_master_and_on_each_placement() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    ffmpeg(&["-f", "lavfi", "-i", "anoisesrc=color=pink:amplitude=0.3:duration=4:sample_rate=48000:seed=131", "-c:a", "pcm_s16le", &root.join("noise.wav").to_string_lossy()]);
    let master = |effects: serde_json::Value| small_project(serde_json::json!({
        "noise": { "source": { "path": "noise.wav", "kind": "audio" } },
        "main": { "source": { "effects": effects, "tracks": [
            { "id": "a1", "kind": "audio", "clips": [ { "id": "n1", "start": 0, "end": 4, "bin": "noise", "volume": 2.5 } ] }
        ] } }
    }));
    let loud = sound(root, &master(serde_json::json!([ { "type": "volume", "gain": 2 } ])), "loud");
    let held = sound(root, &master(serde_json::json!([ { "type": "volume", "gain": 2 }, { "type": "limiter", "ceiling": -6 } ])), "held");
    let ceiling = 10f32.powf(-6.0 / 20.0);
    assert!(peak(&loud) > 1.4 * ceiling, "the gain alone must go over, or the limiter has nothing to do: {}", peak(&loud));
    assert!(peak(&held) <= ceiling + 1e-4, "peak {} over the ceiling {ceiling}", peak(&held));
    assert_eq!(held.len(), loud.len());
    // Over full scale the mix is still whole, so a limiter after the gain holds peaks and
    // not what clipping left of them.
    let over = sound(root, &master(serde_json::json!([ { "type": "volume", "gain": 10 } ])), "over");
    assert!(peak(&over) > 1.5 && (peak(&over) / peak(&loud) - 5.0).abs() < 1e-3, "peak {} of a gain five times that of {}", peak(&over), peak(&loud));

    // A sequence with a limiter, placed twice at once with different cuts.
    let placed = |a: bool, b: bool| small_project(serde_json::json!({
        "noise": { "source": { "path": "noise.wav", "kind": "audio" } },
        "bed": { "source": { "effects": [ { "type": "volume", "gain": 5 }, { "type": "limiter", "ceiling": -12 } ], "tracks": [
            { "id": "ba", "kind": "audio", "clips": [ { "id": "b1", "start": 0, "end": 4, "bin": "noise" } ] }
        ] } },
        "main": { "source": { "tracks": [
            { "id": "a1", "kind": "audio", "muted": !a, "clips": [ { "id": "p1", "start": 0, "end": 2, "bin": "bed" } ] },
            { "id": "a2", "kind": "audio", "muted": !b, "clips": [ { "id": "p2", "start": 0, "end": 2, "bin": "bed", "in": 1.5 } ] }
        ] } }
    }));
    let (one, two, both) = (sound(root, &placed(true, false), "one"), sound(root, &placed(false, true), "two"), sound(root, &placed(true, true), "both"));
    assert!(peak(&one) <= 10f32.powf(-12.0 / 20.0) + 1e-4, "{}", peak(&one));
    assert_eq!((one.len(), two.len()), (both.len(), both.len()));
    // Float rounding apart (3e-11 measured); the same stage moved onto the shared tractor
    // measured 0.47. The seed is one whose noise a mix handed over in 16 bits got wrong, by
    // 0.015: rounding the limiter's input tips it onto another way down to its ceiling.
    let worst = both.iter().zip(one.iter().zip(&two)).map(|(s, (a, b))| (s - (a + b)).abs()).fold(0.0, f32::max);
    assert!(worst < 1e-6, "two placements at once differ from the two alone, added, by {worst}");
}

/// A clip asking for more frames than its source has used to have its entry cut short by
/// MLT, which pulled every later clip on the track earlier — here by two frames. The
/// compiler pads instead: the frames the source lacks show the track below, and the clip
/// after it starts where it is placed.
#[test]
fn a_clip_past_its_sources_end_leaves_the_clips_after_it_in_place() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    ffmpeg(&["-f", "lavfi", "-i", "color=c=0x00ff00:size=64x36:rate=30", "-frames:v", "10", "-c:v", "libx264", "-pix_fmt", "yuv420p", &root.join("short.mp4").to_string_lossy()]);
    let p = small_project(serde_json::json!({
        "short": { "source": { "path": "short.mp4", "kind": "video" }, "meta": { "duration": 0.333333, "has_audio": false } },
        "red": { "source": { "color": "#ff0000" } },
        "blue": { "source": { "color": "#0000ff" } },
        "main": { "source": { "tracks": [
            { "id": "v1", "clips": [ { "id": "under", "start": 0, "end": 1, "bin": "red" } ] },
            { "id": "v2", "clips": [
                { "id": "s", "start": 0, "end": 0.4, "bin": "short" },
                { "id": "b", "start": 0.4, "end": 1, "bin": "blue" }
            ] }
        ] } }
    }));
    let issues = kuma_core::validate(&p, &Default::default());
    assert!(issues.iter().any(|i| i.message.contains("last 2 frames")), "{issues:?}");
    let mlt = root.join("short.mlt");
    std::fs::write(&mlt, compile(&p, &CompileOptions::new(root)).unwrap()).unwrap();
    let near = |got: &[u8], want: [u8; 3]| got.iter().zip(want).all(|(g, w)| (*g as i32 - w as i32).abs() <= 24);
    for (frame, want) in [(9, [0, 255, 0]), (10, [255, 0, 0]), (11, [255, 0, 0]), (12, [0, 0, 255])] {
        let png = root.join(format!("short{frame}.png"));
        snapshot(&mlt, frame, &png).expect("snapshot");
        let got = pixel(&png, 32, 18);
        assert!(near(&got, want), "frame {frame}: {got:?}, expected ≈{want:?}");
    }
}

/// A freeze holds the frame its clip shows `t` seconds in — of a file, a still and a
/// placed sequence alike, each with a cut into it — for the whole clip. Frame k of the
/// source is grey level 2k, and the held picture is compared with the same clip unfrozen
/// at `t`, so the test reads which frame was held rather than trusting a colour mapping.
#[test]
fn a_freeze_holds_the_frame_its_clip_shows_at_t() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    ffmpeg(&["-f", "lavfi", "-i", "color=c=black:size=64x36:rate=30:duration=4,format=gray,geq=lum='N*2',format=yuv420p",
        "-c:v", "libx264", "-qp", "0", "-preset", "ultrafast", &root.join("ramp.mp4").to_string_lossy()]);
    ffmpeg(&["-f", "lavfi", "-i", "color=c=0x406080:size=64x36", "-frames:v", "1", &root.join("still.png").to_string_lossy()]);
    let doc = |frozen: bool| {
        let fx = |t: f64| if frozen { serde_json::json!([ { "type": "freeze", "t": t } ]) } else { serde_json::json!([]) };
        small_project(serde_json::json!({
            "ramp": { "source": { "path": "ramp.mp4", "kind": "video" } },
            "still": { "source": { "path": "still.png", "kind": "image" } },
            "part": { "source": { "tracks": [ { "id": "pv", "clips": [ { "id": "p1", "start": 0, "end": 3, "bin": "ramp", "in": 0.5 } ] } ] } },
            "main": { "source": { "tracks": [ { "id": "v1", "clips": [
                { "id": "file", "start": 0, "end": 1, "bin": "ramp", "in": 1, "effects": fx(0.5) },
                { "id": "pic", "start": 1, "end": 2, "bin": "still", "effects": fx(0.2) },
                { "id": "seq", "start": 2, "end": 3, "bin": "part", "in": 1, "effects": fx(0.3) }
            ] } ] } }
        }))
    };
    let write = |name: &str, p: &kuma_core::Project| {
        let mlt = root.join(format!("{name}.mlt"));
        std::fs::write(&mlt, compile(p, &CompileOptions::new(root)).unwrap()).unwrap();
        mlt
    };
    let (frozen, plain) = (write("frozen", &doc(true)), write("plain", &doc(false)));
    let grey = |mlt: &Path, frame: i64| {
        let png = root.join(format!("{}-{frame}.png", mlt.file_stem().unwrap().to_string_lossy()));
        snapshot(mlt, frame, &png).expect("snapshot");
        pixel(&png, 32, 18)
    };
    // (what, the clip's first frame, `t` in frames)
    for (name, start, t) in [("file", 0, 15), ("still", 30, 6), ("sequence", 60, 9)] {
        let want = grey(&plain, start + t);
        for at in [start, start + 20, start + 29] {
            assert_eq!(grey(&frozen, at), want, "{name}: frame {at} should hold what frame {} shows unfrozen", start + t);
        }
        if name != "still" {
            assert_ne!(grey(&plain, start), want, "{name}: the source must move, or holding proves nothing");
        }
    }
}

/// A transform turns its picture about the picture's centre, as the editor's preview does:
/// a centred square turned 45° keeps its centre where it was. qtblend's own default is the
/// top-left corner, which moved this one's centre by 34 and 26 pixels.
#[test]
fn a_rotation_turns_about_the_pictures_centre() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut p = small_project(serde_json::json!({
        "white": { "source": { "color": "#ffffff" } },
        "main": { "source": { "tracks": [ { "id": "v1", "clips": [
            { "id": "c", "start": 0, "end": 1, "bin": "white", "effects": [ { "type": "transform", "scale": 0.3, "rotation": 45 } ] }
        ] } ] } }
    }));
    (p.width, p.height) = (320, 180);
    let mlt = root.join("rot.mlt");
    std::fs::write(&mlt, compile(&p, &CompileOptions::new(root)).unwrap()).unwrap();
    let png = root.join("rot.png");
    snapshot(&mlt, 15, &png).expect("snapshot");
    let grey = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&png).args(["-pix_fmt", "gray", "-f", "rawvideo", "-"]).output().unwrap().stdout;
    let lit: Vec<(usize, usize)> = grey.iter().enumerate().filter(|(_, v)| **v > 128).map(|(i, _)| (i % 320, i / 320)).collect();
    let mid = |v: Vec<usize>| (v.iter().min().unwrap() + v.iter().max().unwrap()) as f64 / 2.0;
    let (cx, cy) = (mid(lit.iter().map(|p| p.0).collect()), mid(lit.iter().map(|p| p.1).collect()));
    assert!((cx - 160.0).abs() <= 2.0 && (cy - 90.0).abs() <= 2.0, "the turned square is centred on ({cx}, {cy})");
}

/// An auto-level follows a source that drifts by 25 dB over twenty seconds and keeps it
/// within a couple of dB, once its window has filled.
#[test]
fn an_auto_level_keeps_a_drifting_source_level() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    ffmpeg(&["-f", "lavfi", "-i", "sine=frequency=330:duration=20:sample_rate=48000", "-af", "volume='0.05+0.9*(t/20)':eval=frame", "-c:a", "pcm_s16le", &root.join("drift.wav").to_string_lossy()]);
    let doc = |effects: serde_json::Value| small_project(serde_json::json!({
        "drift": { "source": { "path": "drift.wav", "kind": "audio" } },
        "main": { "source": { "tracks": [
            { "id": "a1", "kind": "audio", "clips": [ { "id": "d", "start": 0, "end": 20, "bin": "drift", "effects": effects } ] }
        ] } }
    }));
    // Each second's level in dB, from 4 s on, when the window has filled; two channels
    // interleaved at 48 kHz are 96 000 samples a second.
    let spread = |s: &[f32]| {
        let db: Vec<f32> = (4..19)
            .map(|sec| {
                let x = &s[sec * 96000..(sec + 1) * 96000];
                10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).log10()
            })
            .collect();
        db.iter().cloned().fold(f32::MIN, f32::max) - db.iter().cloned().fold(f32::MAX, f32::min)
    };
    let raw = spread(&sound(root, &doc(serde_json::json!([])), "raw"));
    let level = spread(&sound(root, &doc(serde_json::json!([ { "type": "auto_level", "target": -20, "window": 3 } ])), "level"));
    assert!(raw > 10.0, "the source must drift: {raw} dB");
    assert!(level < 2.0, "levelled, it still moves by {level} dB (from {raw})");
}

/// A grade renders as kuma computes it: the LUT the compiler wrote, applied by MLT, gives
/// the colour `kuma_core::grade` says, both on its own and after an input LUT read from the
/// project. Opaque colours, so nothing but the grade moves them.
#[test]
fn a_grade_renders_the_colour_kuma_computes() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    // An input LUT that inverts, so a wrong order or a LUT left unread both show.
    std::fs::create_dir_all(root.join("luts")).unwrap();
    std::fs::write(root.join("luts/invert.cube"), "LUT_1D_SIZE 2\n1 1 1\n0 0 0\n").unwrap();
    let grades = [
        serde_json::json!({ "type": "grade", "temperature": 0.5, "gain": { "r": 0.1 }, "curve": [[0.5, 0.56]], "saturation": 0.6 }),
        serde_json::json!({ "type": "grade", "input_lut": "luts/invert.cube", "exposure": 0.5, "lift": { "b": 0.05 } }),
    ];
    let blue = [0x40, 0x60, 0xc0];
    for (n, grade) in grades.into_iter().enumerate() {
        let p = small_project(serde_json::json!({
            "blue": { "name": "Blue", "source": { "color": "#4060c0" } },
            "main": { "name": "Main", "source": { "tracks": [
                { "id": "v1", "kind": "video", "clips": [ { "id": "a", "start": 0, "end": 1, "bin": "blue", "effects": [grade] } ] }
            ], "markers": [] } }
        }));
        let kuma_core::Effect::Grade(g) = &p.seq("main").unwrap().tracks[0].clips[0].effects[0] else { unreachable!() };
        let inputs = kuma_core::grade::Inputs::load(g, &root, &[]).unwrap();
        let want = kuma_core::grade::Grading::new(g, inputs).apply(blue.map(|v| v as f64 / 255.0)).map(|v| (v * 255.0).round() as i32);
        let mlt = root.join(format!("grade{n}.mlt"));
        let xml = compile(&p, &CompileOptions::new(root)).unwrap();
        assert!(xml.contains("avfilter.lut3d"), "{xml}");
        std::fs::write(&mlt, xml).unwrap();
        let png = root.join(format!("grade{n}.png"));
        snapshot(&mlt, 15, &png).expect("snapshot");
        let got = pixel(&png, 32, 18);
        assert!(got.iter().zip(want).all(|(g, w)| (*g as i32 - w).abs() <= 3), "grade {n}: {got:?}, expected ≈{want:?}");
        assert!(got.iter().zip(blue).any(|(g, b)| (*g as i32 - b).abs() > 10), "grade {n} left the colour as it was: {got:?}");
    }
}

/// Several masked effects on one clip each change only the inside of their own mask, on a
/// picture with a hole that stays a hole, with an unmasked effect before, between or after
/// them, on a sequence placement and a frozen clip as on a plain one; and three of them render
/// the same at four frames at once as at one. MLT keeps one saved frame per frame for its
/// masks, and with two pairs on one element everything outside the second mask was lost.
#[test]
fn masked_effects_on_one_clip_each_keep_to_their_mask() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    // Red, but for a transparent band down the right.
    ffmpeg(&["-f", "lavfi", "-i", "color=c=0xc80000:size=280x180,format=rgba,pad=320:180:0:0:color=black@0.0", "-frames:v", "1", "-pix_fmt", "rgba", &root.join("card.png").to_string_lossy()]);
    // Grey inside a 40 px square; the mask at x = 260 crosses the picture's edge into the hole.
    let grey = |x: i32| serde_json::json!({ "type": "color", "saturation": 0, "mask": { "shape": "rectangle", "x": x, "y": 70, "w": 40, "h": 40 } });
    let blur = |x: i32| serde_json::json!({ "type": "blur", "radius": 4, "mask": { "shape": "rectangle", "x": x, "y": 70, "w": 40, "h": 40 } });
    let whole = serde_json::json!({ "type": "color", "gamma": 1.0 });
    let soft = serde_json::json!({ "type": "blur", "radius": 1 });
    let still = serde_json::json!({ "type": "transform", "x": 0, "y": 0, "scale": 1 });
    let down = serde_json::json!({ "type": "transform", "x": 0, "y": 30, "scale": 1 });
    let fade = serde_json::json!({ "type": "fade", "in": 0.1, "out": 0.1 });
    let freeze = serde_json::json!({ "type": "freeze", "t": 0.2 });
    // The effects, the centres of the squares they grey, and how far the picture moved down.
    let cases = [
        ("one", "card", vec![grey(20)], vec![40], 0),
        ("two", "card", vec![grey(20), grey(100)], vec![40, 120], 0),
        ("three", "card", vec![grey(20), grey(100), grey(180)], vec![40, 120, 200], 0),
        ("blurred", "card", vec![blur(20), grey(100), blur(180)], vec![120], 0),
        ("hole", "card", vec![grey(20), grey(260)], vec![40, 270], 0),
        ("unmasked", "card", vec![soft, grey(20), whole, grey(100)], vec![40, 120], 0),
        ("before", "card", vec![still, grey(20), grey(100)], vec![40, 120], 0),
        ("after", "card", vec![grey(20), grey(100), down.clone()], vec![40, 120], 30),
        ("between", "card", vec![grey(20), down, grey(100), fade], vec![120], 0),
        ("nested", "part", vec![grey(20), grey(100)], vec![40, 120], 0),
        ("frozen", "card", vec![freeze, grey(20), grey(100)], vec![40, 120], 0),
    ];
    for (name, bin, effects, greyed, down) in cases {
        let mut p = small_project(serde_json::json!({
            "green": { "source": { "color": "#00ff00" } },
            "card": { "source": { "path": "card.png", "kind": "image" } },
            "part": { "source": { "tracks": [ { "id": "p1", "clips": [ { "id": "p", "start": 0, "end": 1, "bin": "card" } ] } ] } },
            "main": { "source": { "tracks": [
                { "id": "v1", "clips": [ { "id": "a", "start": 0, "end": 1, "bin": "green" } ] },
                { "id": "v2", "clips": [ { "id": "b", "start": 0, "end": 1, "bin": bin, "effects": effects } ] }
            ] } }
        }));
        (p.width, p.height) = (320, 180);
        let mlt = root.join(format!("{name}.mlt"));
        std::fs::write(&mlt, compile(&p, &CompileOptions::new(root)).unwrap()).unwrap();
        let png = root.join(format!("{name}.png"));
        snapshot(&mlt, 15, &png).expect("snapshot");
        for x in [10, 40, 80, 120, 160, 200, 240, 270, 290, 310] {
            let want = if x > 280 { [0, 255, 0] } else if greyed.contains(&x) { [59, 59, 59] } else { [200, 0, 0] };
            let got = pixel(&png, x, 90 + down);
            assert!(got.iter().zip(want).all(|(g, w)| (*g as i32 - w).abs() <= 6), "{name}, x = {x}: {got:?}, expected ≈{want:?}");
        }
        if name != "three" {
            continue;
        }
        let video = [("vcodec", "rawvideo"), ("pix_fmt", "rgb24"), ("an", "1")];
        let md5s = |threads: usize| framemd5(&mlt, &root.join(format!("{name}{threads}.framemd5")), Tuning { threads: Some(threads), ..Tuning::default() }, &video);
        assert_eq!(md5s(4), md5s(1), "{name}: four frames at once differ from one");
    }
}

/// A moving mask is where its keys put it at the clip's own time, whatever numbers the frames
/// under it: a source cut into, warped or reversed, a dissolve's handle, a frozen clip's or a
/// sequence placement's wrapper, a still. `rotoscoping` reads its keys against the element's
/// frames, not the filter's, so a clip with an `in` once had its mask at the last key early.
#[test]
fn a_moving_mask_keeps_the_clips_time() {
    if !have("ffmpeg") || !have("melt") {
        eprintln!("ffmpeg/melt not available; skipping");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    ffmpeg(&["-f", "lavfi", "-i", "color=c=0xc80000:size=320x180:rate=30:duration=10", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
        &root.join("red.mp4").to_string_lossy()]);
    // A grey band 40 px wide that crosses the picture between 0.2 s and 1.8 s of the clip.
    let band = serde_json::json!({ "type": "color", "saturation": 0, "mask": { "shape": "rectangle", "x": 0, "y": 0, "w": 40, "h": 180,
        "keyframes": [{ "t": 0.2 }, { "t": 1.8, "x": 240 }] } });
    let left = |t: f64| (240.0 * (t - 0.2) / 1.6).clamp(0.0, 240.0);
    let clip = |bin: &str, more: serde_json::Value| {
        let mut c = serde_json::json!({ "id": "b", "start": 1, "end": 3, "bin": bin, "effects": [band] });
        c.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        c
    };
    // A masked effect between two bands, which leaves the red as it is.
    let first = serde_json::json!({ "type": "color", "gamma": 1.0, "mask": { "shape": "rectangle", "x": 0, "y": 0, "w": 320, "h": 180 } });
    let freeze = serde_json::json!({ "type": "freeze", "t": 0.5 });
    let cases = [
        ("whole", clip("red", serde_json::json!({})), false),
        ("cut", clip("red", serde_json::json!({ "in": 2 })), false),
        // The band twice, in one place: a stage that lost the time would draw it apart.
        ("several", clip("red", serde_json::json!({ "in": 2, "effects": [band, first, band] })), false),
        ("fast", clip("red", serde_json::json!({ "in": 2, "speed": 2 })), false),
        ("slow", clip("red", serde_json::json!({ "in": 2, "speed": 0.5 })), false),
        ("reversed", clip("red", serde_json::json!({ "in": 2, "speed": -1 })), false),
        ("dissolved", clip("red", serde_json::json!({ "in": 2 })), true),
        ("dissolved several", clip("red", serde_json::json!({ "in": 2, "speed": 2, "effects": [band, first, band] })), true),
        ("dissolved still", clip("still", serde_json::json!({})), true),
        ("frozen", clip("red", serde_json::json!({ "in": 2, "effects": [freeze, band, band] })), false),
        ("nested", clip("part", serde_json::json!({ "in": 2, "effects": [band, band] })), false),
        ("dissolved nested", clip("part", serde_json::json!({ "in": 2 })), true),
    ];
    let mut wrong = Vec::new();
    for (name, clip, dissolved) in cases {
        let (clips, transitions) = if dissolved {
            (serde_json::json!([ { "id": "a", "start": 0, "end": 1, "bin": "red" }, clip ]), serde_json::json!([ { "from": "a", "to": "b", "duration": 0.6, "kind": "dissolve" } ]))
        } else {
            (serde_json::json!([clip]), serde_json::json!([]))
        };
        let mut p = small_project(serde_json::json!({
            "red": { "source": { "path": "red.mp4", "kind": "video" }, "meta": { "duration": 10 } },
            "still": { "source": { "color": "#c80000" } },
            "part": { "source": { "tracks": [ { "id": "p1", "clips": [ { "id": "p", "start": 0, "end": 6, "bin": "red" } ] } ] } },
            "main": { "source": { "tracks": [ { "id": "v1", "clips": clips, "transitions": transitions } ] } }
        }));
        (p.width, p.height) = (320, 180);
        let mlt = root.join("moving.mlt");
        std::fs::write(&mlt, compile(&p, &CompileOptions::new(root)).unwrap()).unwrap();
        // From 0.4 s, past the dissolve's half of the clip.
        for frame in [12, 30, 57] {
            let png = root.join("moving.png");
            snapshot(&mlt, 30 + frame, &png).expect("snapshot");
            let row = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&png)
                .args(["-vf", "crop=320:1:0:90", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"]).output().unwrap().stdout;
            // Grey is where the channels meet, above the black of nothing drawn.
            let grey: Vec<usize> = row.chunks(3).enumerate().filter(|(_, c)| c[0] > 20 && c.iter().all(|v| v.abs_diff(c[0]) <= 8)).map(|(x, _)| x).collect();
            let want = left(frame as f64 / 30.0);
            let ok = grey.first().is_some_and(|x| (*x as f64 - want).abs() <= 3.0) && grey.len().abs_diff(40) <= 3;
            if !ok {
                wrong.push(format!("{name}, frame {frame}: {} grey px from {:?}, expected 40 from ≈{want}", grey.len(), grey.first()));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
