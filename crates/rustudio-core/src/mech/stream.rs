//! Estimated MCP preview budgets for midrange phones. The stream samples
//! rendered frames independently of the editor's 60 Hz frame budget.

/// (minimum, default, maximum) for each caller-selected ceiling.
pub const FPS: [u32; 3] = [1, 6, 12];
pub const EDGE: [u32; 3] = [160, 480, 800];
pub const KBPS: [u32; 3] = [128, 1_000, 4_000];
/// (long edge, frames/s, JPEG quality) from lightest to heaviest.
pub const TIERS: [(u32, u32, u8); 5] =
    [(160, 1, 38), (240, 2, 48), (360, 4, 60), (480, 6, 68), (800, 12, 76)];
pub const START_TIER: usize = 3;
pub const RECOVERY_FRAMES: u8 = 8;
pub const WORK_BUDGET_MS: f32 = 1000.0 / 60.0;
pub const IDLE_S: u64 = 20;
pub const FRAME_TIMEOUT_S: u64 = 10;
/// No single encoded image may occupy the link longer than this.
pub const BURST_S: f64 = 1.0;
