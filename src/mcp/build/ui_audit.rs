//! Responsive ScreenGui audit: measure native layout at several device canvases.
//! This is an advisory edit-time probe, NOT a rewrite or a PlayTest.
use egui::{Pos2, Rect, Vec2};
use rbx_dom_weak::types::{Ref, Variant};
use rustudio_core::{
    assets::AssetStore,
    devices::{self, Orientation},
    doc::{self, Document},
    mech,
};
use rustudio_engine::gui::{DrawIn, Gui, GuiBox, Roots};
use rustudio_render::camera::Camera;
use serde_json::{json, Value as J};

use super::{fields, integer, number, resolve, string, tree, R};

const MAX_NODES: usize = 512;
const MAX_DEPTH: usize = 64;
const MAX_CASES: usize = 6;
const MAX_DETAILS: usize = 128;
const EDGE_TOLERANCE: f32 = 0.5;
const TOUCH_TARGET: f32 = 44.0; // advisory logical-point threshold

#[derive(Clone)]
struct Viewport {
    label: String,
    size: [f32; 2],
    // Order matches Device::safe_insets: top, bottom, left, right.
    insets: [f32; 4],
    touch: bool,
}

impl Viewport {
    fn preset(id: &str, orientation: Orientation) -> R<Self> {
        let d = devices::preset(id)
            .ok_or_else(|| format!("viewports.device: unknown device {id:?}"))?;
        let size = d.points(orientation).map(|n| n as f32);
        let i = d.safe_insets(orientation);
        let label = format!("{id}/{}", if orientation == Orientation::Portrait { "portrait" } else { "landscape" });
        Self::new(label, size, [i.top, i.bottom, i.left, i.right], d.flags().touch)
    }

    fn new(label: String, size: [f32; 2], insets: [f32; 4], touch: bool) -> R<Self> {
        if size.iter().any(|v| !v.is_finite() || *v < 128.0 || *v > 4096.0)
            || insets.iter().any(|v| !v.is_finite() || *v < 0.0 || *v > 512.0)
            || insets[0] + insets[1] >= size[1] - mech::GUI_TOP_INSET
            || insets[2] + insets[3] >= size[0]
        {
            return Err("viewport: invalid size or safe insets".into());
        }
        Ok(Self { label, size, insets, touch })
    }

    fn full(&self) -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(self.size[0], self.size[1]))
    }
    fn safe(&self) -> Rect {
        let [top, bottom, left, right] = self.insets;
        Rect::from_min_max(Pos2::new(left, top), Pos2::new(self.size[0] - right, self.size[1] - bottom))
    }

    // Mirror the play renderer's screen_root canvas convention. Unlike edit
    // viewport layout, account for ScreenInsets and the preset's safe area.
    fn canvas(&self, mode: u32) -> Rect {
        let safe = self.safe();
        match mode {
            0 => self.full(), // None
            1 => safe, // DeviceSafeInsets
            3 => Rect::from_min_max(
                Pos2::new(safe.left() + mech::gui_topbar_left(true).min(safe.width()), safe.top()),
                Pos2::new(safe.right(), safe.top() + mech::GUI_TOP_INSET),
            ), // TopbarSafeInsets (fallback topbar)
            _ => Rect::from_min_max(
                Pos2::new(safe.left(), safe.top() + mech::GUI_TOP_INSET),
                safe.max,
            ), // CoreUISafeInsets
        }
    }
}

