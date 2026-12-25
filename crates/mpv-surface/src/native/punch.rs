//! The window side of native video: at the player's slot it cuts Rune's frame open so the surface
//! underneath shows, and it decides frame by frame whether the video goes there or is drawn.
#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::mem::discriminant;
use std::rc::Rc;
use std::time::{Duration, Instant};

use rune::Runtime;
use rune::compose::{Compositor, DeviceKey, Frame};
use rune::render::{CLIP_WGSL, Instance, Kind};

use super::{Moment, Native, Refusal, Unusable};
use super::place::{Ask, Machine, Phase, Place, Seen, Spot, follow, window_points};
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
/// The longest a frame waits for Rune's picture as the video leaves the surface: a hitch this long shows less than a black player.
const HANDOVER: Duration = Duration::from_millis(50);

/// The player's slot as this frame laid it out.
#[derive(Clone, Copy)]
struct Slot {
    index: u32,
    rect: [f32; 4],
    radii: [f32; 4],
    clip: [f32; 4],
    fade: [u32; 4],
    picture: bool,
    /// The video can show through it: it is the only slot and outside any layer.
    open: bool,
}

/// Whether the instance at `index` is inside a layer, where no hole can be cut.
fn in_layer(instances: &[Instance], index: u32) -> bool {
    let depth = instances.iter().take(index as usize).fold(0_i32, |depth, i| match i.kind() {
        Some(Kind::Layer) => depth + 1,
        Some(Kind::LayerEnd) => depth - 1,
        _ => depth,
    });
    depth > 0
}

/// The player's slot, the first where there are two: pages that cross-fade each have one.
fn player_slot<S: 'static>(rt: &Runtime<S>) -> Option<Slot> {
    let mut slots = rt.effect_slots().filter(|s| s.mark == MARK);
    let s = slots.next()?;
    let open = slots.next().is_none() && !in_layer(&rt.instances, s.index);
    Some(Slot { index: s.index, rect: s.rect, radii: s.instance.radii, clip: s.instance.clip, fade: s.instance.fade, picture: s.data[0] > 0.0, open })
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
    /// The device whose adapter was asked whether it is a software one.
    typed: Option<DeviceKey>,
    /// Another frame is needed to carry the phase on.
    again: bool,
    presenting: bool,
    /// The surfaces are on the window.
    visible: bool,
    /// Frames since one last needed them.
    unneeded: u8,
    /// GPU frames of the window begun, up to two.
    begun: u8,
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
            typed: None,
            again: false,
            presenting: false,
            visible: false,
            unneeded: 0,
            begun: 0,
            log: std::env::var_os("MPV_SURFACE_NATIVE_LOG").is_some(),
        }
    }

    /// Counts a frame begun. True on the second: the first has been presented by then.
    fn begin(&mut self) -> bool {
        let second = self.begun == 1;
        self.begun = (self.begun + 1).min(2);
        second
    }

    /// True when the backdrop is under the window, so a hole has something to show.
    fn show(&mut self, video: Option<[i32; 2]>, hole: [i32; 4]) -> bool {
        self.visible = self.window.borrow_mut().as_mut().is_some_and(|window| window.show(video, hole));
        self.visible
    }

    /// Steps the phase for this frame and carries it out. True when the hole is to be cut.
    /// `import` has Rune take in a drawn frame that arrived after it prepared this one.
    fn advance(&mut self, slot: Option<Slot>, scale: f32, size: [u32; 2], import: impl FnOnce()) -> bool {
        let (usable, shown, drawn) = self.native.seen();
        let spot = slot.filter(|s| usable && s.open).and_then(|s| spot_of(s, scale, size));
        let picture = slot.is_some_and(|s| s.picture);
        let before = self.machine.phase();
        let mut step = self.machine.step(&Seen { picture, spot, shown, drawn }, Instant::now());
        // The surface has its place before its first picture, while the opaque page still covers it.
        match step.ask {
            Some(Ask::Native(place)) if !self.show(Some([place.points[0], place.points[1]]), place.points) => {
                self.native.give_up("the window's surface has gone");
            }
            Some(ask) => self.native.ask(ask),
            None => {}
        }
        // Taking the video back: the picture has to be in this frame, as a layer can't be cut open and a grown
        // place would show a strip of nothing.
        let leaving = picture && matches!(before, Phase::Native { .. }) && !matches!(self.machine.phase(), Phase::Native { .. });
        let since = (leaving && self.log).then(Instant::now);
        let handed = leaving && self.native.wait_drawn(drawn, HANDOVER);
        if let Some(since) = since {
            if handed {
                eprintln!("mpv-surface: native video handover: the window's picture came after {:.1?}", since.elapsed());
            } else {
                eprintln!("mpv-surface: native video handover: no picture within {:.0?}, so the surface follows", HANDOVER);
            }
        }
        if handed {
            import();
            let (_, shown, drawn) = self.native.seen();
            step = self.machine.step(&Seen { picture, spot, shown, drawn }, Instant::now());
        }
        let phase = self.machine.phase();
        if self.log && discriminant(&before) != discriminant(&phase) {
            eprintln!("mpv-surface: native video phase: {}", self.machine.name());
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
        // This frame's damage was planned before a handed-over picture arrived, so one more follows.
        self.again = step.again || handed;
        punch
    }

    /// A software driver costs far more for a see-through window than the video saves, and no surface helps.
    fn check_software<S: 'static>(&mut self, f: &Frame<'_, S>) {
        let key = f.device_key();
        if self.typed == Some(key) {
            return;
        }
        let Some(adapter) = f.adapter() else { return };
        self.typed = Some(key);
        if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
            self.native.give_up(Refusal::new(Unusable::GraphicsCard, "Vulkan runs in software here"));
            self.native.tell(Moment::Software);
        }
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
                self.native.give_up(Refusal::new(Unusable::GraphicsCard, "the graphics adapter can't present a see-through window"));
            }
        }
    }
}

