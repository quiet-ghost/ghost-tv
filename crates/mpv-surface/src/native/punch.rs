//! The window side of native video: at the player's slot it cuts Rune's frame open so the surface
//! underneath shows, and it decides frame by frame whether the video goes there or is drawn.
#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::mem::discriminant;
use std::rc::Rc;
use std::time::Instant;

use rune::compose::{Compositor, DeviceKey, Frame};
use rune::render::CLIP_WGSL;

use super::Native;
use super::place::{Ask, Machine, Phase, Place, Seen, Spot, follow};
use super::wayland::Wayland;

/// The tag of the slot `Native::slot` makes. Its first data value is above zero when there is a picture.
pub(super) const MARK: u32 = 0x6e76_6964;

/// Clears the frame under the slot's rounded rect and clip: what was painted before is scaled away, what comes after blends over the video.
const SHADER: &str = "
struct Hole { rect: vec4f, radii: vec4f, clip: vec4f, fade: vec4<u32>, size_stops: vec4f }
@group(0) @binding(0) var<uniform> hole: Hole;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let corner = vec2f(f32(i & 1u), f32(i >> 1u));
    let p = (hole.rect.xy - 1.0 + corner * (hole.rect.zw + 2.0)) / hole.size_stops.xy;
    return vec4f(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let half = hole.rect.zw * 0.5;
    let shape = clamp(0.5 - sd_rounded(pos.xy - hole.rect.xy - half, half, hole.radii), 0.0, 1.0);
    return vec4f(0.0, 0.0, 0.0, shape * clip_alpha_stops(pos.xy, hole.clip, hole.fade, hole.size_stops.zw));
}
";
const UNIFORM_BYTES: u64 = 80;

/// The player's slot as this frame laid it out.
#[derive(Clone, Copy)]
struct Slot {
    index: u32,
    rect: [f32; 4],
    radii: [f32; 4],
    clip: [f32; 4],
    fade: [u32; 4],
    picture: bool,
}

impl Slot {
    fn new(s: rune::EffectSlot<'_>) -> Self {
        Slot { index: s.index, rect: s.rect, radii: s.instance.radii, clip: s.instance.clip, fade: s.instance.fade, picture: s.data[0] > 0.0 }
    }
}

/// Where the surface would go for `slot`. `scale` is the window's: the slot's own also has the element's animation scale, which its rect already includes.
fn spot_of(slot: Slot, scale: f32, size: [u32; 2]) -> Option<Spot> {
    Place::cover(slot.rect, scale, size).map(|place| Spot { place, rect: slot.rect, radii: slot.radii })
}

/// What cuts the hole, on one device and target format.
struct Cut {
    device: DeviceKey,
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

impl Cut {
    fn new(device: &wgpu::Device, key: DeviceKey, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("native video hole"),
            source: wgpu::ShaderSource::Wgsl(format!("{CLIP_WGSL}\n{SHADER}").into()),
        });
        let erase = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("native video hole"),
            layout: None,
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState { color: erase, alpha: erase }), write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("native video hole"),
            size: UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("native video hole"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
        });
        Cut { device: key, format, pipeline, uniform, bind }
    }
}

pub(super) struct Punch {
    native: Native,
    window: Rc<RefCell<Option<Wayland>>>,
    machine: Machine,
    cut: Option<Cut>,
    /// The device whose adapter was asked whether it can present a see-through window.
    checked: Option<DeviceKey>,
    /// The slot was inside an isolated layer the last time it was drawn, where no hole can be cut.
    in_layer: bool,
    /// Another frame is needed to carry the phase on.
    again: bool,
    presenting: bool,
    /// The surfaces are on the window.
    visible: bool,
    /// Frames since one last needed them.
    unneeded: u8,
    log: bool,
}

impl Punch {
    pub(super) fn new(native: Native, window: Rc<RefCell<Option<Wayland>>>) -> Self {
        Punch {
            native,
            window,
            machine: Machine::default(),
            cut: None,
            checked: None,
            in_layer: false,
            again: false,
            presenting: false,
            visible: false,
            unneeded: 0,
            log: std::env::var_os("MPV_SURFACE_NATIVE_LOG").is_some(),
        }
    }

    /// True when the backdrop is under the window, so a hole has something to show.
    fn show(&mut self, video: Option<[i32; 2]>, hole: [i32; 4]) -> bool {
        self.visible = self.window.borrow_mut().as_mut().is_some_and(|window| window.show(video, hole));
        self.visible
    }

