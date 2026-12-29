//! Fixed camera sequences. Sample the game scene once per requested instant,
//! submit all angles together, then drain that batch before the next instant.
//! Late samples retain their measured timestamp instead of being backdated.
use super::*;
use crate::mcp::reference;
use rustudio_core::mech::validation::*;
use std::collections::VecDeque;

struct Frame {
    at: f64,
    preset: String,
    expected: Option<J>,
    camera: Option<Camera>,
}

struct Limits {
    mae: f64,
    iou: f64,
    alignment: f64,
    lag: f64,
}

impl Limits {
    fn parse(a: &J) -> R<Self> {
        let limit = |key: &str, default, max| {
            a.get(key)
                .map_or(Some(default), J::as_f64)
                .filter(|x| (0.0..=max).contains(x))
                .ok_or_else(|| format!("{key} must be 0–{max}"))
        };
        Ok(Self {
            mae: limit("max_rgb_mae", MAX_MAE, 1.)?,
            iou: limit("min_iou", MIN_IOU, 1.)?,
            alignment: limit("max_alignment", MAX_ALIGNMENT, 2.)?,
            lag: limit("max_lag_ms", MAX_LAG_MS, MAX_TIME_MS)?,
        })
    }

    fn problems(&self, lag: f64, metrics: &J) -> Vec<&'static str> {
        let mut issues = Vec::new();
        if lag.abs() > self.lag {
            issues.push("timing");
        }
        if !metrics.is_null() {
            if metrics["rgb_mae"].as_f64().is_none_or(|e| e > self.mae) {
                issues.push("appearance");
            }
            if metrics["silhouette_iou"].as_f64().is_none_or(|e| e < self.iou) {
                issues.push("silhouette");
            }
            if metrics["alignment"].as_f64().is_none_or(|e| e > self.alignment) {
                issues.push("alignment");
            }
        }
        issues
    }
}

fn frames(a: &J, opt: &Options) -> R<Vec<Frame>> {
    let defaults = SHEET.map(|preset| json!({"preset":preset}));
    let list = match a.get("frames") {
        Some(v) => v
            .as_array()
            .filter(|v| (1..=MAX_FRAMES).contains(&v.len()))
            .ok_or("expected 1–12 frames")?
            .as_slice(),
        None => &defaults,
    };
    let mut plan = Vec::<Frame>::new();
    for f in list {
        if !f.is_object() {
            return Err("each frame must be an object".into());
        }
        let prev = plan.last().map_or(0., |p| p.at);
        let at = f
            .get("timestamp_ms")
            .map_or(Some(0.), J::as_f64)
            .filter(|t| (prev..=MAX_TIME_MS).contains(t))
            .ok_or("timestamps must be ordered within 0–15000 ms")?;
        let preset = f
            .get("preset")
            .map_or(Some("front"), J::as_str)
            .ok_or("invalid preset")?;
        direction(preset)?;
        if plan.iter().rev().take_while(|p| p.at == at).count() >= MAX_VIEWS
            || plan.iter().any(|p| p.at == at && p.preset == preset)
        {
            return Err("use up to four distinct angles per timestamp".into());
        }
        let expected = f.get("signature").cloned();
        if let Some(sig) = &expected {
            // Validate before touching the GPU.
            reference::compare(sig, sig)?;
        }
        let camera = match (f.get("camera_position"), f.get("look_at")) {
            (None, None) => None,
            (Some(pos), Some(aim)) => {
                let options = Options::parse(
                    &json!({"camera_position":pos,"look_at":aim,"fov":opt.fov,
                    "width":opt.size[0],"height":opt.size[1]}),
                    false,
                )?;
                Some(options.camera(
                    preset,
                    Bounds {
                        min: glam::DVec3::ZERO,
                        max: glam::DVec3::ONE,
                    },
                )?)
            }
            _ => return Err("supply camera_position and look_at together".into()),
        };
        plan.push(Frame {
            at,
            preset: preset.to_owned(),
            expected,
            camera,
        });
    }
    Ok(plan)
}

struct PendingView {
    index: usize,
    pixels: FrameReadback,
    measured_ms: f64,
    wall_ms: f64,
}

pub(crate) struct Validation {
    options: Options,
    limits: Limits,
    doc: u64,
    root: Ref,
    mode: &'static str,
    initialized: Instant,
    origin: Option<(Instant, f64)>,
    plan: Vec<Frame>,
    pending: VecDeque<PendingView>,
    results: Vec<J>,
    warnings: Vec<&'static str>,
}

