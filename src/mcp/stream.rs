//! Pull-driven live viewport. Each frame is an ordinary, authorized MCP call.
//! Never render for a stalled reader. A single lease covers the pull, GPU map
//! callback and encoder, including late callbacks after cancellation.

use std::sync::{
    mpsc::{self, Receiver, SyncSender, TryRecvError},
    Arc, Weak,
};

use egui_wgpu::wgpu;
use rustudio_core::{
    mech::stream as limits,
    thermal::{self, ThermalPressure},
    time::{Duration, Instant},
};
use serde_json::{json, Value as J};

use super::{
    exec::{base64, req},
    server::ToolResult,
    settings::{self, Group},
    tools::ToolDef,
    Op, Step,
};
use crate::app::Editor;

pub(super) const TOOL: ToolDef = ToolDef {
    name: "stream_view",
    group: Group::Read,
    write: false,
    doc_write: false,
    description: "Live Edit or Play viewport over MCP. Call start, then repeatedly next with its stream_id for a fresh timestamped JPEG of the front view. Only one pull at a time. status reports measured throughput and target settings. stop releases the session. Idle expiry 20 s. The rate, size and JPEG quality adapt to load, thermal and link pressure. Start limits cap the preview only.",
    props: Some(r#"{
        "action":{"enum":["start","next","status","stop"]},
        "stream_id":{"type":"string","description":"Required except on start"},
        "max_fps":{"type":"integer","minimum":1,"maximum":12,"default":6},
        "max_edge":{"type":"integer","minimum":160,"maximum":800,"default":480},
        "max_kbps":{"type":"integer","minimum":128,"maximum":4000,"default":1000,"description":"Budget for base64 image payload, decimal kilobits/s"}
    }"#),
    required: &["action"],
};

fn ceiling(a: &J, key: &str, [min, default, max]: [u32; 3]) -> Result<u32, String> {
    let Some(value) = a.get(key) else { return Ok(default) };
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| format!("{key} must be an integer from {min} to {max}"))
}

struct Rate {
    fps: u32,
    edge: u32,
    kbps: u32,
    tier: usize,
    healthy: u8,
}

impl Rate {
    fn new(a: &J) -> Result<Self, String> {
        Ok(Self {
            fps: ceiling(a, "max_fps", limits::FPS)?,
            edge: ceiling(a, "max_edge", limits::EDGE)?,
            kbps: ceiling(a, "max_kbps", limits::KBPS)?,
            tier: limits::START_TIER,
            healthy: 0,
        })
    }

    fn target(&self) -> (u32, u32, u8) {
        let (edge, fps, quality) = limits::TIERS[self.tier];
        (edge.min(self.edge), fps.min(self.fps), quality)
    }

    fn cost_s(&self, bytes: usize) -> f64 {
        bytes as f64 * 8.0 / (self.kbps as f64 * 1000.0)
    }

    fn lower(&mut self) {
        self.tier = self.tier.saturating_sub(1);
        self.healthy = 0;
    }

    fn update(&mut self, bytes: usize, latency: f64, client_delay: f64, work_ms: f32, hot: bool) {
        let interval = 1.0 / self.target().1 as f64;
        if hot
            || work_ms > limits::WORK_BUDGET_MS
            || self.cost_s(bytes) > interval
            || latency > interval
            || client_delay > interval
        {
            self.lower();
        } else {
            self.healthy += 1;
            if self.healthy >= limits::RECOVERY_FRAMES {
                self.tier = (self.tier + 1).min(limits::TIERS.len() - 1);
                self.healthy = 0;
            }
        }
    }
}

fn fit([w, h]: [u32; 2], edge: u32) -> [u32; 2] {
    let side = w.max(h).max(1);
    [w, h].map(|v| ((v * edge.min(side) + side / 2) / side).max(1))
}

#[derive(Default)]
pub(super) struct State {
    active: Option<Box<Session>>,
    busy: Weak<()>,
}

impl State {
    pub(super) fn stop(&mut self) {
        self.active = None;
    }

