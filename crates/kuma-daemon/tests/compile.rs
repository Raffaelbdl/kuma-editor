//! `kuma compile` prints the graph a render would use, overlays included.

use kuma_daemon::jobs::{self, OverlayScope};

mod common;

const PROJECT: &str = r##"{
  "version": 7, "name": "t", "master": "main",
  "fps": { "num": 6, "den": 1 }, "width": 64, "height": 36, "sample_rate": 48000,
  "bin": {
    "tag": { "name": "Tag", "source": { "overlay": "overlays/probe", "vars": {} } },
    "main": { "name": "Main", "source": { "tracks": [
      { "id": "o1", "kind": "overlay", "name": "O", "muted": false, "hidden": false, "transitions": [],
        "clips": [ { "id": "o1c1", "start": 0, "end": 1, "bin": "tag", "in": 0,
                     "speed": 1, "volume": 1, "muted": false, "effects": [], "label": "" } ] }
    ], "markers": [] } }
  }
}"##;

#[test]
fn a_compile_includes_the_overlays_already_baked() {
    let dir = tempfile::tempdir().unwrap();
    common::overlay(&dir.path().join("overlays/probe"), r#"{ "name": "Probe" }"#);
    let mut state = common::load(dir.path(), PROJECT);
    common::bake_with(&mut state, "#!/bin/sh\nmkdir -p \"$6\"\nfor i in 1 2 3 4 5 6; do : > \"$6/f$i.png\"; done\n");
    let project = state.project.read().unwrap().clone();

    let (bakes, missing) = jobs::cached_bakes(&state, &project, "main");
    assert!(bakes.is_empty(), "nothing is baked yet, and nothing was baked by looking");
    assert_eq!(missing, ["o1c1"]);

    jobs::bake_for(&state, &project, "main", OverlayScope::All, None, &|_, _| {}, None).expect("bake");
    let (bakes, missing) = jobs::cached_bakes(&state, &project, "main");
    assert!(missing.is_empty(), "{missing:?}");
    let mut opts = jobs::compile_options(&state);
    opts.bakes = bakes;
    let xml = jobs::compile_xml(&project, &opts).unwrap();
    assert!(xml.contains("frame_%06d.png"), "the baked overlay is in the graph:\n{xml}");
}