pub(crate) fn start(ed: &Editor, a: &J) -> R<Step> {
    if ed.mcp.pending.iter().any(|p| matches!(p.op, Op::Validation(_))) {
        return Err("a validation pass is already in progress".into());
    }
    fields(
        a,
        &[
            "width",
            "height",
            "focus_target",
            "fov",
            "frames",
            "max_rgb_mae",
            "min_iou",
            "max_alignment",
            "max_lag_ms",
        ],
    )?;
    let w = integer(a, "width", DEFAULT_EDGE, 64, MAX_EDGE)?;
    let h = integer(a, "height", DEFAULT_EDGE, 64, MAX_EDGE)?;
    let mut size = json!({"width":w,"height":h});
    if let Some(fov) = a.get("fov") {
        size["fov"] = fov.clone();
    }
    let options = Options::parse(&size, false)?;
    let limits = Limits::parse(a)?;
    let plan = frames(a, &options)?;
    let d = &ed.game.doc;
    let root = target(d, a, "focus_target")?;
    if !d.workspace().is_some_and(|ws| root == ws || d.in_world(ws, root)) {
        return Err("focus_target must be in Workspace".into());
    }
    if ed.game.render_state.is_none() || ed.game.renderer.is_none() {
        return Err("validation requires a rendering device".into());
    }
    let state = Validation {
        options,
        limits,
        doc: d.id,
        root,
        mode: ed.mcp_mode(),
        initialized: Instant::now(),
        origin: None,
        plan,
        pending: VecDeque::new(),
        results: vec![],
        warnings: vec![],
    };
    Ok(Step::Wait(Op::Validation(Box::new(state)), Duration::from_secs(55)))
}

impl Validation {
    pub(crate) fn poll(&mut self, ed: &mut Editor, ctx: &egui::Context) -> Option<ToolResult> {
        self.tick(ed, ctx).unwrap_or_else(|e| Some(ToolResult::error(e)))
    }

    fn tick(&mut self, ed: &mut Editor, ctx: &egui::Context) -> R<Option<ToolResult>> {
        if ed.app_suspended
            || !ed.mcp.settings.groups.read
            || self.mode != ed.mcp_mode()
            || self.doc != ed.game.doc.id
            || !ed.game.doc.exists(self.root)
        {
            return Err("validation interrupted by suspension, permission, session or target change".into());
        }
        let game = &mut ed.game;
        let rs = game.render_state.as_ref().ok_or("rendering device lost")?;
        if !self.pending.is_empty() {
            rs.device
                .poll(egui_wgpu::wgpu::PollType::Poll)
                .map_err(|e| e.to_string())?;
            while let Some(p) = self.pending.front() {
                let (w, h, mut rgba) = match p.pixels.try_recv() {
                    Ok(result) => result?,
                    Err(TryRecvError::Empty) => return Ok(None),
                    Err(TryRecvError::Disconnected) => return Err("readback disconnected".into()),
                };
                if [w, h] != self.options.size {
                    return Err("unexpected validation image dimensions".into());
                }
                for px in rgba.chunks_exact_mut(4) {
                    px[3] = 255;
                }
                let img = RgbaImage::from_raw(w, h, rgba).ok_or("invalid validation buffer")?;
                let frame = &self.plan[p.index];
                let camera = frame.camera.as_ref().ok_or("missing camera")?;
                let signature = reference::signature(&img);
                let metrics = frame
                    .expected
                    .as_ref()
                    .map(|e| reference::compare(e, &signature))
                    .transpose()?
                    .unwrap_or_default();
                let lag = p.measured_ms - frame.at;
                let issues = self.limits.problems(lag, &metrics);
                self.results.push(
                    json!({"preset":frame.preset,"timestamp_ms":frame.at,"actual_ms":p.measured_ms,
                    "wall_ms":p.wall_ms,"wall_error_ms":p.wall_ms-frame.at,"timing_error_ms":lag,"signature":signature,"metrics":metrics,
                    "camera_position":camera.pos_d(),"look_at":camera.focus_d(),"issues":issues}),
                );
                self.pending.pop_front();
            }
        }
        if self.results.len() == self.plan.len() {
            return self.finish().map(Some);
        }
        let index = self.results.len();
        let due = self.plan[index].at;
        let play_ms = game.play.as_ref().map_or(0., |p| p.time * 1000.);
        if let Some((start, initial_ms)) = self.origin {
            // Schedule against the same clock as the comparison. On a slow
            // device simulation can advance more slowly than wall time.
            let elapsed = if game.play.is_some() {
                play_ms - initial_ms
            } else {
                start.elapsed().as_secs_f64() * 1000.
            };
            if elapsed < due {
                return Ok(None);
            }
        }
        let loading = game.prepare_capture(ctx);
        if self.origin.is_none() {
            if loading && self.initialized.elapsed() < Duration::from_secs(20) {
                ctx.request_repaint();
                return Ok(None);
            }
            // Fit just once so following a moving target cannot erase motion.
            if self.plan.iter().any(|f| f.camera.is_none()) {
                let bounds = spatial::required(&game.doc, self.root)?;
                for f in &mut self.plan {
                    if f.camera.is_none() {
                        f.camera = Some(self.options.camera(&f.preset, bounds)?);
                    }
                }
            }
            self.origin = Some((Instant::now(), play_ms));
            if due > 0. {
                return Ok(None);
            }
        }
        if loading && self.warnings.is_empty() {
            self.warnings.push("Some assets were still loading");
        }
        let (start, initial_ms) = self.origin.ok_or("missing sequence origin")?;
        let wall_ms = start.elapsed().as_secs_f64() * 1000.;
        let measured_ms = if game.play.is_some() {
            play_ms - initial_ms
        } else {
            wall_ms
        };
        for (i, f) in self
            .plan
            .iter()
            .enumerate()
            .skip(index)
            .take_while(|(_, f)| f.at == due)
        {
            let camera = f.camera.clone().ok_or("missing validation camera")?;
            let pixels = game
                .capture_validation_view(camera, self.options.size)
                .ok_or("offscreen capture unavailable")?;
            self.pending.push_back(PendingView {
                index: i,
                pixels,
                measured_ms,
                wall_ms,
            });
        }
        ctx.request_repaint();
        Ok(None)
    }