    pub(super) fn expire(&mut self, allowed: bool, suspended: bool) {
        if !allowed
            || suspended
            || self
                .active
                .as_ref()
                .is_some_and(|s| s.last_pull.elapsed().as_secs() >= limits::IDLE_S)
        {
            self.stop();
        }
    }
}

struct Session {
    id: String,
    started: Instant,
    last_pull: Instant,
    last_sent: Option<Instant>,
    due: Instant,
    sequence: u64,
    total_bytes: u64,
    rate: Rate,
    encoder: SyncSender<Job>,
    gpu: Option<Preview>,
}

impl Session {
    fn new(a: &J) -> Result<Self, String> {
        let rate = Rate::new(a)?;
        let (encoder, rx) = mpsc::sync_channel::<Job>(1);
        std::thread::Builder::new()
            .name("hex-preview".into())
            .spawn(move || {
                for job in rx {
                    let result = job.jpeg();
                    let _ = job.reply.send(result);
                }
            })
            .map_err(|e| format!("Preview encoder could not start: {e}"))?;
        let started = Instant::now();
        Ok(Self {
            id: settings::new_token(),
            started,
            last_pull: started,
            last_sent: None,
            due: started,
            sequence: 0,
            total_bytes: 0,
            rate,
            encoder,
            gpu: None,
        })
    }

    fn status(&self) -> J {
        let elapsed = self.started.elapsed().as_secs_f64();
        let (edge, fps, quality) = self.rate.target();
        json!({
            "stream_id": self.id, "sequence": self.sequence, "elapsed_s": elapsed,
            "max_kbps": self.rate.kbps, "target_fps": fps, "target_edge": edge,
            "target_quality": quality, "payload_bytes": self.total_bytes,
            "mean_fps": self.sequence as f64 / elapsed.max(f64::EPSILON),
            "mean_payload_kbps": self.total_bytes as f64 * 0.008 / elapsed.max(f64::EPSILON),
        })
    }
}

pub(crate) struct Pull {
    id: String,
    after: u64,
    lease: Arc<()>,
    pending: Option<PendingFrame>,
}

struct PendingFrame {
    captured: Instant,
    meta: J,
    rx: Receiver<Result<String, String>>,
}

impl Editor {
    pub(super) fn mcp_stream(&mut self, a: &J) -> Result<Step, String> {
        let action = req(a, "action")?;
        let state = &mut self.mcp.stream;
        if action == "start" {
            if self.app_suspended {
                return Err("Resume HexStudio to start streaming".into());
            }
            if state.active.is_some() {
                return Err("A viewport stream is already active. Stop it or wait for idle expiry.".into());
            }
            let session = Box::new(Session::new(a)?);
            let status = session.status();
            state.active = Some(session);
            return Ok(ToolResult::structured(status).into());
        }
        let id = req(a, "stream_id")?;
        let session = state
            .active
            .as_mut()
            .filter(|s| s.id == id)
            .ok_or("Unknown or expired stream_id")?;
        match action {
            "status" => Ok(ToolResult::structured(session.status()).into()),
            "stop" => {
                let mut result = session.status();
                result["stopped"] = json!(true);
                state.stop();
                Ok(ToolResult::structured(result).into())
            }
            "next" => {
                if state.busy.upgrade().is_some() {
                    return Err("A frame is still in flight. Wait for the preceding next call.".into());
                }
                session.last_pull = Instant::now();
                let lease = Arc::new(());
                state.busy = Arc::downgrade(&lease);
                let pull = Pull {
                    id: id.to_owned(),
                    after: self.mcp_views_asked(),
                    lease,
                    pending: None,
                };
                Ok(Step::Wait(
                    Op::Stream(pull),
                    Duration::from_secs(limits::FRAME_TIMEOUT_S),
                ))
            }
            _ => Err("Use start, next, status or stop".into()),
        }
    }

