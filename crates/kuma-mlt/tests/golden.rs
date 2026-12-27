//! Golden-file test: the compiler's output for a reference project must not drift unintentionally.

use std::path::PathBuf;

use kuma_core::Project;
use kuma_mlt::{compile, CompileError, CompileOptions, OverlayBake, UnbakedPolicy};

fn reference_project() -> Project {
    kuma_core::parse_project(include_str!("fixtures/reference.kuma.json")).unwrap()
}

fn options() -> (CompileOptions, tempfile::TempDir) {
    let cache = tempfile::tempdir().unwrap();
    let mut opts = CompileOptions::new("/proj");
    opts.cache_dir = cache.path().join("cache");
    (opts, cache)
}

fn bake(path: &str, is_still: bool) -> OverlayBake {
    OverlayBake { resource: PathBuf::from(path), is_still }
}

#[test]
fn reference_project_matches_golden_and_the_dtd() {
    let p = reference_project();
    let (mut opts, _cache) = options();
    opts.bakes.insert("o_c1".into(), bake("/proj/.kuma/bakes/abc/frame_%06d.png", false));
    opts.bakes.insert("o_c2".into(), bake("/proj/.kuma/bakes/def/frame_000001.png", true));
    let xml = compile(&p, &opts).unwrap().replace(&*opts.cache_dir.to_string_lossy(), "$CACHE");

    let golden_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/reference.mlt");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&golden_path, &xml).unwrap();
    }
    let golden = std::fs::read_to_string(&golden_path).expect("golden file exists (run with UPDATE_GOLDEN=1)");
    assert_eq!(xml, golden, "compiler output drifted from tests/fixtures/reference.mlt");

    let dtd = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mlt-xml.dtd");
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), &xml).unwrap();
    match std::process::Command::new("xmllint").args(["--noout", "--dtdvalid"]).arg(&dtd).arg(tmp.path()).status().map(|s| s.success()) {
        Ok(true) => {}
        Ok(false) => panic!("compiled XML does not validate against the MLT DTD"),
        Err(_) => eprintln!("xmllint not installed; skipping DTD validation"),
    }
}

/// A track that gives the graph nothing is left out: a hidden overlay track is neither composited
/// nor baked, so it compiles with no bake even when every overlay must have one.
#[test]
fn a_hidden_track_gives_only_its_sound() {
    let p: Project = serde_json::from_value(serde_json::json!({
        "fps": 30,
        "bin": {
            "tag": { "source": { "overlay": "overlays/location-tag" } },
            "main": { "source": { "tracks": [{ "id": "o1", "kind": "overlay", "hidden": true, "clips": [
                { "id": "oh", "start": 0, "end": 3, "bin": "tag" }
            ]}]}}
        }
    }))
    .unwrap();
    let (mut opts, _cache) = options();
    opts.unbaked = UnbakedPolicy::Error;
    let xml = compile(&p, &opts).expect("no bake is needed for an overlay nothing shows");
    assert!(!xml.contains("clip_oh"), "{xml}");

    let mut p = reference_project();
    let Some(kuma_core::BinSource::Sequence(main)) = p.bin.get_mut("main").map(|i| &mut i.source) else { panic!("no master") };
    for t in &mut main.tracks {
        t.hidden = t.id == "mus" || t.id == "o1";
    }
    let (opts, _cache) = options();
    let xml = compile(&p, &opts).unwrap();
    assert!(xml.contains(r#"hide="video""#) && !xml.contains(r#"hide="both""#), "{xml}");
    assert!(!xml.contains("clip_o_c1"), "the hidden overlay track is gone");
}

#[test]
fn unbaked_overlays_skip_or_fail_by_policy() {
    let p = reference_project();
    let (mut opts, _cache) = options();
    let xml = compile(&p, &opts).unwrap();
    assert!(!xml.contains("clip_o_c1"), "unbaked overlays are left out under Skip");
    opts.unbaked = UnbakedPolicy::Error;
    assert!(matches!(compile(&p, &opts), Err(CompileError::Unbaked(id)) if id == "o_c1"));
}
