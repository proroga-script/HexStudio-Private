//! Bounded, offline analysis. A signature is a small copy of a frame, so the
//! client can repeat comparisons without a path, persistent cache or session ID.
mod metrics;
mod video;

use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use image::{imageops, AnimationDecoder, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use rustudio_core::{asset_import, mech::reference::*};
use serde_json::{json, Value as J};

use super::{exec, server::ToolResult, Op, Step};
pub(super) use metrics::{compare, signature};

pub(super) const PROPS: &str = r#"{
    "source":{"type":"string","description":"Absolute path on this device or base64 data URI, up to 12 MiB decoded. PNG/JPEG/BMP, GIF, MP4 or WebM (platform codec on Android, ffmpeg on desktop)."},
    "frames":{"type":"integer","minimum":1,"maximum":12,"description":"Maximum previews to extract, default 8."},
    "interval_ms":{"type":"integer","minimum":0,"maximum":1000,"description":"Minimum spacing, starting at the first frame. Default 0 takes successive frames."},
    "landmarks":{"type":"object","maxProperties":16,"additionalProperties":{"type":"array","minItems":2,"maxItems":2,"items":{"type":"number","minimum":0,"maximum":1}},"description":"Optional names mapped to first-frame [x,y] in 0–1 from top left. Seed on distinctive patches, e.g. a wrist marker. Lost tracks return null."}
}"#;

type Sample = (u64, RgbaImage); // microseconds from first sample
type ResultOf<T> = Result<T, String>;

struct Plan {
    frames: usize,
    interval_us: u64,
    landmarks: Vec<(String, [f64; 2])>,
}

impl Plan {
    fn from_args(a: &J) -> ResultOf<Self> {
        let frames = a
            .get("frames")
            .map_or(Some(8), J::as_u64)
            .filter(|n| (1..=MAX_FRAMES as u64).contains(n))
            .ok_or("frames must be 1–12")?;
        let interval_ms = a
            .get("interval_ms")
            .map_or(Some(0), J::as_u64)
            .filter(|n| *n <= 1000)
            .ok_or("interval_ms must be 0–1000")?;
        let mut landmarks = Vec::new();
        if let Some(l) = a.get("landmarks") {
            let points = l
                .as_object()
                .filter(|p| p.len() <= LANDMARKS)
                .ok_or("expected up to 16 named landmarks")?;
            for (name, xy) in points {
                let xy: [f64; 2] = serde_json::from_value(xy.clone()).map_err(|_| "expected [x, y] landmark")?;
                if name.is_empty() || name.len() > 64 || !xy.iter().all(|n| (0.0..=1.0).contains(n)) {
                    return Err("each landmark needs a name (1–64 bytes) and [x,y] coordinates in 0–1".into());
                }
                landmarks.push((name.clone(), xy));
            }
        }
        Ok(Self {
            frames: frames as usize,
            interval_us: interval_ms * 1000,
            landmarks,
        })
    }
}

static BUSY: AtomicBool = AtomicBool::new(false);
struct DecoderGuard;
impl Drop for DecoderGuard {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

pub(super) fn start(a: &J) -> ResultOf<Step> {
    let source = exec::req(a, "source")?;
    let plan = Plan::from_args(a)?;
    if source.len() > MAX_BYTES.div_ceil(3) * 4 + 128 {
        return Err("source exceeds the 12 MiB limit".into());
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err("another reference is still decoding".into());
    }
    let guard = DecoderGuard;
    let (tx, rx) = mpsc::channel();
    let source = source.to_owned();
    std::thread::Builder::new()
        .name("mcp-reference".into())
        .spawn(move || {
            let _guard = guard;
            let result = read_source(&source).and_then(|data| analyze(&data, &plan));
            let _ = tx.send(result.unwrap_or_else(ToolResult::error));
        })
        .map_err(|e| e.to_string())?;
    Ok(Step::Wait(Op::Reference(rx), Duration::from_secs(TIMEOUT_S + 5)))
}

pub(super) fn poll(rx: &Receiver<ToolResult>) -> Option<ToolResult> {
    match rx.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Disconnected) => Some(ToolResult::error("reference decoder stopped")),
        Err(TryRecvError::Empty) => None,
    }
}

