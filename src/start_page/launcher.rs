//! The launcher is a view of the Start Page. Library keeps the complete
//! desktop/mobile browsers, their search, layout preferences and menus.
use std::path::PathBuf;

use egui::{pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2};
use rustudio_account::cloud::RecentPlace;
use rustudio_engine::ti;

use super::{ago, black_hole, elide, recent_files::FileCard, unix_now, Do, Editor, Entry};

const WHITE: Color32 = Color32::WHITE;
const BLACK: Color32 = Color32::BLACK;
const MATTE: Color32 = Color32::from_rgb(8, 8, 10);
const RAISED: Color32 = Color32::from_rgb(24, 24, 27);
const BORDER: Color32 = Color32::from_rgb(39, 39, 42);
const MUTED: Color32 = Color32::from_rgb(161, 161, 170);
const COSMIC: Color32 = Color32::from_rgb(135, 159, 255);

#[derive(Clone, Copy)]
struct Effects {
    motion: bool,
    sounds: bool,
}

#[derive(Default)]
pub(super) struct Launcher {
    pub(super) library: bool,
    templates: bool,
    startup: Option<Startup>,
    // Snapshot the short list on entry. Don't stat files or read the cloud
    // history from disk at animation frequency.
    recent: Option<Recent>,
}

#[derive(Clone, Copy)]
enum Startup {
    Plugins,
    Workspace,
    Ready(f64),
}

struct Recent {
    files: Vec<(PathBuf, FileCard)>,
    cloud: Vec<RecentPlace>,
}

fn bold(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("bold".into()))
}

fn icon(p: &Painter, center: Pos2, size: f32, name: &str, color: Color32) {
    ti::paint_with_instance_tint(p, Rect::from_center_size(center, Vec2::splat(size)), name, color, Some(color));
}

// A point-up hexagon with two interlocking strokes forming an H.
fn emblem(p: &Painter, c: Pos2, r: f32) {
    let at = |x, y| c + vec2(x, y) * r;
    let stroke = Stroke::new(r * 0.155, WHITE);
    p.add(egui::Shape::closed_line(
        vec![at(0., -1.), at(0.866, -0.5), at(0.866, 0.5), at(0., 1.), at(-0.866, 0.5), at(-0.866, -0.5)],
        stroke,
    ));
    for x in [-0.32, 0.32] {
        p.line_segment([at(x, -0.46), at(x, 0.46)], stroke);
    }
    p.line_segment([at(-0.32, 0.14), at(0.32, -0.14)], stroke);
}

fn splash(ui: &Ui, phase: Startup, opacity: f32, motion: bool) {
    let status = match phase {
        Startup::Plugins => "Loading plugins…",
        Startup::Workspace => "Preparing workspace…",
        Startup::Ready(_) => "Workspace ready",
    };
    let screen = ui.ctx().content_rect();
    let mut p = ui.painter().clone();
    p.set_opacity(opacity);
    p.rect_filled(screen, 0., BLACK);
    let c = screen.center();
    let scale = (screen.height() / 210.).min(screen.width() / 280.).min(1.);
    let pulse = if motion { (ui.ctx().time() * 3.).sin() as f32 } else { 0.0 };
    emblem(&p, c - vec2(0., 40. * scale), (31. + pulse * 1.4) * scale);
    p.text(c + vec2(0., 20. * scale), Align2::CENTER_CENTER, "HexStudio", bold(34. * scale), WHITE);
    let y = c.y + 62. * scale;
    let bar = Rect::from_center_size(pos2(c.x, y), vec2(210. * scale, 2.));
    p.rect_filled(bar, 1., BORDER);
    // Indeterminate until the first plugin tick and Start Page setup finish.
    let mut progress = bar;
    if !matches!(phase, Startup::Ready(_)) {
        progress.set_width(bar.width() * 0.32);
        progress = progress.translate(vec2((1. + pulse) * bar.width() * 0.34, 0.));
    }
    p.rect_filled(progress, 1., WHITE);
    p.text(pos2(c.x, y + 20. * scale), Align2::CENTER_CENTER, status, FontId::proportional(13. * scale), MUTED);
    ui.ctx().request_repaint();
}

