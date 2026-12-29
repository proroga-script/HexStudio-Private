//! Offscreen inspection. Submit all quadrants on one editor tick so even a
//! moving scene has the same transforms and lighting throughout the sheet.
use std::sync::mpsc::TryRecvError;

use glam::{Mat3, Vec3};
use image::{imageops, RgbaImage};
use rbx_dom_weak::types::Ref;
use rustudio_core::{
    mech,
    time::{Duration, Instant},
};
use rustudio_render::{
    camera::Camera,
    render::{FrameReadback, LineVertex},
    scene,
};
use serde_json::{json, Value as J};

use super::{
    fields, integer, number,
    spatial::{self, Bounds},
    string, target, tree, vec3, Editor, Step, ToolResult, R,
};
use crate::mcp::{exec::base64, Op};

mod overlay;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod validation;

const SHEET: [&str; 4] = ["front", "right", "top", "isometric"];

struct Options {
    size: [u32; 2],
    multi: bool,
    preset: String,
    position: Option<Vec3>,
    aim: Option<Vec3>,
    fov: f32,
    grid: bool,
    axes: bool,
    bounds: bool,
    hide_gizmos: bool,
    wireframe: bool,
}

fn direction(name: &str) -> R<Vec3> {
    // Match the editor's view selector (Roblox Front is -Z).
    Ok(match name {
        "front" => Vec3::NEG_Z,
        "back" => Vec3::Z,
        "right" => Vec3::X,
        "left" => Vec3::NEG_X,
        "top" => Vec3::Y,
        "bottom" => Vec3::NEG_Y,
        "isometric" => Vec3::new(1., 1., -1.),
        "three_quarter" => Vec3::new(1., 0.6, -1.5),
        _ => return Err(format!("preset: unknown camera {name:?}")),
    })
}

impl Options {
    fn parse(a: &J, multi: bool) -> R<Self> {
        let mut keys = vec![
            "width",
            "height",
            "focus_target",
            "fov",
            "hide_gizmos",
            "show_grid",
            "show_axes",
            "show_bounds",
            "wireframe",
        ];
        if !multi {
            keys.extend(["preset", "camera_position", "look_at"]);
        }
        fields(a, &keys)?;
        let min = if multi { 128 } else { 64 };
        let size = [
            integer(a, "width", 1024, min, 2048)?,
            integer(a, "height", 1024, min, 2048)?,
        ];
        if multi && size.iter().any(|v| v % 2 != 0) {
            return Err("width/height: a 2x2 sheet requires even dimensions".into());
        }
        let flag = |k: &str, default| -> R<bool> {
            a.get(k).map_or(Ok(default), |v| {
                v.as_bool().ok_or_else(|| format!("{k}: expected boolean"))
            })
        };
        let preset = if a.get("preset").is_some() {
            string(a, "preset")?
        } else {
            "three_quarter"
        };
        direction(preset)?;
        let position = a
            .get("camera_position")
            .map(|v| vec3(v, "camera_position"))
            .transpose()?;
        let aim = a.get("look_at").map(|v| vec3(v, "look_at")).transpose()?;
        if position.is_some() && a.get("preset").is_some() {
            return Err("camera_position: conflicts with preset".into());
        }
        let fov = a
            .get("fov")
            .map(|v| number(v, "fov", 1., 120.))
            .transpose()?
            .unwrap_or(mech::FOV_DEG);
        Ok(Self {
            size,
            multi,
            preset: preset.into(),
            position,
            aim,
            fov,
            grid: flag("show_grid", false)?,
            axes: flag("show_axes", false)?,
            bounds: flag("show_bounds", false)?,
            hide_gizmos: flag("hide_gizmos", true)?,
            wireframe: flag("wireframe", false)?,
        })
    }

