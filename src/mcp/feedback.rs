//! Short, original UI cues and a debounced, genuine transport-ready edge.
//! The audio engine is owned by a bounded background worker, never the UI
//! thread. It reuses the engine's Android process-wide output and volume/mute.

const READY_TOAST_SECONDS: f64 = 1.4;
const READY_COOLDOWN_SECONDS: f64 = 3.0;

#[derive(Default)]
pub(crate) struct ReadyFeedback {
    was_ready: bool,
    last_notice: Option<f64>,
    toast_started: Option<f64>,
}

impl ReadyFeedback {
    /// A notification is possible only after a real false-to-true transition.
    /// Observe background edges too, so resuming a ready transport never
    /// generates a false connection notification.
    pub(crate) fn observe(&mut self, ready: bool, visible: bool, now: f64) -> bool {
        let rising = ready && !self.was_ready;
        self.was_ready = ready;
        if !ready {
            self.toast_started = None;
        }
        if !rising || !visible || self.last_notice.is_some_and(|t| now - t < READY_COOLDOWN_SECONDS) {
            return false;
        }
        self.last_notice = Some(now);
        self.toast_started = Some(now);
        true
    }

    pub(crate) fn progress(&self, now: f64) -> Option<f32> {
        let elapsed = now - self.toast_started?;
        (0.0..READY_TOAST_SECONDS).contains(&elapsed).then_some((elapsed / READY_TOAST_SECONDS) as f32)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Cue {
    Click,
    Ready,
}

// Mono 24 kHz PCM: a soft filtered mechanical tap and a short sci-fi energy
// swell with a settling electronic lock. Purely procedural, no borrowed audio.
#[cfg(not(target_arch = "wasm32"))]
fn wav(cue: Cue) -> Vec<u8> {
    const RATE: u32 = 24_000;
    let duration = match cue { Cue::Click => 0.065_f32, Cue::Ready => 0.72_f32 };
    let frames = (duration * RATE as f32).round() as u32;
    let bytes = frames * 2;
    let mut out = Vec::with_capacity((44 + bytes) as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes()); // linear PCM
    out.extend_from_slice(&1_u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    let tau = std::f32::consts::TAU;
    for i in 0..frames {
        let t = i as f32 / RATE as f32;
        let remaining = (duration - t).max(0.0);
        let sample = match cue {
            Cue::Click => {
                let envelope = (t / 0.004).min(1.0) * (remaining / 0.022).min(1.0) * (-55.0 * t).exp();
                envelope * (0.22 * (tau * (1020.0 * t - 3400.0 * t * t)).sin()
                    + 0.08 * (tau * 270.0 * t).sin())
            }
            Cue::Ready => {
                let fade = (t / 0.015).min(1.0) * (remaining / 0.085).min(1.0);
                let swell = (t / 0.18).min(1.0) * (-4.3 * (t - 0.18).max(0.0)).exp();
                let rising = (tau * (120.0 * t + 390.0 * t * t)).sin();
                let shimmer = (tau * (620.0 * t + 175.0 * t * t) + 0.4 * (tau * 21.0 * t).sin()).sin();
                let lock_t = (t - 0.24).max(0.0);
                let lock = (lock_t / 0.008).min(1.0) * (-9.0 * lock_t).exp();
                fade * (swell * (0.17 * rising + 0.06 * shimmer)
                    + lock * (0.20 * (tau * (195.0 * lock_t - 60.0 * lock_t * lock_t)).sin()
                        + 0.075 * (tau * 840.0 * lock_t).sin()))
            }
        };
        out.extend_from_slice(&((sample.clamp(-0.60, 0.60) * i16::MAX as f32) as i16).to_le_bytes());
    }
    out
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn play(_: Cue) {
    // No browser autoplay/permission workaround. The visual cue still works.
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn play(cue: Cue) {
    use rustudio_engine::audio::{Audio, Region};
    use std::{sync::{Arc, OnceLock, mpsc::{self, SyncSender, RecvTimeoutError}}, time::{Duration, Instant}};
    type Event = (Cue, Instant);
    static WORKER: OnceLock<Option<SyncSender<Event>>> = OnceLock::new();
    if cfg!(test) || rustudio_core::deterministic()
        || std::env::var_os("RUSTUDIO_AUDIO_CAPTURE").is_some()
        || std::env::var_os("RUSTUDIO_NO_AUDIO").is_some_and(|v| !v.is_empty() && v != "0")
        || rustudio_engine::audio::muted() {
        return;
    }
    let worker = WORKER.get_or_init(|| {
        let (sender, receiver) = mpsc::sync_channel::<Event>(4);
        std::thread::Builder::new().name("hexstudio-ui-cues".into()).spawn(move || {
            let click = Arc::new(wav(Cue::Click));
            let ready = Arc::new(wav(Cue::Ready));
            let mut audio: Option<Audio> = None;
            let mut last_click: Option<Instant> = None;
            loop {
                // Keep the device only through a short interaction burst. The
                // engine's native Android path shares its one process sink.
                let event = if audio.is_some() {
                    match receiver.recv_timeout(Duration::from_secs(3)) {
                        Ok(event) => event,
                        Err(RecvTimeoutError::Timeout) => { audio = None; continue; }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                } else {
                    match receiver.recv() { Ok(event) => event, Err(_) => break }
                };
                let (cue, queued) = event;
                if queued.elapsed() > Duration::from_millis(400) {
                    continue; // never play a backlog of stale clicks
                }
                let (key, bytes, volume) = match cue {
                    Cue::Click => {
                        if last_click.is_some_and(|t| t.elapsed() < Duration::from_millis(80)) {
                            continue;
                        }
                        last_click = Some(Instant::now());
                        (1, click.clone(), 0.34)
                    }
                    Cue::Ready => (2, ready.clone(), 0.56),
                };
                let audio = audio.get_or_insert_with(Audio::new);
                let _ = audio.play(key, bytes, volume, 1.0, false, 0.0, Region::default());
            }
        }).ok()?;
        Some(sender)
    });
    if let Some(worker) = worker {
        let _ = worker.try_send((cue, Instant::now())); // never blocks the editor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_genuine_visible_ready_edges_notify() {
        let mut state = ReadyFeedback::default();
        assert!(!state.observe(false, true, 1.0));
        assert!(state.observe(true, true, 2.0));
        assert_eq!(state.progress(2.0), Some(0.0));
        assert!(!state.observe(true, true, 2.1));
        assert!(!state.observe(false, true, 2.2));
        assert!(state.progress(2.2).is_none());
        assert!(!state.observe(true, true, 2.3)); // reconnect cooldown
        assert!(!state.observe(false, true, 5.0));
        assert!(state.observe(true, true, 5.1));
        assert!(state.progress(6.6).is_none());
        assert!(!state.observe(false, false, 7.0));
        assert!(!state.observe(true, false, 8.5));
        assert!(!state.observe(true, true, 9.0)); // foregrounding alone is silent
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn procedural_cues_are_short_valid_pcm_and_not_clipped() {
        for (cue, frames) in [(Cue::Click, 1560), (Cue::Ready, 17280)] {
            let bytes = wav(cue);
            assert_eq!(&bytes[0..4], b"RIFF");
            assert_eq!(&bytes[8..16], b"WAVEfmt ");
            assert_eq!(&bytes[36..40], b"data");
            assert_eq!(bytes.len(), 44 + frames * 2);
            assert_eq!(i16::from_le_bytes([bytes[44], bytes[45]]), 0);
            let peak = bytes[44..].chunks_exact(2).map(|x| i16::from_le_bytes([x[0], x[1]]).unsigned_abs()).max().unwrap();
            assert!(peak > 1000 && peak < 22000, "peak {peak}");
            assert!(rustudio_engine::audio::Audio::length(&bytes).is_some());
        }
    }
}
