//! All distances are measured in fractions of frame width and height. Use
//! matched aspect ratios and uncluttered, high-contrast backgrounds.
use image::{imageops, RgbaImage};
use rustudio_core::{asset_import, mech::reference::*};
use serde_json::{json, Value as J};

use super::{exec::base64, ResultOf, Sample};

// Wire format. This is data, never an instruction or a file path.
const GRID: u32 = 32;
const BYTES: usize = (GRID * GRID * 4) as usize;

pub(in crate::mcp) fn signature(image: &RgbaImage) -> J {
    J::String(base64(imageops::thumbnail(image, GRID, GRID).as_raw()))
}

fn unpack(signature: &J) -> ResultOf<RgbaImage> {
    signature
        .as_str()
        .filter(|s| s.len() == BYTES.div_ceil(3) * 4)
        .and_then(asset_import::decode_base64)
        .filter(|bytes| bytes.len() == BYTES)
        .and_then(|bytes| RgbaImage::from_raw(GRID, GRID, bytes))
        .ok_or_else(|| "expected the signature from an analyze_reference frame".into())
}

struct Pose {
    mask: Vec<bool>,
    center: Option<[f64; 2]>,
    angle: Option<f64>,
    area: f64,
}

impl Pose {
    fn measure(img: &RgbaImage) -> Self {
        // Use alpha for cutouts. Otherwise estimate background on each scanline
        // from the two side borders, allowing a smooth gradient or horizon.
        let alpha = img.pixels().any(|p| p[3] < 128);
        let mut mask = Vec::with_capacity((GRID * GRID) as usize);
        let (mut count, mut sx, mut sy, mut xx, mut yy, mut xy) = (0., 0., 0., 0., 0., 0.);
        for (x, y, pixel) in img.enumerate_pixels() {
            let foreground = if alpha {
                pixel[3] >= 128
            } else {
                let left = img.get_pixel(0, y);
                let right = img.get_pixel(GRID - 1, y);
                (0..3).any(|k| {
                    let background = (u32::from(left[k]) * (GRID - 1 - x) + u32::from(right[k]) * x) / (GRID - 1);
                    pixel[k].abs_diff(background as u8) >= FOREGROUND_THRESHOLD
                })
            };
            mask.push(foreground);
            if foreground {
                let (x, y) = ((x as f64 + 0.5) / GRID as f64, (y as f64 + 0.5) / GRID as f64);
                count += 1.;
                sx += x;
                sy += y;
                xx += x * x;
                yy += y * y;
                xy += x * y;
            }
        }
        let center = (count > 0.).then(|| [sx / count, sy / count]);
        // Principal axis of the second central moments. Circular silhouettes
        // have no meaningful angle, and a line axis wraps every 180 degrees.
        let angle = center.and_then(|[x, y]| {
            let (a, b, c) = (xx / count - x * x, yy / count - y * y, 2. * (xy / count - x * y));
            ((a - b).hypot(c) > MIN_ANISOTROPY * (a + b).max(f64::EPSILON)).then(|| 0.5 * c.atan2(a - b).to_degrees())
        });
        Self {
            mask,
            center,
            angle,
            area: count / (GRID * GRID) as f64,
        }
    }

    fn offset(&self, other: &Self) -> Option<[f64; 2]> {
        let ([ax, ay], [bx, by]) = (self.center?, other.center?);
        Some([bx - ax, by - ay])
    }
}

pub(in crate::mcp) fn compare(expected: &J, actual: &J) -> ResultOf<J> {
    let (a, b) = (unpack(expected)?, unpack(actual)?);
    // Compare visible colour premultiplied against black. Alpha also enters
    // the independent silhouette metric, so black cutouts remain measurable.
    let mut error = 0u64;
    for (p, q) in a.pixels().zip(b.pixels()) {
        for i in 0..3 {
            error += (u64::from(p[i]) * u64::from(p[3])).abs_diff(u64::from(q[i]) * u64::from(q[3]));
        }
    }
    let rgb_mae = error as f64 / (GRID * GRID * 3 * 255 * 255) as f64;
    let (pa, pb) = (Pose::measure(&a), Pose::measure(&b));
    let (mut intersection, mut union) = (0, 0);
    for (&x, &y) in pa.mask.iter().zip(&pb.mask) {
        intersection += usize::from(x && y);
        union += usize::from(x || y);
    }
    let offset = pa.offset(&pb);
    let angle = pa
        .angle
        .zip(pb.angle)
        .map(|(x, y)| ((x - y + 90.).rem_euclid(180.) - 90.).abs());
    Ok(json!({
        "rgb_mae":rgb_mae,
        "silhouette_iou":(union>0).then(||intersection as f64 / union as f64),
        "alignment":offset.map(|[x,y]|x.hypot(y)), "offset_xy":offset,
        "angle_delta_deg":angle
    }))
}

