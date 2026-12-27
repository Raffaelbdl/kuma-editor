//! The `kuma` binary on a project, with a daemon serving it and without.

use std::path::{Path, PathBuf};
use std::process::Command;

use kuma_daemon::{serve, Config, Libraries};

/// An empty project in `<root>/<name>/`, with a plan beside it that adds a colour.
fn project(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("lib/blueprints")).unwrap();
    let mut doc = kuma_core::Project::new_default("p", 1920, 1080, kuma_core::Fps::default());
    let file = dir.join("p.kuma.json");
    std::fs::write(&file, kuma_core::project_text(&doc).unwrap()).unwrap();
    let sky = serde_json::json!({ "name": "Sky", "source": { "color": "#102030" } });
    doc.bin.insert("sky".into(), serde_json::from_value(sky).unwrap());
    std::fs::write(dir.join("plan.json"), kuma_core::project_text(&doc).unwrap()).unwrap();
    file
}

/// `kuma <args>` on `project`, asking a `--bind` nothing listens on. Its stdout.
fn kuma(project: &Path, daemons: &Path, args: &[&str]) -> String {
    let dir = project.parent().unwrap();
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kuma"))
        .current_dir(dir)
        .env_remove("KUMA_LIBRARY")
        .env("KUMA_DAEMONS_DIR", daemons)
        .env("XDG_DATA_HOME", dir.join("data"))
        .args(["--bind", &free.to_string(), "--repo"])
        .arg(dir)
        .arg("--project")
        .arg(project)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "kuma {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// The desktop app put this project on a spare port. A command's edit goes through that daemon:
/// written to the file behind its back, its next edit would undo it.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_goes_through_a_daemon_on_another_port() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let noted = root.join("daemons");
    std::env::set_var("KUMA_DAEMONS_DIR", &noted);
    let served = project(&root, "served");
    let dir = served.parent().unwrap();
    let config = Config { project_file: served.clone(), repo_root: dir.into(), libraries: Libraries::new(dir.join("data/kuma")), bind: "127.0.0.1:0".parse().unwrap() };
    let (state, _) = serve(config).await.unwrap();

    kuma(&served, &noted, &["apply", "plan.json"]);
    assert!(state.project.read().unwrap().bin.contains_key("sky"), "the daemon has the edit");
}