    /// Steps the phase for this frame and carries it out. True when the hole is to be cut.
    fn advance(&mut self, slot: Option<Slot>, scale: f32, size: [u32; 2]) -> bool {
        let (usable, shown, drawn) = self.native.seen();
        let spot = slot.filter(|_| usable && !self.in_layer).and_then(|s| spot_of(s, scale, size));
        let before = self.machine.phase();
        let step = self.machine.step(&Seen { picture: slot.is_some_and(|s| s.picture), spot, shown, drawn }, Instant::now());
        let phase = self.machine.phase();
        if self.log && discriminant(&before) != discriminant(&phase) {
            eprintln!("mpv-surface: native video phase: {}", self.machine.name());
        }
        // The surface has its place before its first picture, while the opaque page still covers it.
        match step.ask {
            Some(Ask::Native(place)) if !self.show(Some([place.points[0], place.points[1]]), place.points) => {
                self.native.give_up("the window's surface has gone");
            }
            Some(ask) => self.native.ask(ask),
            None => {}
        }
        // No hole without something under it.
        let punch = step.punch
            && match (phase, slot, spot) {
                (Phase::Leaving { place, .. }, Some(s), _) => {
                    let (video, hole) = follow(place, s.rect, scale, size);
                    self.show(video, hole)
                }
                (_, _, Some(spot)) => self.show(Some([spot.place.points[0], spot.place.points[1]]), spot.place.points),
                _ => false,
            };
        let presenting = matches!(phase, Phase::Native { .. });
        if presenting != self.presenting {
            if presenting {
                self.native.clear_drawn();
            }
            self.native.set_presenting(presenting);
            self.presenting = presenting;
        }
        if step.punch || matches!(phase, Phase::Placing { .. }) {
            self.unneeded = 0;
        } else if self.visible {
            // The frame that covers the hole has to be on screen before the video goes.
            self.unneeded += 1;
            if self.unneeded >= 2 {
                if let Some(window) = self.window.borrow_mut().as_mut() {
                    window.hide();
                }
                self.visible = false;
                self.unneeded = 0;
            }
        }
        self.again = step.again;
        punch
    }

    /// An adapter that can only present opaque windows would show the hole as black.
    fn check_adapter<S: 'static>(&mut self, f: &Frame<'_, S>) {
        let key = f.device_key();
        if self.checked == Some(key) {
            return;
        }
        if let (Some(window), Some(instance), Some(adapter)) = (self.window.borrow().as_ref(), f.instance(), f.adapter()) {
            self.checked = Some(key);
            if !window.see_through(instance, adapter) {
                self.native.give_up("the graphics adapter can't present a see-through window");
            }
        }
    }
}

impl<S: 'static> Compositor<S> for Punch {
    fn render(&mut self, f: &mut Frame<'_, S>) {
        if let Some(window) = self.window.borrow_mut().as_mut() {
            window.dispatch();
        }
        let slot = f.effect_slot(MARK).map(Slot::new);
        let scale = f.rt.window_scale();
        let Some(slot) = slot else {
            self.advance(None, scale, [f.size.0, f.size.1]);
            f.draw_ui();
            return;
        };
        self.check_adapter(f);
        let punch = self.advance(Some(slot), scale, [f.size.0, f.size.1]);
        let stops = f.fade_stops();
        let cut = if punch {
            let key = f.device_key();
            let cut = self.cut.take().filter(|c| c.device == key && c.format == f.format).unwrap_or_else(|| Cut::new(f.device, key, f.format));
            let size_stops = [f.size.0 as f32, f.size.1 as f32, stops[0], stops[1]];
            let words = [slot.rect.map(f32::to_bits), slot.radii.map(f32::to_bits), slot.clip.map(f32::to_bits), slot.fade, size_stops.map(f32::to_bits)];
            let bytes: Vec<u8> = words.as_flattened().iter().flat_map(|w| w.to_ne_bytes()).collect();
            f.write_buffer(&cut.uniform, 0, &bytes);
            Some(&*self.cut.insert(cut))
        } else {
            None
        };
        let clear = f.rt.clear_color();
        f.ui.set_fade_stops(stops);
        f.ui.prepare(f.device, f.queue, &mut f.rt.text.atlas, &f.rt.instances, f.size);
        let mut in_layer = self.in_layer;
        f.ui.draw_with(f.encoder, f.target, clear, &mut |pass, site| {
            if site.mark != MARK || site.index != slot.index {
                return;
            }
            in_layer = site.in_layer;
            if let Some(cut) = cut
                && !site.in_layer
            {
                pass.set_pipeline(&cut.pipeline);
                pass.set_bind_group(0, &cut.bind, &[]);
                pass.draw(0..4, 0..1);
            }
        });
        // Entering or leaving a layer changes where the video can go, which the next frame has to see.
        self.again |= in_layer != self.in_layer;
        self.in_layer = in_layer;
    }

    fn release_gpu(&mut self) {
        self.cut = None;
        self.checked = None;
    }

    fn animating(&self) -> bool {
        self.again || (self.visible && self.unneeded > 0)
    }

    fn draws_own(&self) -> bool {
        // The hole follows from the frame's instances and the phase, and `animating` asks for any frame the phase needs, so the window may rest.
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, El, Env, Runtime, col, el};

    /// A player and its slot inside an ancestor drawn larger than laid out.
    fn view(_: &(), _: &mut Cx<()>) -> El {
        let slot = Native::new().map_or_else(|_| el(), |native| native.slot(true));
        let player = el().size(200.0, 100.0).child(slot);
        col().size(800.0, 600.0).padding(150.0).child(col().size(400.0, 300.0).scale(1.6).child(player))
    }

    #[test]
    fn an_animation_scale_does_not_move_the_surface() {
        let mut rt = Runtime::new((), view, (800.0, 600.0), Env::new(true, 1.5));
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let window = rt.window_scale();
        let found = rt.effect_slot(MARK).unwrap();
        assert!((found.scale - window).abs() > 0.5, "slot {} window {window}", found.scale);
        let slot = Slot::new(found);
        let place = spot_of(slot, window, [1200, 900]).unwrap().place;
        let [x, y, w, h] = slot.rect.map(|v| v / window);
        let [left, top, width, height] = place.points.map(|v| v as f32);
        // Covered, with no more than the snapping to whole pixels to spare.
        for spare in [x - left, y - top, left + width - (x + w), top + height - (y + h)] {
            assert!((-0.01..2.0).contains(&spare), "{:?} for {x} {y} {w} {h}", place.points);
        }
    }
}
