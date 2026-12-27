//! kuma-core — the project model that both the UI and the agent edit.

pub mod edit;
pub mod grade;
pub mod manifest;
pub mod model;
pub mod schema;
pub mod time;
pub mod upgrade;
pub mod validate;

pub use edit::{apply_patch, diff, EditError};
pub use model::*;
pub use manifest::{OverlayManifest, VarSpec, VarType};
pub use upgrade::{canonical, parse_project, project_text};
pub use time::{ClipFrames, Fps};
pub use validate::{is_library, stays_inside, validate, Issue, Severity, ValidationContext, LIBRARY_KINDS};

/// Current on-disk project format version.
pub const PROJECT_VERSION: u32 = 12;