    fn finish(&mut self) -> R<ToolResult> {
        let mut remaining = Vec::new();
        for (i, (f, r)) in self.plan.iter().zip(&mut self.results).enumerate() {
            if f.expected.is_some() {
                // Distinguish a late capture from animation phase mismatch:
                // estimate the nearest reference pose in this same view.
                if let Some(shift) = phase_shift(&self.plan, f, &r["signature"])? {
                    r["nearest_pose_shift_ms"] = json!(shift);
                    if shift.abs() > self.limits.lag {
                        r["issues"].as_array_mut().unwrap().push(json!("animation_phase"));
                    }
                }
            }
            if r["issues"].as_array().is_some_and(|a| !a.is_empty()) {
                remaining.push(json!({"frame":i,"issues":r["issues"]}));
            }
        }
        let compared = self.plan.iter().filter(|f| f.expected.is_some()).count();
        Ok(ToolResult::structured(json!({"frames":self.results,"mode":self.mode,
            "clock":if self.mode=="edit" {"wall"} else {"simulation"},
            "width":self.options.size[0],"height":self.options.size[1],"fov":self.options.fov,
            "compared":compared,"passed":(compared>0).then_some(remaining.is_empty() && self.warnings.is_empty()),
            "remaining":remaining,"warnings":self.warnings})))
    }
}

fn phase_shift(plan: &[Frame], f: &Frame, actual: &J) -> R<Option<f64>> {
    let mut scores = Vec::new();
    for other in plan.iter().filter(|v| v.preset == f.preset) {
        if let Some(sig) = &other.expected {
            let diff = reference::compare(sig, actual)?;
            scores.push((diff["rgb_mae"].as_f64().ok_or("invalid score")?, other.at - f.at));
        }
    }
    scores.sort_by(|a, b| a.0.total_cmp(&b.0));
    // A static or repeated pose is ambiguous.
    Ok((scores.len() >= 2 && scores[0].0 < scores[1].0).then(|| scores[0].1))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validation_rejects_bad_plans_and_reports_real_pose_offset() {
        let opt = Options::parse(&json!({}), false).unwrap();
        for a in [
            json!({"frames":[]}),
            json!({"frames":[{"timestamp_ms":20},{}]}),
            json!({"frames":[{"signature":"bad"}]}),
            json!({"frames":[{"preset":"unknown"}]}),
            json!({"frames":[{},{}]}),
            json!({"frames":[{"timestamp_ms":15001}]}),
        ] {
            assert!(frames(&a, &opt).is_err());
        }
        let a = reference::signature(&RgbaImage::new(64, 64));
        let b = reference::signature(&RgbaImage::from_pixel(64, 64, image::Rgba([255; 4])));
        let plan = frames(
            &json!({"frames":[{"signature":a},{"timestamp_ms":100,"signature":b}]}),
            &opt,
        )
        .unwrap();
        assert_eq!(phase_shift(&plan, &plan[1], &a).unwrap(), Some(-100.));
        let limits = Limits::parse(&json!({})).unwrap();
        assert_eq!(
            limits.problems(100., &reference::compare(&a, &b).unwrap()),
            ["timing", "appearance", "silhouette", "alignment"]
        );
    }
}