fn viewports(a: &J) -> R<Vec<Viewport>> {
    let Some(value) = a.get("viewports") else {
        return [
            ("samsung_galaxy_a06", Orientation::Landscape),
            ("samsung_galaxy_a06", Orientation::Portrait),
            ("iphone_14", Orientation::Landscape),
            ("samsung_galaxy_tab_a8", Orientation::Landscape),
            ("hd_720", Orientation::Landscape),
            ("hd_1080", Orientation::Landscape),
        ].into_iter().map(|(id, o)| Viewport::preset(id, o)).collect();
    };
    let list = value.as_array().filter(|x| !x.is_empty() && x.len() <= MAX_CASES)
        .ok_or("viewports: expected 1 to 6 cases")?;
    list.iter().map(|v| {
        fields(v, &["device", "orientation", "width", "height", "safe_insets", "touch"])?;
        if v.get("device").is_some() {
            fields(v, &["device", "orientation"])?;
            let orientation = match v.get("orientation").map(J::as_str) {
                None | Some(Some("landscape")) => Orientation::Landscape,
                Some(Some("portrait")) => Orientation::Portrait,
                _ => return Err("orientation: expected landscape or portrait".into()),
            };
            return Viewport::preset(string(v, "device")?, orientation);
        }
        fields(v, &["width", "height", "safe_insets", "touch"])?;
        if v.get("width").is_none() || v.get("height").is_none() {
            return Err("custom viewport: width and height are required".into());
        }
        let w = integer(v, "width", 0, 128, 4096)?;
        let h = integer(v, "height", 0, 128, 4096)?;
        let mut insets = [0.0; 4];
        if let Some(i) = v.get("safe_insets") {
            let values = i.as_array().filter(|a| a.len() == 4)
                .ok_or("safe_insets: expected [top,bottom,left,right]")?;
            for (out, value) in insets.iter_mut().zip(values) {
                *out = number(value, "safe_insets", 0., 512.)?;
            }
        }
        let touch = v.get("touch").map_or(Ok(true), |t| t.as_bool().ok_or("touch: expected boolean"))?;
        Viewport::new(format!("custom {w}x{h}"), [w as f32, h as f32], insets, touch)
    }).collect()
}

fn rect_json(r: Rect) -> J {
    json!({"min":[r.min.x,r.min.y],"size":[r.width(),r.height()]})
}

// AbsolutePosition from the native walk is the unrotated rectangle about
// its transformed centre. AbsoluteRotation includes ancestors.
fn bounds(b: GuiBox, origin: Pos2) -> Option<Rect> {
    if b.pos.iter().chain(b.size.iter()).any(|v| !v.is_finite()) || !b.rot.is_finite()
        || b.size[0] <= 0. || b.size[1] <= 0.
    {
        return None;
    }
    let (s, c) = b.rot.to_radians().sin_cos();
    let half = Vec2::new(b.size[0], b.size[1]) * 0.5;
    let center = origin + Vec2::new(b.pos[0], b.pos[1]) + half;
    let extent = Vec2::new(c.abs() * half.x + s.abs() * half.y, s.abs() * half.x + c.abs() * half.y);
    Some(Rect::from_min_max(center - extent, center + extent))
}

fn outside(inner: Rect, container: Rect) -> bool {
    inner.left() < container.left() - EDGE_TOLERANCE
        || inner.right() > container.right() + EDGE_TOLERANCE
        || inner.top() < container.top() - EDGE_TOLERANCE
        || inner.bottom() > container.bottom() + EDGE_TOLERANCE
}

fn overlap(a: Rect, b: Rect) -> bool {
    let w = a.right().min(b.right()) - a.left().max(b.left());
    let h = a.bottom().min(b.bottom()) - a.top().max(b.top());
    w > 0.0 && h > 0.0
        && w * h > 0.25 * (a.width() * a.height()).min(b.width() * b.height())
}

#[derive(Clone, Copy)]
struct Candidate {
    id: Ref,
    parent: Ref,
    scrolling: bool,
    control: bool,
}

// Bound work and inspect visible GuiObjects only. ScreenGuis nested in the
// target are independent roots and can be audited separately.
fn candidates(doc: &Document, root: Ref) -> R<Vec<Candidate>> {
    let mut pending = vec![(root, Ref::none(), 0, false, true)];
    let mut n = 0;
    let mut out = Vec::new();
    while let Some((r, parent, depth, scrolling, shown)) = pending.pop() {
        n += 1;
        if n > MAX_NODES || depth > MAX_DEPTH {
            return Err("ScreenGui audit limited to 512 instances and depth 64; audit smaller screens separately".into());
        }
        let Some(inst) = doc.dom.get_by_ref(r) else { continue };
        let class = inst.class.as_str();
        if r != root && doc::is_a(class, "LayerCollector") {
            continue;
        }
        let gui_obj = doc::is_a(class, "GuiObject");
        let visible = shown && (!gui_obj || !matches!(doc.prop(r, "Visible"), Some(Variant::Bool(false))));
        if gui_obj && visible {
            out.push(Candidate {
                id: r,
                parent,
                scrolling,
                control: matches!(class, "ImageButton" | "TextButton" | "TextBox"),
            });
        }
        let scrolling = scrolling || class == "ScrollingFrame";
        // Limit the pending stack as well as the total work.
        if pending.len() + inst.children().len() + n > MAX_NODES {
            return Err("ScreenGui audit limited to 512 instances; audit smaller screens separately".into());
        }
        pending.extend(inst.children().iter().rev().map(|&child| (child, r, depth + 1, scrolling, visible)));
    }
    Ok(out)
}

