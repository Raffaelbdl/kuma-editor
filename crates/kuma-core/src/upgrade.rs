//! Reading a project file that an older kuma wrote.

use serde_json::Value;

use crate::model::Project;

/// Parse a project file, upgrading it to the current format on the way in.
pub fn parse_project(text: &str) -> serde_json::Result<Project> {
    let mut v: Value = serde_json::from_str(text)?;
    recognise(&v).and_then(|()| upgrade(&mut v)).map_err(serde::de::Error::custom)?;
    serde_json::from_value(v)
}

/// Refuse a document that is no kuma project: serde would fill in what is missing, and the first
/// edit save a project over it.
fn recognise(v: &Value) -> Result<(), String> {
    if v.get("bin").is_some_and(Value::is_object) {
        return Ok(());
    }
    Err(match v.get("tracks") {
        Some(_) => "this project is in the format from before the `bin`, with `tracks` of its own, which kuma no longer reads",
        None => "this is not a kuma project: it has no `bin`",
    }
    .into())
}

/// The text of a project file, as every writer of one writes it.
pub fn project_text(p: &Project) -> serde_json::Result<String> {
    serde_json::to_string_pretty(p)
}

/// Bring `v` forward to [`crate::PROJECT_VERSION`]. Every bump so far only added fields that default
/// to what their absence meant, but one: before 7, an overlay entry named a library template.
fn upgrade(v: &mut Value) -> Result<(), String> {
    // A missing version means "the current one" to serde, so it means that here too.
    let Some(version) = v.get("version").and_then(Value::as_u64) else { return Ok(()) };
    if !(1..=u64::from(crate::PROJECT_VERSION)).contains(&version) {
        return Err(format!("the project is format version {version}, and this kuma reads 1 to {}", crate::PROJECT_VERSION));
    }
    if version < 7 {
        if let Some((id, template)) = template_overlay(v) {
            return Err(format!("bin entry `{id}` names template `{template}` (before v7): copy the blueprint to `overlays/{template}/` and set its source to {{ \"overlay\": \"overlays/{template}\" }}"));
        }
    }
    v["version"] = Value::from(crate::PROJECT_VERSION);
    Ok(())
}

/// The first bin entry that is a version 6 overlay — one naming a template rather than a folder —
/// as `(entry id, template id)`.
fn template_overlay(v: &Value) -> Option<(String, String)> {
    let bin = v.get("bin")?.as_object()?;
    bin.iter().find_map(|(id, e)| Some((id.clone(), e.pointer("/source/template")?.as_str()?.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    const V1: &str = r#"{
      "version": 1, "name": "old", "master": "main",
      "fps": { "num": 30, "den": 1 }, "width": 1920, "height": 1080, "sample_rate": 48000,
      "bin": { "main": { "name": "Main", "source": { "tracks": [], "markers": [] } } }
    }"#;

    #[test]
    fn a_version_1_project_still_opens() {
        let p = parse_project(V1).expect("parse");
        assert_eq!(p.version, crate::PROJECT_VERSION);
        let issues = crate::validate(&p, &crate::ValidationContext { root: std::path::PathBuf::from("."), check_files: false, ..Default::default() });
        assert!(!crate::validate::has_errors(&issues), "{issues:?}");
    }

    /// Each step is a stamp so far, and each is taken in turn.
    #[test]
    fn every_older_version_climbs_to_the_current_one() {
        for from in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11] {
            let text = V1.replace("\"version\": 1", &format!("\"version\": {from}"));
            assert_eq!(parse_project(&text).expect("parse").version, crate::PROJECT_VERSION, "from {from}");
        }
    }

    /// A template overlay is refused, and the refusal says what to do.
    #[test]
    fn a_version_6_template_overlay_is_refused_in_words() {
        let text = V1.replace("\"version\": 1", "\"version\": 6").replace(
            r#""bin": {"#,
            r#""bin": { "tag": { "source": { "template": "location-tag" } },"#,
        );
        let mut v: Value = serde_json::from_str(&text).unwrap();
        assert!(upgrade(&mut v).is_err());
        assert_eq!(v["version"], 6, "not stamped");
        let e = parse_project(&text).expect_err("refused").to_string();
        assert!(e.contains("`tag`") && e.contains("overlays/location-tag"), "{e}");
    }

    /// A document is stored without the defaults a script wrote out, and reads back as itself.
    #[test]
    fn a_stored_document_leaves_out_defaults() {
        let stored = |text: &str| project_text(&parse_project(text).unwrap()).unwrap();
        let text = V1.replace(
            r#""tracks": []"#,
            r#""tracks": [{ "id": "v1", "kind": "video", "clips": [{ "id": "c1", "bin": "main", "start": 0, "end": 2, "group": "", "effects": [
                { "type": "transform", "keyframes": [{ "t": 0, "x": 0, "ease": "linear" }, { "t": 1, "x": 10, "ease": "hold" }] }] }] }]"#,
        );
        let once = stored(&text);
        let v: Value = serde_json::from_str(&once).unwrap();
        let keys = v.pointer("/bin/main/source/tracks/0/clips/0/effects/0/keyframes").unwrap();
        assert!(keys[0].get("ease").is_none(), "linear is the default, so it is not stored: {keys}");
        assert_eq!(keys[1]["ease"], "hold");
        assert!(!once.contains("\"group\""), "nor is an empty group: {once}");
        assert_eq!(v["version"], crate::PROJECT_VERSION);
        assert_eq!(stored(&once), once);
    }

    #[test]
    fn what_is_no_project_is_refused_in_words() {
        for text in ["{}", "[]", "null", r#"{ "name": "app", "version": "1.0.0" }"#, r#"{ "bin": "x", "master": "main" }"#] {
            let e = parse_project(text).expect_err(text).to_string();
            assert!(e.contains("not a kuma project"), "{text}: {e}");
        }
        let e = parse_project(r#"{ "version": 1, "tracks": [], "assets": {} }"#).unwrap_err().to_string();
        assert!(e.contains("before the `bin`"), "{e}");
        assert!(parse_project(r#"{ "bin": {} }"#).is_ok(), "a script may leave out what has a default");
    }

    #[test]
    fn a_version_from_the_future_is_refused_by_its_number() {
        let text = V1.replace("\"version\": 1", "\"version\": 99, \"later\": 1");
        assert!(parse_project(&text).unwrap_err().to_string().contains("version 99"));
    }
}