    pub(super) fn mcp_poll_stream(&mut self, ctx: &egui::Context, pull: &mut Pull) -> Option<ToolResult> {
        if self.app_suspended || !self.mcp.settings.groups.read {
            self.mcp.stream.stop();
        }
        let Some(s) = self.mcp.stream.active.as_mut().filter(|s| s.id == pull.id) else {
            return Some(ToolResult::error("Viewport stream stopped, suspended or expired"));
        };
        if let Some(frame) = &mut pull.pending {
            if let Some(rs) = &self.game.render_state {
                let _ = rs.device.poll(wgpu::PollType::Poll);
            }
            let data = match frame.rx.try_recv() {
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => return Some(ToolResult::error("Preview cancelled")),
                Ok(Err(e)) => return Some(ToolResult::error(e)),
                Ok(Ok(data)) => data,
            };
            let seconds = s.rate.cost_s(data.len());
            if seconds > limits::BURST_S {
                if s.rate.tier == 0 {
                    return Some(ToolResult::error(
                        "Frame exceeds the preview bandwidth. Increase max_kbps.",
                    ));
                }
                s.rate.lower();
                pull.pending = None;
                pull.after = self.mcp_views_asked();
                ctx.request_repaint();
                return None;
            }
            let now = Instant::now();
            let latency = (now - frame.captured).as_secs_f64();
            let delay = s.last_sent.map_or(0.0, |t| (s.last_pull - t).as_secs_f64());
            // Pace both captures and emitted bytes. No credit accumulates while idle.
            let interval = Duration::from_secs_f64(1.0 / s.rate.target().1 as f64);
            s.due = (frame.captured + interval).max(now + Duration::from_secs_f64(seconds));
            s.last_sent = Some(now);
            s.sequence += 1;
            s.total_bytes += data.len() as u64;
            s.rate.update(
                data.len(),
                latency,
                delay,
                self.last_work_ms,
                thermal::pressure() >= ThermalPressure::Moderate,
            );
            let mut result = s.status();
            frame.meta["processing_ms"] = json!(latency * 1000.0);
            frame.meta["payload_bytes"] = json!(data.len());
            result["frame"] = std::mem::take(&mut frame.meta);
            let mut out = ToolResult::structured(result);
            out.content
                .insert(0, json!({"type":"image","mimeType":"image/jpeg","data":data}));
            return Some(out);
        }
        let now = Instant::now();
        if now < s.due {
            ctx.request_repaint_after(s.due - now);
            return None;
        }
        ctx.request_repaint();
        if !self.mcp_new_view(pull.after + 1) {
            return None;
        }
        let mode = self.mcp_mode();
        let client = self.mcp_front_client().map(|c| c.client_id);
        let view = if client.is_some() {
            "client"
        } else {
            self.mcp_view().unwrap_or("edit")
        };
        let mut s = self.mcp.stream.active.take()?;
        if rustudio_render::gpu_health::oom_seen() || thermal::pressure() >= ThermalPressure::Severe {
            s.rate.tier = 0;
            s.rate.healthy = 0;
        }
        let (edge, _, quality) = s.rate.target();
        pull.pending = self.mcp_read_view(|r, rs| {
            let source = r.display_view()?;
            let size = r.display_size()?;
            let dims = fit(size, edge);
            let gpu = s.gpu.get_or_insert_with(|| Preview::new(&rs.device, dims));
            let rx = gpu.capture(rs, source, dims, quality, s.encoder.clone(), pull.lease.clone());
            let meta = json!({
                "time_s": (now - s.started).as_secs_f64(), "mode": mode, "view": view, "client_id": client,
                "size": dims, "source_size": size, "quality": quality,
            });
            Some(PendingFrame {
                captured: now,
                meta,
                rx,
            })
        });
        self.mcp.stream.active = Some(s);
        None
    }
}

// Cache the small render target, staging buffer and pipeline. Never map the
// entire phone display or wait synchronously for GPU completion.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

struct Preview {
    blit: wgpu::util::TextureBlitter,
    texture: wgpu::Texture,
    read: wgpu::Buffer,
}

fn stride(width: u32) -> u32 {
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    (4 * width).div_ceil(align) * align
}