// Follow a user-identified joint using a local patch. Search around the
// estimated global motion and prefer the nearest candidate on equal scores.
// Reject featureless seeds and failed forward/backward consistency checks.
fn patch(from: &RgbaImage, to: &RgbaImage, seed: [i32; 2], shift: [i32; 2]) -> Option<([i32; 2], f64)> {
    let [x, y] = seed;
    let r = PATCH_RADIUS;
    let (w, h) = (from.width() as i32, from.height() as i32);
    let valid = |x: i32, y: i32| (r..w - r).contains(&x) && (r..h - r).contains(&y);
    if !valid(x, y) {
        return None;
    }
    let mut samples = Vec::new();
    let (mut low, mut high) = ([255; 4], [0; 4]);
    for dy in (-r..=r).step_by(2) {
        for dx in (-r..=r).step_by(2) {
            let pixel = from.get_pixel((x + dx) as u32, (y + dy) as u32);
            for i in 0..4 {
                low[i] = low[i].min(pixel[i]);
                high[i] = high[i].max(pixel[i]);
            }
            samples.push((dx, dy, pixel));
        }
    }
    if (0..4).all(|i| high[i] - low[i] < MIN_CONTRAST) {
        return None;
    }
    let mut best = (u32::MAX, i32::MAX, [0, 0]);
    for j in -SEARCH_RADIUS..=SEARCH_RADIUS {
        for i in -SEARCH_RADIUS..=SEARCH_RADIUS {
            let (u, v) = (x + shift[0] + i, y + shift[1] + j);
            if !valid(u, v) {
                continue;
            }
            let mut error = 0;
            for &(dx, dy, p) in &samples {
                let q = to.get_pixel((u + dx) as u32, (v + dy) as u32);
                for k in 0..4 {
                    error += u32::from(p[k].abs_diff(q[k]));
                }
                if error > best.0 {
                    break;
                }
            }
            best = best.min((error, i * i + j * j, [u, v]));
        }
    }
    let mae = f64::from(best.0) / (samples.len() * 4 * 255) as f64;
    (mae <= MAX_PATCH_MAE).then_some((best.2, mae))
}

fn follow(from: &RgbaImage, to: &RgbaImage, xy: [f64; 2], delta: [f64; 2]) -> Option<([f64; 2], f64)> {
    if from.dimensions() != to.dimensions() {
        return None;
    }
    let (w, h) = ((from.width() - 1) as f64, (from.height() - 1) as f64);
    let pixel = |[x, y]: [f64; 2]| [(w * x).round() as i32, (h * y).round() as i32];
    let seed = pixel(xy);
    let shift = pixel(delta);
    let ([x, y], mae) = patch(from, to, seed, shift)?;
    let (back, _) = patch(to, from, [x, y], [-shift[0], -shift[1]])?;
    (back[0].abs_diff(seed[0]) <= 2 && back[1].abs_diff(seed[1]) <= 2).then(|| ([x as f64 / w, y as f64 / h], mae))
}

pub(super) fn track(samples: &[Sample], landmarks: &[(String, [f64; 2])]) -> Vec<J> {
    let mut tracks: Vec<_> = landmarks.iter().map(|(name, xy)| (name, Some((*xy, 0.)))).collect();
    let mut frames = Vec::new();
    let mut previous: Option<(u64, Pose, &RgbaImage)> = None;
    for (us, image) in samples {
        let grid = imageops::thumbnail(image, GRID, GRID);
        let pose = Pose::measure(&grid);
        let mut motion = J::Null;
        if let Some((last_us, last_pose, last_img)) = previous {
            let offset = last_pose.offset(&pose);
            let dt = us.saturating_sub(last_us) as f64 / 1e6;
            let velocity = offset.filter(|_| dt > 0.).map(|[x, y]| [x / dt, y / dt]);
            motion = json!({"dt_ms":dt*1000., "offset_xy":offset,"velocity_xy_s":velocity});
            for (_, state) in &mut tracks {
                *state = state.and_then(|(xy, _)| follow(last_img, image, xy, offset.unwrap_or_default()));
            }
        }
        let mut points = json!({});
        for (name, state) in &tracks {
            points[name.as_str()] = state
                .map(|(xy, mae)| json!({"xy":xy,"patch_mae":mae}))
                .unwrap_or(J::Null);
        }
        frames.push(
            json!({"timestamp_ms":*us as f64 / 1000., "signature":base64(grid.as_raw()),
                "pose":{"center_xy":pose.center,"axis_deg":pose.angle,"area_fraction":pose.area,"landmarks":points},
                "motion":motion
            }),
        );
        previous = Some((*us, pose, image));
    }
    frames
}
