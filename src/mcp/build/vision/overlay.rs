//! Pixel overlays after tone mapping. Small fixed glyphs keep labels crisp
//! and independent of system fonts, egui zoom and the scene's exposure.
use egui::{Pos2, Rect, Vec2};
use glam::Vec3;
use image::{Rgba, RgbaImage};
use rustudio_render::camera::Camera;

use super::Bounds;

const DARK: [u8; 4] = [13, 21, 32, 255];

fn pixel(img: &mut RgbaImage, x: i32, y: i32, color: [u8; 4]) {
    if let Some(px) = img.get_pixel_mut_checked(x as u32, y as u32) {
        *px = Rgba(color);
    }
}

fn text(img: &mut RgbaImage, s: &str, x: i32, y: i32, scale: i32, color: [u8; 4]) {
    for (i, c) in s.chars().enumerate() {
        let rows = match c {
            'F' => [31, 16, 16, 30, 16, 16, 16],
            'R' => [30, 17, 17, 30, 20, 18, 17],
            'O' => [14, 17, 17, 17, 17, 17, 14],
            'N' => [17, 25, 25, 21, 19, 19, 17],
            'T' => [31, 4, 4, 4, 4, 4, 4],
            'I' => [31, 4, 4, 4, 4, 4, 31],
            'G' => [14, 17, 16, 23, 17, 17, 14],
            'H' => [17, 17, 17, 31, 17, 17, 17],
            'P' => [30, 17, 17, 30, 16, 16, 16],
            'S' => [15, 16, 16, 14, 1, 1, 30],
            'M' => [17, 27, 21, 21, 17, 17, 17],
            'E' => [31, 16, 16, 30, 16, 16, 31],
            'C' => [15, 16, 16, 16, 16, 16, 15],
            'X' => [17, 17, 10, 4, 10, 17, 17],
            'Y' => [17, 17, 10, 4, 4, 4, 4],
            'Z' => [31, 1, 2, 4, 8, 16, 31],
            '+' => [0, 4, 4, 31, 4, 4, 0],
            _ => [0; 7],
        };
        for row in 0..7 * scale {
            for col in 0..5 * scale {
                if rows[(row / scale) as usize] & (16 >> (col / scale)) != 0 {
                    pixel(img, x + 6 * scale * i as i32 + col, y + row, color);
                }
            }
        }
    }
}

pub(super) fn label(img: &mut RgbaImage, s: &str) {
    let scale = (img.width().min(img.height()) / 220).clamp(1, 4) as i32;
    for y in 2 * scale..13 * scale {
        for x in 2 * scale..(6 * s.len() as i32 + 6) * scale {
            pixel(img, x, y, DARK);
        }
    }
    text(img, s, 4 * scale, 4 * scale, scale, [255; 4]);
}

fn line(img: &mut RgbaImage, a: Pos2, b: Pos2, color: [u8; 4]) {
    // Clip before rasterizing. A custom view can put a corner far offscreen.
    let d = b - a;
    let (mut lo, mut hi) = (0f32, 1f32);
    for (origin, step, max) in [(a.x, d.x, img.width()), (a.y, d.y, img.height())] {
        if step == 0. {
            continue;
        }
        let t0 = -origin / step;
        let t1 = (max as f32 - origin) / step;
        lo = lo.max(t0.min(t1));
        hi = hi.min(t0.max(t1));
    }
    if hi < lo {
        return;
    }
    let count = ((hi - lo) * d.length()).ceil().clamp(1., 4096.) as i32;
    for i in 0..=count {
        let p = a + d * (lo + (hi - lo) * i as f32 / count as f32);
        pixel(img, p.x.round() as i32, p.y.round() as i32, color);
    }
}

pub(super) fn bounds(img: &mut RgbaImage, camera: &Camera, b: Bounds) {
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(img.width() as f32, img.height() as f32));
    let pts = b
        .corners()
        .map(|p| camera.project_rel(rect, (p - camera.pos_d()).as_vec3()));
    for (i, pt) in pts.iter().enumerate() {
        for bit in [1, 2, 4] {
            if i & bit != 0 {
                continue;
            }
            if let (Some(a), Some(b)) = (*pt, pts[i | bit]) {
                line(img, a + Vec2::Y, b + Vec2::Y, DARK);
                line(img, a, b, [255, 204, 48, 255]);
            }
        }
    }
}

pub(super) fn axes(img: &mut RgbaImage, camera: &Camera) {
    let scale = (img.width().min(img.height()) / 440).clamp(1, 2) as i32;
    let radius = 28 * scale;
    let center = Pos2::new((radius + 2) as f32, img.height() as f32 - radius as f32 - 2.);
    for y in -radius..=radius {
        for x in -radius..=radius {
            if x * x + y * y <= radius * radius {
                pixel(img, center.x as i32 + x, center.y as i32 + y, DARK);
            }
        }
    }
    let mut labels = Vec::new();
    for (axis, label, color) in [
        (Vec3::X, "+X", [255, 99, 96, 255]),
        (Vec3::Y, "+Y", [111, 235, 123, 255]),
        (Vec3::Z, "+Z", [78, 169, 255, 255]),
    ] {
        let v = Vec2::new(camera.right().dot(axis), -camera.up().dot(axis));
        let scale_px = scale as f32;
        line(img, center, center + v * (13. * scale_px), color);
        // In side-on views two axes can project to the very same ray.
        // Keep the foreshortened strokes but separate their labels.
        let dir = v.normalized();
        let mut end = center + dir * (20. * scale_px);
        for degrees in [0f32, 45., -45., 90., -90.] {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let candidate = center + (dir * cos + dir.rot90() * sin) * (20. * scale_px);
            if labels.iter().all(|&(other, _, _)| {
                let delta: Vec2 = candidate - other;
                delta.x.abs() >= 12. * scale_px || delta.y.abs() >= 8. * scale_px
            }) {
                end = candidate;
                break;
            }
        }
        labels.push((end, label, color));
    }
    for (end, label, color) in labels {
        text(
            img,
            label,
            end.x as i32 - 5 * scale,
            end.y as i32 - 3 * scale,
            scale,
            color,
        );
    }
}
