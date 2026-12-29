//! Decode a private copy of a single local container. Both backends write
//! only downscaled, numbered PNGs. Names are media PTS in microseconds.
use super::{still, ImageFormat, Path, Plan, ResultOf, Sample};
use rustudio_core::mech::reference::*;

pub(super) fn extract(data: &[u8], plan: &Plan, format: &str) -> ResultOf<Vec<Sample>> {
    #[cfg(target_os = "android")]
    let dir = tempfile::tempdir_in(rustudio_core::android_ffi::cache_dir().ok_or("Android cache unavailable")?);
    #[cfg(not(target_os = "android"))]
    let dir = tempfile::tempdir();
    let dir = dir.map_err(|e| e.to_string())?;
    std::fs::write(dir.path().join("clip"), data).map_err(|e| e.to_string())?;
    decode(dir.path(), plan, format)?;
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir.path()).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().is_none_or(|ext| ext != "png") {
            continue;
        }
        let us = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or("invalid frame PTS")?;
        if files.len() >= plan.frames {
            return Err("video decoder exceeded frame budget".into());
        }
        files.push((us, path));
    }
    files.sort_unstable();
    let start = files.first().ok_or("no video frames available")?.0;
    files
        .into_iter()
        .map(|(pts, path)| {
            let data = std::fs::read(path).map_err(|e| e.to_string())?;
            Ok((pts.abs_diff(start), still(&data, ImageFormat::Png)?))
        })
        .collect()
}

#[cfg(target_os = "android")]
fn decode(dir: &Path, plan: &Plan, _format: &str) -> ResultOf<()> {
    let request = serde_json::json!({
        "dir":dir,"frames":plan.frames,"intervalUs":plan.interval_us,"edge":PREVIEW,
        "maxPixels":MAX_VIDEO_PIXELS,"maxFrames":MAX_DECODED,"timeoutMs":TIMEOUT_S*1000
    });
    rustudio_core::android_ffi::decode_reference_video(&request.to_string())
}

#[cfg(target_os = "ios")]
fn decode(_: &Path, _: &Plan, _: &str) -> ResultOf<()> {
    Err("use an animated GIF on iOS".into())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn decode(dir: &Path, plan: &Plan, format: &str) -> ResultOf<()> {
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    // Force the detected container, keep external data references disabled,
    // and use only built-in numeric options. No shell or user-provided paths.
    let interval = plan.interval_us as f64 / 1e6;
    let filter = format!(
        "select='lt(n,{MAX_DECODED})*(isnan(prev_selected_t)+gte(t-prev_selected_t,{interval}))',scale='min(iw,{PREVIEW})':'min(ih,{PREVIEW})':force_original_aspect_ratio=decrease"
    );
    let mut child = Command::new("ffmpeg")
        .current_dir(dir)
        .args([
            "-v",
            "error",
            "-nostdin",
            "-max_alloc",
            &MAX_ALLOC.to_string(),
            "-threads",
            "1",
            "-max_pixels",
            &MAX_VIDEO_PIXELS.to_string(),
            "-protocol_whitelist",
            "file",
            "-f",
            format,
            "-t",
            "12",
            "-i",
            "clip",
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-dn",
            "-vf",
            &filter,
            "-frames:v",
            &plan.frames.to_string(),
            "-threads",
            "1",
            "-fps_mode",
            "passthrough",
            "-enc_time_base",
            "1:1000000",
            "-frame_pts",
            "1",
            "%d.png",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("video needs ffmpeg on this computer: {e}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => {
                return Err(
                    "video decode failed (use a supported MP4/WebM, at most 2,073,600 pixels, and ffmpeg 5.1+)".into(),
                )
            }
            Ok(None) if start.elapsed() < Duration::from_secs(TIMEOUT_S) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("video decoder timed out or stopped".into());
            }
        }
    }
}