fn layout(doc: &Document, root: Ref, canvas: Rect) -> Gui {
    // Isolated fresh GUI state, no camera changes, scripts, play state, or
    // editor document mutation. Roots::Widget selects just this root; the
    // root is still an actual ScreenGui and the engine walks its real GUI
    // layout (UIScale, constraints, padding, automatic sizing, UI layouts).
    let ctx = egui::Context::default();
    let mut gui = Gui::default();
    let cam = Camera::default();
    let mut assets = AssetStore::default();
    let mut out = ctx.run_ui(Default::default(), |ui| {
        let painter = ui.painter().clone();
        gui.draw(ui.ctx(), &painter, DrawIn {
            render_state: None, doc, cam: &cam, rect: canvas,
            store: &mut assets, doc_dir: None, playing: false,
            fixed_step: true, roots: Roots::Widget(root),
        });
    });
    out.textures_delta.clear();
    gui
}

pub(super) fn audit(doc: &Document, a: &J) -> R<J> {
    fields(a, &["path", "viewports"])?;
    let root = resolve(doc, string(a, "path")?, "path")?;
    if doc.class_of(root).as_deref() != Some("ScreenGui") {
        return Err("path: choose a ScreenGui in StarterGui; list screens with get_tree".into());
    }
    let starter = doc.find_child(doc.dom.root_ref(), "StarterGui")
        .ok_or("no StarterGui")?;
    if !doc.is_ancestor(starter, root) {
        return Err("path: expected a ScreenGui below StarterGui in the edit DataModel".into());
    }
    let cases = viewports(a)?;
    if matches!(doc.prop(root, "Enabled"), Some(Variant::Bool(false))) {
        return Err("ScreenGui.Enabled is false; audit the enabled screen or its working copy".into());
    }
    let mode = doc::enum_u32(doc.prop(root, "ScreenInsets")).unwrap_or(2);
    let nodes = candidates(doc, root)?;
    let mut reports = Vec::with_capacity(cases.len());
    for v in cases {
        let canvas = v.canvas(mode);
        if !canvas.is_positive() {
            return Err(format!("{}: ScreenInsets leave no usable canvas", v.label));
        }
        let gui = layout(doc, root, canvas);
        let mut count = 0usize;
        let mut details = Vec::new();
        let mut issue = |code: &str, r: Ref, detail: J| {
            count += 1;
            if details.len() < MAX_DETAILS {
                details.push(json!({"code":code,"path":tree::path(doc,r),"id":tree::id(r),"detail":detail}));
            }
        };
        let mut controls = Vec::new();
        let mut measured = 0usize;
        let mut unmeasured = 0usize;
        for c in &nodes {
            let Some(b) = gui.layout.get(&c.id).copied() else {
                // Hidden/page/layout-culling states and runtime-only GUI must
                // not be reported as missing or treated as a pass.
                unmeasured += 1;
                continue;
            };
            measured += 1;
            let Some(rect) = bounds(b, canvas.min) else {
                issue("nonpositive_or_invalid_size", c.id, json!({"size":b.size}));
                continue;
            };
            if !c.scrolling {
                if outside(rect, v.full()) {
                    issue("potential_viewport_overflow", c.id, json!({"bounds":rect_json(rect)}));
                } else if c.control && outside(rect, v.safe()) {
                    issue("control_outside_device_safe_area", c.id, json!({"bounds":rect_json(rect)}));
                }
                if c.control && mode != 3 && rect.top() < v.safe().top() + mech::GUI_TOP_INSET {
                    issue("control_near_core_topbar", c.id, json!({"bounds":rect_json(rect)}));
                }
            }
            if c.control && v.touch && (b.size[0] < TOUCH_TARGET || b.size[1] < TOUCH_TARGET) {
                issue("small_touch_target_advisory", c.id, json!({"size":b.size,"recommended_points":TOUCH_TARGET}));
            }
            if let Some(text) = b.text {
                if !b.text_fits {
                    issue("text_may_not_fit", c.id, json!({"text_bounds":text,"size":b.size}));
                }
            }
            if c.control && !c.scrolling {
                controls.push((*c, rect));
            }
        }
        // Label as potential overlap, not definite obstruction: ZIndex,
        // transparent controls, intentionally stacked menus, and shapes matter.
        for (i, (a, ra)) in controls.iter().enumerate() {
            for (b, rb) in &controls[i+1..] {
                if a.parent == b.parent && overlap(*ra, *rb) {
                    issue("potential_sibling_control_overlap", a.id,
                        json!({"other":tree::path(doc,b.id),"other_id":tree::id(b.id),"bounds":rect_json(*ra),"other_bounds":rect_json(*rb)}));
                }
            }
        }
        drop(issue);
        reports.push(json!({
            "viewport":v.label,"size":v.size,"safe_insets":v.insets,"touch":v.touch,
            "screen_canvas":rect_json(canvas),"device_safe_area":rect_json(v.safe()),
            "measured":measured,"unmeasured":unmeasured,"issue_count":count,
            "details_truncated": count > details.len(),"issues":details
        }));
    }
    Ok(json!({
        "path":tree::path(doc,root),"id":tree::id(root),
        "screen_insets":mode,"layout_mode":"native edit-time layout, preset play canvas",
        "visible_gui_objects":nodes.len(),
        "notes":[
            "Read only. No AnchorPoint, Position, Size, or layout properties were changed.",
            "Bounds, overflow and overlap are advisory: backgrounds, transitions, rotated elements and intentional overlaps can exceed the screen.",
            "Scroll-content overflow and overlap are excluded; text fit may be provisional until custom fonts load.",
            "This does not run scripts, inspect dynamic PlayerGui or confirm touch interactions, clipping, or Roblox-client parity. Verify in actual Play and on the target device."
        ],
        "viewports":reports
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_dom_weak::{InstanceBuilder, types::{UDim, UDim2, Vector2}};
    fn place() -> (Document, Ref) {
        let mut d = Document::new_place();
        let sg = d.find_child(d.dom.root_ref(), "StarterGui").unwrap();
        let screen = d.insert(sg, InstanceBuilder::new("ScreenGui").with_name("Hud"));
        (d, screen)
    }
    fn button(d: &mut Document, screen: Ref, name: &str, position: UDim2) {
        d.insert(screen, InstanceBuilder::new("TextButton").with_name(name)
            .with_property("AnchorPoint", Vector2::new(0.5, 0.5))
            .with_property("Position", position)
            .with_property("Size", UDim2::new(UDim::new(0., 100), UDim::new(0., 48))));
    }
    #[test]
    fn native_audit_detects_fixed_offsets_that_fail_only_on_small_viewports() {
        let (mut d, screen) = place();
        button(&mut d, screen, "Scaled", UDim2::new(UDim::new(0.5, 0), UDim::new(0.5, 0)));
        button(&mut d, screen, "Fixed", UDim2::new(UDim::new(0., 800), UDim::new(0., 160)));
        let before = (d.revision, d.undo_len());
        let r = audit(&d, &json!({"path":tree::path(&d,screen), "viewports":[
            {"width":360,"height":640}, {"width":1280,"height":720,"touch":false}
        ]})).unwrap();
        let views = r["viewports"].as_array().unwrap();
        assert_eq!(views[0]["measured"], 2);
        let overflow = |v: &J| v["issues"].as_array().unwrap().iter()
            .filter(|j| j["code"] == "potential_viewport_overflow")
            .map(|j| j["path"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        let small = overflow(&views[0]);
        assert_eq!(small.len(), 1);
        assert!(small[0].ends_with(".Fixed"));
        assert!(overflow(&views[1]).is_empty());
        assert_eq!(before, (d.revision, d.undo_len()));
    }
    #[test]
    fn safe_area_canvas_matches_existing_play_conventions_and_rejects_bad_input() {
        let v = Viewport::new("phone".into(), [843.,389.], [0.,0.,47.,47.], true).unwrap();
        assert_eq!(v.canvas(0).size(), Vec2::new(843.,389.));
        assert_eq!(v.canvas(1).size(), Vec2::new(749.,389.));
        assert_eq!(v.canvas(2).size(), Vec2::new(749.,331.));
        assert_eq!(v.canvas(2).min, Pos2::new(47.,58.));
        assert!(viewports(&json!({"viewports":[{"width":360,"height":640,"safe_insets":[400,300,0,0]}]})).is_err());
    }
    #[test]
    fn rotated_aabb_and_overlap() {
        let b = GuiBox { pos:[20.,10.], size:[20.,40.], rot:90., ..Default::default() };
        let r = bounds(b, Pos2::new(5.,5.)).unwrap();
        assert!((r.width()-40.).abs() < 0.01 && (r.height()-20.).abs() < 0.01);
        assert!(overlap(r, r));
        assert!(!overlap(r, r.translate(Vec2::new(100., 0.))));
    }
}