pub(super) fn opening(ctx: &egui::Context, name: &str, parsing: bool) {
    egui::Modal::new(egui::Id::new("start_opening_modal"))
        .backdrop_color(Color32::from_black_alpha(205))
        .frame(egui::Frame::new().fill(MATTE).stroke(Stroke::new(1., BORDER)).corner_radius(10).inner_margin(22.))
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 72.).clamp(80., 280.));
            ui.vertical_centered(|ui| {
                ui.add(egui::Spinner::new().size(24.).color(WHITE));
                ui.add_space(10.);
                ui.label(egui::RichText::new(name).color(WHITE).size(18.));
                ui.label(egui::RichText::new(if parsing { "Loading project…" } else { "Opening project…" }).color(MUTED));
            });
        });
}

impl Editor {
    fn launcher_effects(&self) -> Effects {
        Effects { motion: !self.start.layout.reduce_motion, sounds: !self.start.layout.mute_launcher_sounds }
    }

    pub(crate) fn begin_launcher(&mut self, ui: &Ui) -> bool {
        if !self.start.visible
            || self.start.launcher.library
            || self.ui.setup_open
            || !self.harness.plain()
            || self.place_loading()
        {
            return false;
        }
        let loading = !self.harness.plugins_started && !self.harness.no_plugins;
        let phase = if loading { Startup::Plugins } else { Startup::Workspace };
        self.start.launcher.startup = Some(phase);
        splash(ui, phase, 1., self.launcher_effects().motion);
        true
    }

    pub(super) fn launcher_back_button(&mut self, ui: &mut Ui) {
        if ui.button("←  Home").on_hover_text("Return to the HexStudio launcher").clicked() {
            self.start.launcher = Launcher::default();
        }
    }

    pub(super) fn launcher_ui(&mut self, ui: &mut Ui, insets: [f32; 4], touch: bool, todo: &mut Vec<Do>) {
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let [left, top, right, bottom] = insets;
        let caption = !touch && screen.width() >= 680. && crate::window_chrome::enabled();
        let safe = Rect::from_min_max(
            screen.min + vec2(left, if caption { top.max(32.) } else { top }),
            screen.max - vec2(right, bottom),
        );
        ui.painter().rect_filled(screen, 0., BLACK);
        if !safe.is_positive() {
            return;
        }
        let effects = self.launcher_effects();
        let stacked = safe.width() < 680.;
        let pad = (safe.width() * 0.06).clamp(14., 100.).min(safe.width() * 0.25);
        let width = if stacked { (safe.width() - 2. * pad).min(430.) } else { (safe.width() * 0.32).clamp(270., 410.) };
        let x = if stacked { safe.center().x - width * 0.5 } else { safe.left() + pad };
        let header = (if safe.height() < 550. { 56.0_f32 } else { 88.0_f32 }).min(safe.height() * 0.5);
        let art = if stacked {
            let h = (safe.height() * 0.29).min(width * 0.72).min((safe.height() - header - 52.0).max(0.0));
            Rect::from_min_size(pos2(safe.left(), safe.top() + header), vec2(safe.width(), h))
        } else {
            Rect::from_min_max(pos2(x + width - pad * 0.5, safe.top() + header * 0.85), safe.max)
        };
        if let Some(rs) = &self.game.render_state {
            black_hole::paint(ui.painter(), art, stacked, rs.target_format, effects.motion, touch);
        }
        if matches!(self.start.launcher.startup, Some(Startup::Plugins | Startup::Workspace)) {
            ui.disable();
            ui.set_opacity(1.);
        }
        if caption {
            let mut bar = screen;
            bar.max.y = bar.top() + 32.;
            bar.max.x -= crate::window_chrome::WIDTH;
            crate::window_chrome::drag(ui, bar);
            if crate::window_chrome::caption_buttons(ui, 32., true) {
                self.ui_action(&ctx, "exit");
            }
        }
        let top = if stacked { art.bottom() } else { safe.top() + header };
        let content = Rect::from_min_max(pos2(x, top), pos2(x + width, safe.bottom()));
        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(content).id_salt("launcher"));
        body.set_clip_rect(content);
        body.style_mut().spacing.scroll = egui::style::ScrollStyle::floating();
        body.spacing_mut().item_spacing.y = 10.;
        body.visuals_mut().widgets.hovered.fg_stroke.color = WHITE;
        body.visuals_mut().widgets.active.fg_stroke.color = WHITE;
        body.visuals_mut().widgets.inactive.fg_stroke.color = MUTED;
        self.launcher_header(ui, safe.shrink2(vec2(pad, 0.)), header, todo);
        self.start_template_drops(ui);
        let templates = self.start.launcher.templates;
        egui::ScrollArea::vertical().id_salt(("launcher-list", templates)).auto_shrink([false, false]).show(
            &mut body,
            |ui| {
                ui.add_space(if stacked { 6. } else { ((content.height() - 480.) * 0.32).max(10.) });
                if templates {
                    self.launcher_templates(ui, todo);
                } else {
                    self.launcher_home(ui, touch, todo);
                }
                ui.add_space(20.);
            },
        );

