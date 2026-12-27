//! kuma-mlt — the only crate that knows MLT's sharp edges.

pub mod compile;
mod generated;
pub mod lumas;
pub mod luts;
pub mod melt;
pub mod presets;
pub mod xml;

pub use compile::{compile, CompileError, CompileOptions, OverlayBake, UnbakedPolicy};
pub use kuma_core::Streams;
pub use melt::{render, MeltError, RenderJob, RenderProgress};
pub use presets::{ExportPreset, Tuning, PRESETS};