impl Preview {
    fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        let blit = wgpu::util::TextureBlitterBuilder::new(device, FORMAT)
            .sample_type(wgpu::FilterMode::Linear)
            .build();
        let (texture, read) = Self::buffers(device, size);
        Self { blit, texture, read }
    }

    fn buffers(device: &wgpu::Device, [width, height]: [u32; 2]) -> (wgpu::Texture, wgpu::Buffer) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("MCP preview"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("MCP preview staging"),
            size: (stride(width) * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        (texture, read)
    }

    fn capture(
        &mut self,
        rs: &egui_wgpu::RenderState,
        source: &wgpu::TextureView,
        size: [u32; 2],
        quality: u8,
        encoder: SyncSender<Job>,
        lease: Arc<()>,
    ) -> Receiver<Result<String, String>> {
        let device = &rs.device;
        if size != [self.texture.width(), self.texture.height()] {
            (self.texture, self.read) = Self::buffers(device, size);
        }
        let mut commands = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("MCP stream"),
        });
        self.blit.copy(
            device,
            &mut commands,
            source,
            &self.texture.create_view(&Default::default()),
        );
        commands.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride(size[0])),
                    rows_per_image: None,
                },
            },
            self.texture.size(),
        );
        let (reply, rx) = mpsc::channel();
        let read = self.read.clone();
        // Queue behind the existing render commands. The callback only copies
        // the mapped range, leaving row padding, RGB conversion and JPEG to a worker.
        rustudio_render::render_thread::perform(
            &rs.queue,
            vec![commands],
            Some(Box::new(move || {
                let buffer = read.clone();
                read.slice(..).map_async(wgpu::MapMode::Read, move |mapped| {
                    let pixels = mapped.map_err(|e| e.to_string()).and_then(|_| {
                        let result = buffer
                            .slice(..)
                            .get_mapped_range()
                            .map(|bytes| bytes.to_vec())
                            .map_err(|e| e.to_string());
                        buffer.unmap();
                        result
                    });
                    match pixels {
                        Err(e) => {
                            let _ = reply.send(Err(format!("Preview map failed: {e}")));
                        }
                        Ok(bytes) => {
                            let _ = encoder.try_send(Job {
                                bytes,
                                size,
                                quality,
                                reply,
                                _lease: lease,
                            });
                        }
                    }
                });
            })),
        );
        rx
    }
}

struct Job {
    bytes: Vec<u8>,
    size: [u32; 2],
    quality: u8,
    reply: mpsc::Sender<Result<String, String>>,
    _lease: Arc<()>,
}