        // The first launcher pass prepares the GPU pipeline. Start the
        // fade on the following pass so a slow compile cannot skip it.
        match self.start.launcher.startup {
            Some(Startup::Plugins) => {
                splash(ui, Startup::Workspace, 1., effects.motion);
                self.start.launcher.startup = Some(Startup::Workspace);
            }
            Some(Startup::Workspace) => {
                splash(ui, Startup::Ready(ctx.time()), 1., effects.motion);
                self.start.launcher.startup = Some(Startup::Ready(ctx.time()));
            }
            Some(Startup::Ready(start)) => {
                let t = ((ctx.time() - start) / 0.55).clamp(0., 1.) as f32;
                if t >= 1. || !effects.motion {
                    self.start.launcher.startup = None;
                } else {
                    splash(ui, Startup::Ready(start), 1. - t * t * (3. - 2. * t), effects.motion);
                }
            }
            _ => {}
        }
    }

    fn launcher_header(&mut self, ui: &mut Ui, area: Rect, height: f32, todo: &mut Vec<Do>) {
        let effects = self.launcher_effects();
        let p = ui.painter();
        let y = area.top() + height * 0.5;
        let small = area.width() < 510.;
        let size = if area.width() < 260. {
            (area.width() * 0.065).min(16.)
        } else if small {
            19.
        } else {
            27.
        };
        emblem(p, pos2(area.left() + size * 0.6, y), size * 0.61);
        let title_y = if area.width() < 385. { y - 7. } else { y };
        let title = p.text(pos2(area.left() + size * 1.55, title_y), Align2::LEFT_CENTER, "HexStudio", bold(size), WHITE);
        let (mcp_color, mcp_text) = self.mcp_status_text();
        let mut right = area.right();
        let step = if small { ((right - title.right() - 3.) / 4.).clamp(1., 38.) } else { 44. };
        for (id, glyph, label) in [
            ("account", "user", "Account"),
            ("settings", "settings", "Settings"),
            ("mcp.button", "plug-connected", "MCP"),
            ("library", "books", "Library"),
        ] {
            let show_label = !small && matches!(id, "library" | "mcp.button");
            let w = if show_label {
                if id == "library" {
                    97.
                } else {
                    80.
                }
            } else {
                step
            };
            let rect = Rect::from_center_size(pos2(right - w * 0.5, y), vec2(w, 38.));
            let resp = ui.interact(rect, ui.id().with(id), Sense::click());
            let hover = interact(&resp, label, effects);
            p.rect_filled(rect.shrink(1.), 6., RAISED.gamma_multiply(hover));
            let color = Color32::from_gray(205).lerp_to_gamma(WHITE, hover);
            if show_label {
                icon(p, pos2(rect.left() + 20., y), 19., glyph, color);
                p.text(pos2(rect.left() + 36., y), Align2::LEFT_CENTER, label, FontId::proportional(14.), color);
            } else {
                icon(p, rect.center(), 20., glyph, color);
            }
            if id == "mcp.button" && rect.width() >= 30. {
                p.circle_filled(pos2(rect.left() + 27., y - 9.), 2.7, mcp_color);
            }
            self.ui_rects.insert(id, rect);
            let tip = match id {
                "mcp.button" => format!("MCP · {mcp_text}"),
                "account" => self.game.account.profile().map_or_else(|| "Sign in".to_owned(), |a| format!("@{}", a.name)),
                "library" => "Browse projects, cloud experiences and tools".to_owned(),
                _ => "Studio Settings".to_owned(),
            };
            if resp.on_hover_text(tip).clicked() {
                match id {
                    "library" => self.start.launcher.library = true,
                    "mcp.button" => self.mcp.panel_open = !self.mcp.panel_open,
                    "account" => todo.push(Do::Account),
                    _ => todo.push(Do::Settings),
                }
            }
            right -= w;
        }
        let version = concat!("v", env!("CARGO_PKG_VERSION"));
        let text = p.layout_no_wrap(version.into(), FontId::monospace(11.), MUTED);
        let badge = Rect::from_min_size(pos2(title.right() + 12., y - 11.), vec2(text.size().x + 14., 22.));
        if title_y < y {
            p.galley(pos2(title.left(), y + 5.), text, MUTED);
        } else if badge.right() < right {
            p.rect(badge, 5., MATTE, Stroke::new(1., BORDER), StrokeKind::Inside);
            p.galley(badge.center() - text.size() * 0.5, text, MUTED);
        }
    }

    fn launcher_home(&mut self, ui: &mut Ui, touch: bool, todo: &mut Vec<Do>) {
        let effects = self.launcher_effects();
        let shortcut = |key: &'static str| crate::studio_ui::shortcut_label(if touch { "" } else { key });
        if row(ui, "plus", "New Project", None, &shortcut("Ctrl+N"), true, effects).clicked() {
            todo.push(Do::Template(self.start.default_template()));
        }
        if row(ui, "folder-open", "Open Project", None, &shortcut("Ctrl+O"), false, effects).clicked() {
            todo.push(Do::OpenFile(None));
        }
        if row(ui, "layout-grid", "Templates", None, "", false, effects).clicked() {
            self.start.launcher.templates = true;
        }

        ui.horizontal_wrapped(|ui| {
            let changed = ui.checkbox(&mut self.start.layout.reduce_motion, egui::RichText::new("Reduce motion").color(MUTED)).changed();
            #[cfg(not(target_arch = "wasm32"))]
            let changed = ui.checkbox(&mut self.start.layout.mute_launcher_sounds, egui::RichText::new("Mute menu sounds").color(MUTED)).changed() || changed;
            if changed {
                if let Err(e) = self.start.layout.save() { ui.label(egui::RichText::new(e).color(WHITE)); }
                ui.ctx().request_repaint();
            }
        });

        if let Some(err) = self
            .start
            .open_error
            .as_ref()
            .or(self.cloud.open_error.as_ref())
            .or_else(|| self.start.tpl_note.as_ref().filter(|(_, error)| *error).map(|(s, _)| s))
        {
            ui.label(egui::RichText::new(err).color(WHITE));
        }

        ui.add_space(22.);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::hover());
        ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Recent Projects", bold(17.), WHITE);
        if ui.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) {
            self.start.launcher.recent = None;
        }
        let recent = self.start.launcher.recent.take().unwrap_or_else(|| Recent {
            files: self.ui.recent.iter().take(4).map(|p| (p.clone(), FileCard::new(p))).collect(),
            cloud: self.cloud.cache.recent(),
        });
        if (self.ui.recent.len() > recent.files.len() || recent.cloud.len() > 4) && r.width() >= 225. {
            let rect = Rect::from_center_size(r.right_center() - vec2(33., 0.), vec2(66., 28.));
            let resp = ui.interact(rect, ui.id().with("all-recent"), Sense::click());
            let hover = interact(&resp, "View all", effects);
            let color = MUTED.lerp_to_gamma(WHITE, hover);
            ui.painter().text(rect.right_center(), Align2::RIGHT_CENTER, "View all", FontId::proportional(14.), color);
            if resp.clicked() {
                let key = if self.ui.recent.len() > recent.files.len() { "files" } else { "recent" };
                self.start.search.clear();
                self.start.open_page(key);
                todo.push(Do::Jump(key.to_owned()));
            }
        }
        if recent.files.is_empty() && recent.cloud.is_empty() {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 80.), Sense::hover());
            let p = ui.painter();
            p.rect(rect, 8., MATTE, Stroke::new(1., BORDER), StrokeKind::Inside);
            icon(p, rect.left_center() + vec2(27., 0.), 23., "history", MUTED);
            let font = FontId::proportional(14.);
            let label = elide(p, "No recent projects yet", &font, rect.width() - 65.);
            p.text(rect.left_center() + vec2(52., 0.), Align2::LEFT_CENTER, label, font, MUTED);
        }
        for (file, item) in &recent.files {
            let glyph = if item.is_dir { "folder" } else { "cube" };
            let resp = ui
                .scope(|ui| {
                    if !item.exists {
                        ui.multiply_opacity(0.62);
                    }
                    row(ui, glyph, &item.name, Some(&item.sub), "", false, effects)
                })
                .inner;
            self.recent_file_actions(resp, file, item, todo);
        }
        let now = unix_now();
        for place in recent.cloud.iter().take(4) {
            let o = &place.origin;
            let name = if o.name.is_empty() { &o.experience } else { &o.name };
            let subtitle = format!("Roblox · {}", ago(now, place.opened_at));
            if row(ui, "world", name, Some(&subtitle), "", false, effects).clicked() {
                todo.push(Do::Cloud(o.place_id, false));
            }
        }
        if !todo.iter().any(|action| matches!(action, Do::ForgetFile(_))) {
            self.start.launcher.recent = Some(recent);
        }
    }

    fn launcher_templates(&mut self, ui: &mut Ui, todo: &mut Vec<Do>) {
        let effects = self.launcher_effects();
        if row(ui, "arrow-left", "Back to projects", None, "", false, effects).clicked() {
            self.start.launcher.templates = false;
        }
        ui.add_space(12.);
        ui.label(egui::RichText::new("Templates").font(bold(17.)).color(WHITE));
        if let Some((note, _)) = &self.start.tpl_note {
            ui.label(egui::RichText::new(note).color(MUTED));
        }
        let signed = self.game.account.signed_in();
        let mut sign_in = false;
        for entry in self.start.tpl.entries(&self.start.templates) {
            if self.start.tpl.is_hidden(&entry) {
                continue;
            }
            let kind = match &entry {
                Entry::Roblox(t) if !signed && !self.start.template_available_signed_out(t.place_id) => {
                    sign_in = true;
                    continue;
                }
                Entry::Roblox(t) => t.kind.label(),
                Entry::Custom(_) => "Custom",
            };
            if row(ui, "stack-2", entry.name(), Some(kind), "", false, effects).clicked() {
                todo.push(match entry {
                    Entry::Roblox(t) => Do::Template(t),
                    Entry::Custom(c) => Do::TemplateCustom(c),
                });
            }
        }
        if row(ui, "plus", "Add template", None, "", false, effects).clicked() {
            todo.push(Do::TemplateAdd);
        }
        if sign_in && row(ui, "user", "Sign in for more", None, "", false, effects).clicked() {
            todo.push(Do::Account);
        }
    }
}