impl<S: 'static> Compositor<S> for Punch {
    fn render(&mut self, f: &mut Frame<'_, S>) {
        if self.begin() {
            self.native.tell(Moment::Drew);
        }
        self.check_software(f);
        // The window is see-through for the hole alone: cleared to the page's opaque colour, an edge the page
        // leaves (a fractional scale's last pixel) doesn't show the desktop.
        f.rt.transparent = false;
        if let Some(window) = self.window.borrow_mut().as_mut() {
            window.dispatch();
        }
        let slot = player_slot(f.rt);
        let scale = f.rt.window_scale();
        let size = [f.size.0, f.size.1];
        // Before the probe surface and any ask, so the app has counted this start if the driver ends it.
        if slot.is_some_and(|s| s.picture) {
            self.native.tell(Moment::FirstShow);
        }
        if slot.is_some() {
            self.check_adapter(f);
        }
        let punch = self.advance(slot, scale, size, || f.ui.prepare_surfaces(f.device, f.queue, &f.rt.surfaces, f.size));
        // With nothing under it, the compositor needn't blend the window or blur behind it.
        if let Some(window) = self.window.borrow_mut().as_mut() {
            window.set_opaque(!self.visible, window_points(scale, size));
        }
        let Some(slot) = slot else {
            f.draw_ui();
            return;
        };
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
        f.ui.draw_with(f.encoder, f.target, clear, &mut |pass, site| {
            if site.mark != MARK || site.index != slot.index {
                return;
            }
            if let Some(cut) = cut
                && !site.in_layer
            {
                pass.set_pipeline(&cut.pipeline);
                pass.set_bind_group(0, &cut.bind, &[]);
                pass.draw(0..4, 0..1);
            }
        });
    }

    fn release_gpu(&mut self) {
        self.cut = None;
        self.checked = None;
        // A first frame on a lost device proves nothing about the next one.
        if self.begun < 2 {
            self.begun = 0;
        }
    }

    fn animating(&self) -> bool {
        // An idle window may draw only once, and `Drew` needs a second frame.
        self.begun == 1 || self.again || (self.visible && self.unneeded > 0)
    }

    fn draws_own(&self) -> bool {
        // The hole follows from the frame's instances and the phase, and `animating` asks for any frame the phase needs, so the window may rest.
        false
    }

    fn opens_opaque(&self) -> bool {
        // The page covers the window, and only the hole this cuts lets anything through.
        !self.visible
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Color, Cx, El, Env, col, el};

    fn player() -> El {
        el().size(200.0, 100.0).children(Native::new(false, |_| {}).slot(true))
    }

    /// A player and its slot inside an ancestor drawn larger than laid out.
    fn scaled(_: &(), _: &mut Cx<()>) -> El {
        col().size(800.0, 600.0).padding(150.0).child(col().size(400.0, 300.0).scale(1.6).child(player()))
    }

    fn faded(_: &(), _: &mut Cx<()>) -> El {
        col().size(800.0, 600.0).child(col().size(400.0, 300.0).opacity(0.5).child(player()))
    }

    fn beside_faded(_: &(), _: &mut Cx<()>) -> El {
        let block = || el().size(50.0, 50.0).fill(Color::WHITE);
        col().size(800.0, 600.0).child(col().size(400.0, 100.0).opacity(0.5).child(block()).child(block())).child(player())
    }

    fn two(_: &(), _: &mut Cx<()>) -> El {
        col().size(800.0, 600.0).child(player()).child(player())
    }

    fn settled(view: fn(&(), &mut Cx<()>) -> El) -> Runtime<()> {
        let mut rt = Runtime::new((), view, (800.0, 600.0), Env::new(true, 1.5));
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        rt
    }

    fn layers(rt: &Runtime<()>) -> usize {
        rt.instances.iter().filter(|i| i.kind() == Some(Kind::Layer)).count()
    }

    #[test]
    fn the_window_opens_opaque_until_the_surfaces_are_on_it() {
        let mut punch = Punch::new(Native::new(false, |_| {}), Rc::default());
        assert!(Compositor::<()>::opens_opaque(&punch));
        punch.visible = true;
        assert!(!Compositor::<()>::opens_opaque(&punch));
    }

    #[test]
    fn only_the_second_frame_says_the_window_drew() {
        let mut punch = Punch::new(Native::new(false, |_| {}), Rc::default());
        assert!(!punch.begin());
        assert!(Compositor::<()>::animating(&punch), "the second frame is asked for");
        Compositor::<()>::release_gpu(&mut punch);
        assert!(!punch.begin(), "a new device starts over");
        assert!(punch.begin());
        assert!(!Compositor::<()>::animating(&punch));
        assert!(!punch.begin());
    }

    #[test]
    fn a_slot_under_a_faded_ancestor_is_in_a_layer() {
        let rt = settled(faded);
        let slot = player_slot(&rt).unwrap();
        assert!(in_layer(&rt.instances, slot.index));
        assert!(!slot.open);
    }

    #[test]
    fn a_layer_closed_before_the_slot_does_not_hold_it() {
        let rt = settled(beside_faded);
        assert!(layers(&rt) > 0, "nothing was isolated");
        assert!(player_slot(&rt).unwrap().open);
    }

    #[test]
    fn two_slots_leave_the_video_nowhere_to_show() {
        let rt = settled(two);
        let slot = player_slot(&rt).unwrap();
        assert!(!in_layer(&rt.instances, slot.index));
        assert!(!slot.open);
    }

    #[test]
    fn an_animation_scale_does_not_move_the_surface() {
        let rt = settled(scaled);
        let window = rt.window_scale();
        let found = rt.effect_slot(MARK).unwrap();
        assert!((found.scale - window).abs() > 0.5, "slot {} window {window}", found.scale);
        let slot = player_slot(&rt).unwrap();
        let place = spot_of(slot, window, [1200, 900]).unwrap().place;
        let [x, y, w, h] = slot.rect.map(|v| v / window);
        let [left, top, width, height] = place.points.map(|v| v as f32);
        // Covered, with no more than the snapping to whole pixels to spare.
        for spare in [x - left, y - top, left + width - (x + w), top + height - (y + h)] {
            assert!((-0.01..2.0).contains(&spare), "{:?} for {x} {y} {w} {h}", place.points);
        }
    }
}