impl Job {
    fn jpeg(&self) -> Result<String, String> {
        let [w, h] = self.size;
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for row in self.bytes.chunks_exact(stride(w) as usize) {
            for pixel in row.chunks_exact(4).take(w as usize) {
                rgb.extend_from_slice(&pixel[..3]);
            }
        }
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, self.quality)
            .encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
            .map_err(|e| e.to_string())?;
        Ok(base64(&jpeg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptation_respects_bounds_and_recovers_gradually() {
        for a in [
            json!({"max_fps": 0}),
            json!({"max_edge":801}),
            json!({"max_kbps":127}),
            json!({"max_fps":2.5}),
        ] {
            assert!(Rate::new(&a).is_err());
        }
        let mut rate = Rate::new(&json!({"max_edge":320,"max_fps":5,"max_kbps":128})).unwrap();
        assert_eq!(rate.target(), (320, 5, 68));
        assert_eq!(rate.cost_s(16_000), 1.0);
        rate.update(16_000, 0.01, 0.01, 4.0, false); // link saturated
        assert_eq!(rate.target(), (320, 4, 60));
        rate.update(10, 0.01, 0.01, 19.0, false); // over 60 Hz budget
        assert_eq!(rate.target(), (240, 2, 48));
        rate.update(10, 0.01, 0.01, 4.0, true); // thermal pressure
        rate.update(10, 0.01, 2.0, 4.0, false);
        assert_eq!(rate.tier, 0);
        for _ in 1..limits::RECOVERY_FRAMES {
            rate.update(10, 0.01, 0.01, 4.0, false);
            assert_eq!(rate.tier, 0);
        }
        rate.update(10, 0.01, 0.01, 4.0, false);
        assert_eq!(rate.tier, 1);
        for _ in 0..64 {
            rate.update(10, 0.01, 0.01, 4.0, false);
        }
        assert_eq!(rate.target(), (320, 5, 76));
        assert_eq!(fit([720, 1600], 480), [216, 480]);
        assert_eq!(fit([240, 128], 480), [240, 128]);
    }

    #[test]
    fn pull_is_exclusive_and_revocable() {
        use crate::app::{Harness, RustudioApp};
        let ctx = egui::Context::default();
        let mut app = RustudioApp::new_in(&ctx, None, None, None, Harness::test_empty(), false);
        let ed = &mut app.ed;
        let start = json!({"action":"start"});
        let Step::Done(result) = ed.mcp_call(&ctx, "stream_view", &start) else {
            panic!()
        };
        let id = result.structured.unwrap()["stream_id"].clone();
        assert!(id.is_string());
        assert!(ed.mcp_stream(&start).is_err());
        assert!(ed.mcp_stream(&json!({"action":"stop","stream_id":"wrong"})).is_err());
        let next = json!({"action":"next","stream_id":id});
        let Step::Wait(mut op, _) = ed.mcp_call(&ctx, "stream_view", &next) else {
            panic!()
        };
        assert!(ed.mcp_stream(&next).is_err());
        assert!(ed.mcp_poll(&mut op, &ctx).is_none()); // no new rendered frame
        ed.mcp.settings.groups.read = false;
        assert!(ed.mcp_poll(&mut op, &ctx).unwrap().is_error);
        assert!(ed.mcp.stream.active.is_none());
        ed.mcp.settings.groups.read = true;
        assert!(ed.mcp_stream(&next).is_err());
        ed.mcp_stream(&start).unwrap();
        ed.mcp.stream.active.as_mut().unwrap().last_pull -= Duration::from_secs(limits::IDLE_S);
        ed.mcp.stream.expire(true, false);
        assert!(ed.mcp.stream.active.is_none());
        ed.mcp_stream(&start).unwrap();
        ed.mcp.stream.expire(true, true);
        assert!(ed.mcp.stream.active.is_none());
    }

    #[test]
    fn gpu_preview_preserves_orientation_padding_and_resize() {
        use crate::offscreen;
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                let rs = offscreen::render_state(&offscreen::wgpu_options(false)).expect("headless wgpu");
                let texture = rs.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("MCP test pattern"),
                    size: wgpu::Extent3d {
                        width: 512,
                        height: 256,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: FORMAT,
                    usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                let mut rgba = [255, 0, 0, 255].repeat(512 * 128);
                rgba.extend([0, 0, 255, 255].repeat(512 * 128));
                rs.queue.write_texture(
                    texture.as_image_copy(),
                    &rgba,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(512 * 4),
                        rows_per_image: None,
                    },
                    texture.size(),
                );
                let source = texture.create_view(&Default::default());
                let session = Session::new(&json!({})).unwrap();
                let mut gpu = Preview::new(&rs.device, [257, 128]);
                for dims in [[257, 128], [257, 128], [160, 80]] {
                    let rx = gpu.capture(&rs, &source, dims, 80, session.encoder.clone(), Arc::new(()));
                    rustudio_render::render_thread::wait();
                    rs.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                    let encoded = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
                    let bytes = rustudio_core::asset_import::decode_base64(&encoded).unwrap();
                    let img = image::load_from_memory(&bytes).unwrap().to_rgb8();
                    assert_eq!(img.dimensions(), (dims[0], dims[1]));
                    assert!(img.get_pixel(1, 1)[0] > 200);
                    assert!(img.get_pixel(dims[0] - 1, dims[1] - 1)[2] > 200);
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
