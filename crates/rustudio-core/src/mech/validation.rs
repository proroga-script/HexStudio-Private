//! Estimated MCP validation budgets for midrange phones. Offscreen work is
//! independent of the live preview and never queues more than one sample.
pub const MAX_VIEWS: usize = 4;
pub const MAX_FRAMES: usize = 12;
pub const MAX_TIME_MS: f64 = 15_000.;
pub const MAX_EDGE: u32 = 384;
pub const DEFAULT_EDGE: u32 = 224;
pub const MAX_LAG_MS: f64 = 80.;
pub const MAX_MAE: f64 = 0.10;
pub const MIN_IOU: f64 = 0.70;
pub const MAX_ALIGNMENT: f64 = 0.08;
pub const MAX_REPAIRS: u32 = 4;
pub const MAX_CHECKS: usize = 32;
pub const MAX_EDITS: usize = 128;
pub const TOLERANCE: f32 = 0.01;

// Play diagnostics keep totals for the session, percentiles over this many
// recent intervals, and just a few examples of script errors.
pub const TARGET_FPS: f64 = 60.;
pub const FRAME_HISTORY: usize = 600;
pub const ERROR_EXAMPLES: usize = 12;
pub const ERROR_BYTES: usize = 512;
pub const GPU_INTERVAL_S: u64 = 3;
