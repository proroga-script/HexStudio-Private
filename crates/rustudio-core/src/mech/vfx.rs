//! Estimated mobile budgets for generated client-side procedural effects.
//! Target 60 display frames/s. Keep following the host every frame while
//! sampling deformation at a lower rate, with hysteresis around 16.7 ms.
pub const MAX_EFFECTS: usize = 8;
pub const DEFAULT_LAYERS: u8 = 3;
pub const MAX_LAYERS: u8 = 4;
pub const DEFORM_HZ: u8 = 30;
pub const ECONOMY_HZ: u8 = 15;
pub const REDUCE_MS: f32 = 19.;
pub const RECOVER_MS: f32 = 17.5;
pub const DISTANT_STUDS: f32 = 60.;
pub const CULL_STUDS: f32 = 160.;
