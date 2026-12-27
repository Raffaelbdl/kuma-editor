//! kuma-overlay — turns an overlay (a folder of HTML plus vars) into an RGBA frame sequence.

pub mod bake;
pub mod fonts;
pub mod inject;
pub mod lint;
pub mod loudness;
pub mod media;
pub mod scaffold;
pub mod sync;
pub mod transcribe;

pub use bake::{copy_dir, is_in_flight, BakeError, BakeRequest, Baker, BakeResult};
pub use fonts::{Family, FontLibrary, Origin};
pub use lint::{Finding, Level, LintReport};
pub use inject::{Contract, FontCss};
pub use media::{filmstrip, peaks, probe, Probe, Strip, PEAK_RATE};
pub use scaffold::new_overlay;
pub use transcribe::{split_at_pauses, Cue, Piece, TranscribeOptions, Transcriber};
