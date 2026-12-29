//! Estimated mobile budgets for MCP reference analysis. One decoder at a time.
pub const MAX_BYTES: usize = 12 << 20;
pub const MAX_FRAMES: usize = 12;
pub const MAX_DECODED: usize = 360;
pub const MAX_VIDEO_PIXELS: u32 = 1920 * 1080;
pub const MAX_EDGE: u32 = 4096;
pub const MAX_STILL_PIXELS: u64 = 6_000_000;
pub const MAX_ALLOC: u64 = 32 << 20;
pub const MAX_GIF_PIXELS: u64 = 48_000_000;
pub const PREVIEW: u32 = 224;
pub const TIMEOUT_S: u64 = 15;
pub const LANDMARKS: usize = 16;
pub const PATCH_RADIUS: i32 = 4;
pub const SEARCH_RADIUS: i32 = 16;
pub const MAX_PATCH_MAE: f64 = 0.16;
pub const MIN_CONTRAST: u8 = 24;
pub const FOREGROUND_THRESHOLD: u8 = 36;
pub const MIN_ANISOTROPY: f64 = 0.1;