fn interact(resp: &Response, label: &str, effects: Effects) -> f32 {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, resp.enabled(), label));
    if resp.hovered() {
        resp.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if effects.sounds && resp.clicked() {
        crate::mcp::feedback::play(crate::mcp::feedback::Cue::Click);
    }
    let active = resp.hovered() || resp.has_focus();
    if effects.motion { resp.ctx.animate_bool_with_time(resp.id, active, 0.14) } else if active { 1.0 } else { 0.0 }
}

fn row(ui: &mut Ui, glyph: &str, name: &str, detail: Option<&str>, shortcut: &str, primary: bool, effects: Effects) -> Response {
    let height = if detail.is_some() { 64. } else { 52. };
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let hover = interact(&resp, name, effects);
    let p = ui.painter();
    let down = resp.is_pointer_button_down_on();
    let press = if effects.motion { resp.ctx.animate_bool_with_time(resp.id.with("press"), down, 0.1) } else if down { 1.0 } else { 0.0 };
    let (bg, fg, border) = if primary {
        let value = if down { 186 } else { (255. - 30. * hover) as u8 };
        (Color32::from_gray(value), BLACK, WHITE)
    } else {
        let base = Color32::from_rgba_unmultiplied(12, 12, 14, 223);
        (if down { BORDER } else { base.lerp_to_gamma(RAISED, hover) }, WHITE, BORDER.lerp_to_gamma(COSMIC, hover))
    };
    let paint_rect = r.shrink((press * 1.2).min(r.width().min(r.height()) * 0.2));
    p.rect(paint_rect, 8., bg, Stroke::new(1., border), StrokeKind::Inside);
    // A clipped, inexpensive energy accent. Never moves the hit target or
    // scales its text, and requests no extra idle animation.
    if hover > 0.01 || press > 0.01 {
        let alpha = (0.46 * hover + 0.38 * press).clamp(0.0, 1.0);
        let accent = if primary { Color32::from_rgb(72, 88, 184) } else { COSMIC };
        let y = paint_rect.bottom() - 2.5;
        let half = ((paint_rect.width() - 18.0).max(0.0) * (0.15 + 0.35 * hover)).max(0.0);
        p.line_segment([pos2(paint_rect.center().x - half, y), pos2(paint_rect.center().x + half, y)], Stroke::new(1.4, accent.gamma_multiply(alpha)));
    }
    let y = r.center().y;
    icon(p, pos2(r.left() + 27., y), 21., glyph, fg);
    let x = r.left() + 54.;
    let mut end = r.right() - 16.;
    if !shortcut.is_empty() && r.width() >= 240. {
        let color = if primary { Color32::from_gray(80) } else { MUTED };
        let hint = p.text(pos2(end, y), Align2::RIGHT_CENTER, shortcut, FontId::monospace(12.), color);
        end = hint.left() - 6.;
    } else if detail.is_some() || glyph == "layout-grid" {
        icon(p, pos2(end - 7., y), 17., if detail.is_some() { "arrow-up-right" } else { "chevron-right" }, MUTED);
        end -= 26.;
    }
    let line = |text: &str, dy: f32, font, color| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width((end - x).max(0.));
        let galley = p.layout_job(job);
        p.galley(pos2(x, y + dy - galley.size().y * 0.5), galley, color);
    };
    if let Some(sub) = detail {
        line(name, -10., bold(15.), fg);
        line(sub, 11., FontId::proportional(13.), MUTED);
    } else {
        line(name, 0., bold(17.), fg);
    }
    resp
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::app::{Harness, RustudioApp};

    fn draw(ctx: &egui::Context, ed: &mut Editor, size: Vec2, click: Option<Pos2>) -> (egui::FullOutput, Vec<Do>) {
        let mut raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), ..Default::default() };
        if let Some(pos) = click {
            raw.events.push(egui::Event::PointerMoved(pos));
            for pressed in [true, false] {
                raw.events.push(egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: egui::Modifiers::NONE,
                });
            }
        }
        let mut actions = vec![];
        let mut output = ctx.run_ui(raw, |ui| {
            ed.launcher_ui(ui, [0.; 4], size.x < 680., &mut actions);
        });
        output.textures_delta.clear();
        (output, actions)
    }

    fn label(out: &egui::FullOutput, name: &str) -> Rect {
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == name => {
                    let r = t.visual_bounding_rect();
                    assert!(s.clip_rect.contains_rect(r), "{name} clipped at {:?}", s.clip_rect);
                    Some(r)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {name}"))
    }

    #[test]
    fn launcher_actions_dispatch_on_desktop_and_phone() {
        let ctx = egui::Context::default();
        let mut app = RustudioApp::new_in(&ctx, None, None, None, Harness::test_empty(), false);
        let ed = &mut app.ed;
        for size in [vec2(1280., 800.), vec2(320., 640.), vec2(740., 360.), vec2(280., 480.)] {
            ed.show_start_page();
            let (out, _) = draw(&ctx, ed, size, None);
            let new = label(&out, "New Project");
            let open = label(&out, "Open Project");
            let templates = label(&out, "Templates");
            assert!(new.bottom() < open.top() && open.bottom() < templates.top());
            assert!(label(&out, "HexStudio").right() < ed.ui_rects["library"].left());
            let (_, actions) = draw(&ctx, ed, size, Some(new.center()));
            assert!(matches!(actions.as_slice(), [Do::Template(t)] if *t == ed.start.default_template()));
            let (_, actions) = draw(&ctx, ed, size, Some(open.center()));
            assert!(matches!(actions.as_slice(), [Do::OpenFile(None)]));
            draw(&ctx, ed, size, Some(templates.center()));
            assert!(ed.start.launcher.templates);
        }
    }

    #[test]
    fn reduced_motion_does_not_change_launcher_hit_targets() {
        let ctx = egui::Context::default();
        let mut app = RustudioApp::new_in(&ctx, None, None, None, Harness::test_empty(), false);
        let ed = &mut app.ed;
        ed.show_start_page();
        let size = vec2(320., 640.);
        ed.start.layout.reduce_motion = false;
        let (out, _) = draw(&ctx, ed, size, None);
        let ordinary = label(&out, "New Project");
        ed.start.layout.reduce_motion = true;
        let (out, _) = draw(&ctx, ed, size, None);
        assert_eq!(label(&out, "New Project"), ordinary);
        let (_, actions) = draw(&ctx, ed, size, Some(ordinary.center()));
        assert!(matches!(actions.as_slice(), [Do::Template(t)] if *t == ed.start.default_template()));
    }

    #[test]
    fn only_interactive_startup_fades_into_the_launcher() {
        let ctx = egui::Context::default();
        let mut app = RustudioApp::new_in(&ctx, None, None, None, Harness::test_empty(), false);
        let ed = &mut app.ed;
        ed.show_start_page();
        let size = vec2(900., 600.);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            assert!(!ed.begin_launcher(ui));
            ed.harness.run.no_ui = false;
            ed.harness.no_plugins = false;
            assert!(ed.begin_launcher(ui));
        });
        output.textures_delta.clear();
        label(&output, "Loading plugins…");
        ed.harness.plugins_started = true;
        label(&draw(&ctx, ed, size, None).0, "Preparing workspace…");
        label(&draw(&ctx, ed, size, None).0, "Workspace ready");
        let mut out = ctx.run_ui(egui::RawInput { time: Some(ctx.time() + 1.), ..Default::default() }, |ui| {
            ed.launcher_ui(ui, [0.; 4], false, &mut vec![]);
        });
        out.textures_delta.clear();
        assert!(ed.start.launcher.startup.is_none());
        ed.show_start_page();
        assert!(ed.start.launcher.startup.is_none());
    }

    #[test]
    fn recent_card_reuses_open_file_action() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let path = file.path().to_owned();
        let ctx = egui::Context::default();
        let mut app = RustudioApp::new_in(&ctx, None, None, None, Harness::test_empty(), false);
        let ed = &mut app.ed;
        ed.ui.recent = vec![path.clone()];
        ed.show_start_page();
        let size = vec2(1100., 800.);
        let (out, _) = draw(&ctx, ed, size, None);
        let card = label(&out, path.file_name().unwrap().to_str().unwrap());
        let (_, actions) = draw(&ctx, ed, size, Some(card.center()));
        assert!(matches!(actions.as_slice(), [Do::OpenFile(Some(p))] if p == &path));
    }
}