    fn camera(&self, name: &str, b: Bounds) -> R<Camera> {
        let aim = self.aim.map(|p| p.as_dvec3()).unwrap_or_else(|| b.center());
        let back = if let Some(pos) = self.position {
            (pos.as_dvec3() - aim)
                .try_normalize()
                .ok_or("camera_position: must differ from look_at")?
                .as_vec3()
        } else {
            direction(name)?.normalize()
        };
        let up = if back.y.abs() > 0.9999 { Vec3::NEG_Z } else { Vec3::Y };
        let right = up.cross(back).normalize();
        let mut camera = Camera {
            focus: aim.as_vec3(),
            focus_d: aim,
            fov_deg: self.fov,
            ..Default::default()
        };
        camera.set_rotation(Mat3::from_cols(right, back.cross(right), back));
        let pos = if let Some(pos) = self.position {
            pos.as_dvec3()
        } else {
            let aspect = f64::from(self.size[0]) / f64::from(self.size[1]);
            let tan = (f64::from(self.fov).to_radians() / 2.).tan() * 0.8;
            // Solve both perspective inequalities for distance for every
            // corner, including its signed depth relative to the aim point.
            let mut distance = f64::from(mech::NEAR);
            for corner in b.corners() {
                let rel = corner - aim;
                let dx = rel.dot(camera.right().as_dvec3()).abs() / (tan * aspect);
                let dy = rel.dot(camera.up().as_dvec3()).abs() / tan;
                distance = distance.max(rel.dot(back.as_dvec3()) + dx.max(dy).max(f64::from(mech::NEAR) * 1.01));
            }
            aim + back.as_dvec3() * distance
        };
        camera.pos = pos.as_vec3();
        camera.pos_d = pos;
        if !camera.pos.is_finite() || camera.pos.abs().max_element() > super::COORD_LIMIT || camera.pos == camera.focus
        {
            return Err("camera_position: view is outside renderer precision".into());
        }
        Ok(camera)
    }
}

// Limit guides to the visible frustum before the line pass. Some MSAA
// backends rasterize long lines crossing the eye plane as wide streaks.
fn visible_lines(lines: &[LineVertex], camera: &Camera, size: [u32; 2]) -> Vec<LineVertex> {
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0] as f32, size[1] as f32));
    let vp = camera.view_proj_reverse_z_rel(rect).as_dmat4();
    let planes = |p: glam::DVec3| {
        let c = vp * (p - camera.pos_d()).extend(1.);
        [c.w + c.x, c.w - c.x, c.w + c.y, c.w - c.y, c.w - c.z]
    };
    let mut out = Vec::new();
    'segment: for line in lines.chunks_exact(2) {
        let a = Vec3::from(line[0].pos).as_dvec3();
        let b = Vec3::from(line[1].pos).as_dvec3();
        let (mut lo, mut hi) = (0f64, 1f64);
        for (u, v) in planes(a).into_iter().zip(planes(b)) {
            if u < 0. && v < 0. {
                continue 'segment;
            }
            if u < 0. {
                lo = lo.max(u / (u - v));
            }
            if v < 0. {
                hi = hi.min(u / (u - v));
            }
        }
        if lo < hi {
            out.push(LineVertex {
                pos: a.lerp(b, lo).as_vec3().to_array(),
                ..line[0]
            });
            out.push(LineVertex {
                pos: a.lerp(b, hi).as_vec3().to_array(),
                ..line[1]
            });
        }
    }
    out
}

struct View {
    name: String,
    camera: Camera,
    pixels: FrameReadback,
}

struct Sheet {
    image: RgbaImage,
    views: Vec<View>,
    metadata: J,
    bounds: Bounds,
    next: usize,
}

impl Sheet {
    fn collect(&mut self, opt: &Options) -> R<bool> {
        while let Some(view) = self.views.get(self.next) {
            let (w, h, mut rgba) = match view.pixels.try_recv() {
                Err(TryRecvError::Empty) => return Ok(false),
                Err(TryRecvError::Disconnected) => return Err("GPU readback disconnected".into()),
                Ok(result) => result?,
            };
            let cols = if opt.multi { 2 } else { 1 };
            if [w * cols, h * cols] != opt.size {
                return Err(format!("renderer returned unexpected dimensions {w} x {h}"));
            }
            for p in rgba.chunks_exact_mut(4) {
                p[3] = 255;
            }
            let mut tile = RgbaImage::from_raw(w, h, rgba).ok_or("invalid GPU buffer length")?;
            if opt.bounds {
                overlay::bounds(&mut tile, &view.camera, self.bounds);
            }
            if opt.axes {
                overlay::axes(&mut tile, &view.camera);
            }
            if opt.multi {
                overlay::label(&mut tile, &view.name.to_ascii_uppercase());
            }
            let i = self.next as u32;
            imageops::replace(&mut self.image, &tile, i64::from(i % cols * w), i64::from(i / cols * h));
            self.next += 1;
        }
        Ok(true)
    }