fn read_source(source: &str) -> ResultOf<Vec<u8>> {
    let bytes = if source.starts_with("data:") {
        asset_import::decode_data_uri(source).ok_or("invalid base64 data URI")?
    } else {
        let path = Path::new(source);
        if !path.is_absolute() || !path.is_file() {
            return Err("source must be an absolute path to a regular file on this device or a data URI".into());
        }
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("reading reference: {e}"))?;
        bytes
    };
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err("expected 1 byte to 12 MiB".into());
    }
    Ok(bytes)
}

fn limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(MAX_ALLOC);
    limits
}

fn thumbnail(img: RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let edge = w.max(h);
    if edge <= PREVIEW {
        return img;
    }
    imageops::thumbnail(&img, (w * PREVIEW / edge).max(1), (h * PREVIEW / edge).max(1))
}

fn still(data: &[u8], format: ImageFormat) -> ResultOf<RgbaImage> {
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    reader.limits(limits());
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_STILL_PIXELS || decoder.total_bytes() > MAX_ALLOC {
        return Err("image exceeds the 6 megapixel or 32 MiB decode budget".into());
    }
    let orientation = decoder.orientation().map_err(|e| e.to_string())?;
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    image.apply_orientation(orientation);
    Ok(thumbnail(image.into_rgba8()))
}

fn gif(data: &[u8], plan: &Plan) -> ResultOf<Vec<Sample>> {
    let start = Instant::now();
    let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(data)).map_err(|e| e.to_string())?;
    decoder.set_limits(limits()).map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    let pixels = u64::from(w) * u64::from(h);
    if pixels == 0 || pixels > u64::from(MAX_VIDEO_PIXELS) {
        return Err("GIF canvas must be between 1 and 2,073,600 pixels".into());
    }
    let mut samples = Vec::new();
    let mut t = 0;
    let mut due = 0;
    let limit = MAX_DECODED.min((MAX_GIF_PIXELS / pixels) as usize);
    for f in decoder.into_frames().take(limit) {
        if start.elapsed().as_secs() >= TIMEOUT_S {
            return Err("GIF decode timed out".into());
        }
        let frame = f.map_err(|e| e.to_string())?;
        let (n, d) = frame.delay().numer_denom_ms();
        if t >= due {
            samples.push((t, thumbnail(frame.into_buffer())));
            if samples.len() == plan.frames {
                break;
            }
            due = t + plan.interval_us;
        }
        // Preserve a zero delay. A viewer-specific playback rate would be an estimate.
        t += u64::from(n) * 1000 / u64::from(d);
    }
    Ok(samples)
}

