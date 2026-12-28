//! A single procedural draw in egui's pass. Only the camera and clock change
//! each frame. Keep the pipeline with its renderer (also works on WebGPU).
use egui::{Painter, Rect};
use egui_wgpu::{wgpu, Callback, CallbackResources, CallbackTrait, ScreenDescriptor};

struct Sky {
    format: wgpu::TextureFormat,
    params: [f32; 8],
}

struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    params: wgpu::Buffer,
    bindings: wgpu::BindGroup,
}

impl Pipeline {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let label = Some("HexStudio launcher");
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label,
            source: wgpu::ShaderSource::Wgsl(include_str!("black_hole.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label,
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fragment"),
                targets: &[Some(format.into())],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label,
            size: std::mem::size_of::<[f32; 8]>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: params.as_entire_binding() }],
        });
        Self { pipeline, params, bindings }
    }
}

impl CallbackTrait for Sky {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _: &ScreenDescriptor,
        _: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let gpu = resources.entry::<Pipeline>().or_insert_with(|| Pipeline::new(device, self.format));
        queue.write_buffer(&gpu.params, 0, self.params.map(f32::to_ne_bytes).as_flattened());
        Vec::new()
    }

    fn paint(&self, _: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &CallbackResources) {
        if let Some(gpu) = resources.get::<Pipeline>() {
            pass.set_pipeline(&gpu.pipeline);
            pass.set_bind_group(0, &gpu.bindings, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

fn ambient_delay(motion: bool, focused: bool, touch: bool) -> Option<std::time::Duration> {
    if !motion || !focused { return None; }
    // The full-screen fragment shader is decorative, not a simulation. A
    // 15 Hz phone cadence and 24 Hz desktop cadence keep idle work bounded.
    Some(std::time::Duration::from_millis(if touch { 67 } else { 42 }))
}

pub(super) fn paint(p: &Painter, area: Rect, stacked: bool, format: wgpu::TextureFormat, motion: bool, touch: bool) {
    if !area.is_positive() || !p.clip_rect().intersects(area) {
        return;
    }
    let ctx = p.ctx();
    let t = if motion { ctx.input(|i| i.time) as f32 } else { 0.0 };
    let radius = (area.width() * 0.216).min(area.height() * 0.28);
    let sky = Sky {
        format,
        params: [
            area.width(),
            area.height(),
            radius,
            t,
            if stacked { 1.0 } else { 0.0 },
            if format.is_srgb() { 1.0 } else { 0.0 },
            ctx.pixels_per_point(),
            0.0,
        ],
    };
    p.add(Callback::new_paint_callback(area, sky));
    // Nothing to animate in the editor or Library. Let input repaint faster.
    if let Some(delay) = ambient_delay(motion, ctx.input(|i| i.focused), touch) {
        ctx.request_repaint_after(delay);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decorative_repaints_are_bounded_and_optional() {
        assert!(ambient_delay(false, true, true).is_none());
        assert!(ambient_delay(true, false, false).is_none());
        assert_eq!(ambient_delay(true, true, true).unwrap().as_millis(), 67);
        assert_eq!(ambient_delay(true, true, false).unwrap().as_millis(), 42);
    }
}