    fn encode(self) -> R<ToolResult> {
        use image::ImageEncoder;
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                self.image.as_raw(),
                self.image.width(),
                self.image.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| format!("PNG: {e}"))?;
        let mut result = ToolResult::structured(self.metadata);
        result
            .content
            .insert(0, json!({"type":"image","mimeType":"image/png","data":base64(&png)}));
        Ok(result)
    }
}

pub(crate) struct Capture {
    options: Options,
    doc_id: u64,
    root: Ref,
    started: Instant,
    sheet: Option<Sheet>,
    #[cfg(not(target_arch = "wasm32"))]
    encoding: Option<std::sync::mpsc::Receiver<R<ToolResult>>>,
}

pub(super) fn start(ed: &Editor, a: &J, multi: bool) -> R<Step> {
    let options = Options::parse(a, multi)?;
    let d = &ed.game.doc;
    let root = target(d, a, "focus_target")?;
    if !d.workspace().is_some_and(|ws| root == ws || d.in_world(ws, root)) {
        return Err("focus_target: expected Workspace or a descendant".into());
    }
    if ed.game.render_state.is_none() || ed.game.renderer.is_none() {
        return Err("capture requires a rendering device (unavailable with --no-render)".into());
    }
    let capture = Capture {
        options,
        doc_id: d.id,
        root,
        started: Instant::now(),
        sheet: None,
        #[cfg(not(target_arch = "wasm32"))]
        encoding: None,
    };
    Ok(Step::Wait(Op::Capture(Box::new(capture)), Duration::from_secs(55)))
}

impl Capture {
    pub(crate) fn poll(&mut self, ed: &mut Editor, ctx: &egui::Context) -> Option<ToolResult> {
        self.tick(ed, ctx).unwrap_or_else(|e| Some(super::failure(e)))
    }