fn analyze(data: &[u8], plan: &Plan) -> ResultOf<ToolResult> {
    let (kind, samples) = match image::guess_format(data) {
        Ok(ImageFormat::Gif) => ("gif", gif(data, plan)?),
        Ok(f @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Bmp)) => ("image", vec![(0, still(data, f)?)]),
        _ if data.get(4..8) == Some(b"ftyp") => ("mp4", video::extract(data, plan, "mov")?),
        _ if data.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) => ("webm", video::extract(data, plan, "matroska")?),
        _ => return Err("expected PNG, JPEG, BMP, GIF, MP4 or WebM".into()),
    };
    if samples.is_empty() {
        return Err("no decodable frames".into());
    }
    let mut frames = metrics::track(&samples, &plan.landmarks);
    let mut images = Vec::new();
    for (frame, (_, image)) in frames.iter_mut().zip(&samples) {
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png).map_err(|e| e.to_string())?;
        frame["preview_size"] = json!([image.width(), image.height()]);
        images.push(json!({"type":"image","mimeType":"image/png","data":exec::base64(png.get_ref())}));
    }
    let mut result = ToolResult::structured(json!({
        "kind":kind, "frames":frames, "requested_limit":plan.frames,
        "notes":"Previews follow frame order. Times from first decoded frame. Positions are fractions from top left. Pose is a 2D silhouette estimate (alpha or contrast with side borders) and optional local patch tracks. Null indicates unavailable or lost. Short clips or decode limits can yield fewer samples."
    }));
    result.content.extend(images);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Frame, Rgba};

    fn actor(x: u32) -> RgbaImage {
        RgbaImage::from_fn(64, 64, |i, j| {
            if (x..x + 12).contains(&i) && (16..48).contains(&j) {
                Rgba([250, 230, 40, 255])
            } else {
                Rgba([0, 0, 0, 255])
            }
        })
    }

    #[test]
    fn image_data_uri_produces_compact_signature_and_preview() {
        let mut png = Cursor::new(Vec::new());
        actor(12).write_to(&mut png, ImageFormat::Png).unwrap();
        let src = format!("data:image/png;base64,{}", exec::base64(png.get_ref()));
        let result = analyze(&read_source(&src).unwrap(), &Plan::from_args(&json!({})).unwrap()).unwrap();
        let report = result.structured.unwrap();
        assert_eq!(report["kind"], "image");
        assert_eq!(report["frames"][0]["timestamp_ms"], 0.);
        assert_eq!(report["frames"][0]["signature"], signature(&actor(12)));
        assert!(report["frames"][0]["signature"].as_str().unwrap().len() < 6000);
        assert_eq!(result.content[1]["mimeType"], "image/png");
    }

    #[test]
    fn gif_durations_drive_motion_and_pose() {
        let mut data = Vec::new();
        {
            let mut writer = image::codecs::gif::GifEncoder::new(&mut data);
            for (pos, delay) in [(12, 40), (16, 80), (20, 40)] {
                writer
                    .encode_frame(Frame::from_parts(
                        actor(pos),
                        0,
                        0,
                        Delay::from_numer_denom_ms(delay, 1),
                    ))
                    .unwrap();
            }
        }
        let plan = Plan::from_args(&json!({"interval_ms":50,"landmarks":{"arm":[12./63.,16./63.],"flat":[0.85,0.8]}}))
            .unwrap();
        let report = analyze(&data, &plan).unwrap().structured.unwrap();
        let frames = report["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1]["timestamp_ms"], 120.);
        assert_eq!(frames[1]["motion"]["offset_xy"], json!([0.125, 0.]));
        let tracks = &frames[1]["pose"]["landmarks"];
        assert_eq!(tracks["arm"]["xy"], json!([20. / 63., 16. / 63.]));
        assert!(tracks["flat"].is_null());
        assert_eq!(frames[1]["pose"]["axis_deg"].as_f64().unwrap().abs(), 90.);
    }

    #[test]
    fn differences_report_shift_rotation_and_missing_silhouettes() {
        let a = signature(&actor(12));
        let same = compare(&a, &a).unwrap();
        assert_eq!(same["rgb_mae"], 0.);
        assert_eq!(same["silhouette_iou"], 1.);
        assert_eq!(same["alignment"], 0.);
        let shifted = compare(&a, &signature(&actor(20))).unwrap();
        assert_eq!(shifted["offset_xy"], json!([0.125, 0.]));
        assert!(shifted["silhouette_iou"].as_f64().unwrap() < 0.5);
        assert_eq!(
            compare(&a, &signature(&imageops::rotate90(&actor(12)))).unwrap()["angle_delta_deg"],
            90.
        );
        let blank = signature(&RgbaImage::new(32, 32));
        assert_eq!(compare(&a, &blank).unwrap()["silhouette_iou"], 0.);
        assert!(compare(&blank, &blank).unwrap()["silhouette_iou"].is_null());
        assert!(compare(&blank, &a).unwrap()["alignment"].is_null());
        assert!(compare(&a, &json!("bad data")).is_err());
    }

    #[test]
    fn reject_invalid_parameters_and_oversize_media() {
        for args in [
            json!({"frames":13}),
            json!({"interval_ms":-1}),
            json!({"landmarks":{"a":[1,2]}}),
        ] {
            assert!(Plan::from_args(&args).is_err());
        }
        assert!(read_source("https://example.com/clip.mp4").is_err());
        assert!(read_source("relative.jpg").is_err());
        assert!(read_source("data:image/png;base64,***").is_err());
        let mut png = Cursor::new(Vec::new());
        RgbaImage::new(MAX_EDGE + 1, 1)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        assert!(still(png.get_ref(), ImageFormat::Png).is_err());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    #[ignore = "integration test requiring desktop ffmpeg 5.1+"]
    fn mp4_pts_and_preview_budget() {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new("ffmpeg")
            .current_dir(&dir)
            .args([
                "-v",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=10",
                "-frames:v",
                "10",
                "-c:v",
                "mpeg4",
                "-threads",
                "1",
                "source.mp4",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        let data = std::fs::read(dir.path().join("source.mp4")).unwrap();
        let plan = Plan::from_args(&json!({"frames":3,"interval_ms":150})).unwrap();
        let report = analyze(&data, &plan).unwrap().structured.unwrap();
        let frames = report["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[2]["timestamp_ms"], 400.);
        assert_eq!(frames[2]["preview_size"], json!([224, 126]));
        assert_ne!(frames[0]["signature"], frames[1]["signature"]);
    }
}