    fn tick(&mut self, ed: &mut Editor, ctx: &egui::Context) -> R<Option<ToolResult>> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(rx) = &self.encoding {
            return match rx.try_recv() {
                Ok(result) => result.map(Some),
                Err(TryRecvError::Empty) => Ok(None),
                Err(TryRecvError::Disconnected) => Err("PNG encoder disconnected".into()),
            };
        }
        if ed.app_suspended {
            return Ok(None);
        }
        if self.sheet.is_none() {
            let game = &mut ed.game;
            if game.doc.id != self.doc_id || !game.doc.exists(self.root) {
                return Err("focus_target: document changed or target deleted".into());
            }
            let loading = game.prepare_capture(ctx);
            if loading && self.started.elapsed() < Duration::from_secs(20) {
                ctx.request_repaint();
                return Ok(None);
            }
            self.sheet = Some(self.submit(ed, loading)?);
        }
        let rs = ed.game.render_state.as_ref().ok_or("rendering device lost")?;
        rs.device
            .poll(egui_wgpu::wgpu::PollType::Poll)
            .map_err(|e| format!("GPU: {e}"))?;
        if let Some(sheet) = self.sheet.as_mut() {
            if !sheet.collect(&self.options)? {
                return Ok(None);
            }
        }
        let sheet = self.sheet.take().ok_or("missing capture")?;
        #[cfg(target_arch = "wasm32")]
        return sheet.encode().map(Some);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::Builder::new()
                .name("MCP PNG".into())
                .spawn(move || {
                    let _ = tx.send(sheet.encode());
                })
                .map_err(|e| format!("PNG encoder: {e}"))?;
            self.encoding = Some(rx);
            Ok(None)
        }
    }

    fn submit(&self, ed: &mut Editor, loading: bool) -> R<Sheet> {
        let opt = &self.options;
        let [width, height] = opt.size;
        let [w, h] = if opt.multi { [width / 2, height / 2] } else { opt.size };
        let bounds = spatial::required(&ed.game.doc, self.root).map_err(|e| format!("focus_target: {e}"))?;
        let mut lines = Vec::new();
        if opt.grid {
            let center = bounds.center().as_vec3();
            scene::grid_lines_at(&mut lines, mech::GRID_SPACING, [center.x, center.z]);
        }
        if !opt.hide_gizmos {
            ed.append_light_guide_lines(&mut lines);
            ed.append_explosion_guide_lines(&mut lines);
            ed.append_debug_gizmo_lines(&mut lines);
        }
        let mut views = Vec::new();
        let mut metadata = json!({"width":width,"height":height,"focus_target":tree::path(&ed.game.doc,self.root),
            "target_bounds":bounds.json(),"warnings":if loading{vec!["Some assets are still loading"]}else{vec![]}});
        let names = if opt.multi {
            SHEET.to_vec()
        } else {
            vec![opt.preset.as_str()]
        };
        let mut poses = Vec::new();
        for name in names {
            let camera = opt.camera(name, bounds)?;
            let pose = json!({"width":w,"height":h,"camera_position":camera.pos_d(),"look_at":camera.focus_d(),"fov":camera.fov_deg,
                "preset":if opt.position.is_some(){"custom"}else{name}});
            let pixels = ed
                .game
                .capture_view(
                    camera.clone(),
                    [w, h],
                    &visible_lines(&lines, &camera, [w, h]),
                    opt.wireframe,
                )
                .ok_or("renderer could not create offscreen target")?;
            views.push(View {
                name: name.into(),
                camera,
                pixels,
            });
            if opt.multi {
                poses.push(pose);
            } else if let Some(map) = pose.as_object() {
                for (k, v) in map {
                    metadata[k] = v.clone();
                }
            }
        }
        if opt.multi {
            metadata["views"] = J::Array(poses);
        }
        Ok(Sheet {
            image: RgbaImage::new(width, height),
            views,
            metadata,
            bounds,
            next: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec3;

    #[test]
    fn framing_fits_all_corners_and_preserves_poles() {
        let bounds = Bounds {
            min: DVec3::new(23., -2., -4.),
            max: DVec3::new(32., 27., 21.),
        };
        for (width, height) in [(1024, 1024), (300, 1300), (2048, 400)] {
            for name in [
                "front",
                "back",
                "right",
                "left",
                "top",
                "bottom",
                "isometric",
                "three_quarter",
            ] {
                let options =
                    Options::parse(&json!({"width":width,"height":height,"preset":name,"fov":53}), false).unwrap();
                let cam = options.camera(name, bounds).unwrap();
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width as f32, height as f32));
                let mut fill = 0f32;
                for p in bounds.corners() {
                    let screen = cam.project_rel(rect, (p - cam.pos_d()).as_vec3()).unwrap();
                    let uv = (screen - rect.center()) / rect.size();
                    fill = fill.max(uv.x.abs().max(uv.y.abs()) * 2.);
                }
                assert!((fill - 0.8).abs() < 1e-5, "{name} {width}x{height}: {fill}");
                assert!(cam.forward().dot(-direction(name).unwrap().normalize()) > 0.99999);
            }
        }
    }

    #[test]
    fn custom_view_and_rejected_inputs() {
        let b = Bounds {
            min: DVec3::ZERO,
            max: DVec3::ONE,
        };
        let opt = Options::parse(&json!({"camera_position":[1,10,3],"look_at":[1,1,3],"fov":40}), false).unwrap();
        let c = opt.camera("", b).unwrap();
        assert_eq!(c.forward(), Vec3::NEG_Y);
        assert_eq!(c.fov_deg, 40.);
        assert_eq!(opt.size, [1024, 1024]);
        for args in [
            json!({"fov":121}),
            json!({"width":2049}),
            json!({"height":0}),
            json!({"show_axes":"yes"}),
            json!({"camera_position":[1,null,3]}),
            json!({"preset":"north"}),
            json!({"unexpected":1}),
        ] {
            assert!(Options::parse(&args, false).is_err());
        }
        assert!(Options::parse(&json!({"width":257}), true).is_err());
        let opt = Options::parse(&json!({"camera_position":[1,1,1],"look_at":[1,1,1]}), false).unwrap();
        assert!(opt.camera("", b).is_err());
    }
}
