//! How a D3D11 frame reaches Rune: a few textures shared by name, which Rune's D3D12 device
//! copies GPU to GPU (`NativeSurface::push_shared`), and the shared fence it signals once it has
//! read one, so that texture can be written again.

use crate::win::d3d::{D3d, Kind, failed, owned, wait};
use crate::win_plan::{free_slot, shared_name};
use rune::NativeSurface;
use rune::native_surface::windows::SharedTexture;
use std::os::windows::io::OwnedHandle;
use std::sync::atomic::{AtomicU64, Ordering};
use windows::Win32::Foundation::GENERIC_ALL;
use windows::Win32::Graphics::Direct3D11::{D3D11_FENCE_FLAG_NONE, D3D11_FENCE_FLAG_SHARED, ID3D11Fence, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::{DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIResource1};
use windows::Win32::System::Threading::CreateEventW;
use windows::core::{HSTRING, Interface};

/// Shared textures per size: one Rune may be copying, one pushed and not yet drawn, one to write
/// into. A frame replaced before it's drawn is freed by the next one Rune reads.
const SLOTS: usize = 3;

/// Textures of earlier sizes kept for Rune at most: more pile up only while it draws nothing.
const OUTGROWN: usize = 6;

/// Numbers each [`SharedFrames`] in the process, for the names its shared objects get.
static PLAYERS: AtomicU64 = AtomicU64::new(0);

/// A texture Rune opens by `name`.
struct Slot {
    texture: ID3D11Texture2D,
    /// Keeps the name valid.
    _handle: OwnedHandle,
    name: String,
    /// The release value of the last frame pushed from it.
    pushed: Option<u64>,
}

/// The named textures and the release fence, on the [`D3d`] each call is given: the one
/// [`SharedFrames::new`] got.
pub(crate) struct SharedFrames {
    /// D3D11 signals it once a frame is written; [`SharedFrames::finish`] waits for that on `event`.
    copied: ID3D11Fence,
    copied_value: u64,
    event: OwnedHandle,
    /// Rune signals it to a frame's value once it has read the frame.
    release: ID3D11Fence,
    _release_handle: OwnedHandle,
    release_name: String,
    /// The last frame's release value.
    value: u64,
    player: u64,
    /// Counts sizes, so a resize's textures get new names.
    generation: u64,
    /// Where Rune reports a frame it couldn't read.
    surface: NativeSurface,
    /// The error the surface already held, which is about another renderer's frame.
    stale: Option<String>,
    size: [u32; 2],
    slots: Vec<Slot>,
    /// Textures of earlier sizes that Rune may still open by name: it does so when it next draws, which can
    /// be after a resize.
    outgrown: Vec<Slot>,
}

impl SharedFrames {
    pub fn new(d3d: &D3d, surface: NativeSurface) -> Result<Self, String> {
        let copied = d3d.fence(D3D11_FENCE_FLAG_NONE)?;
        let release = d3d.fence(D3D11_FENCE_FLAG_SHARED)?;
        let player = PLAYERS.fetch_add(1, Ordering::Relaxed) + 1;
        let release_name = shared_name(std::process::id(), player, "release");
        // SAFETY: shares a live fence by a name unique to this player; the handle is owned below.
        let handle = unsafe { release.CreateSharedHandle(None, GENERIC_ALL.0, &HSTRING::from(&release_name)) }
            .map_err(|e| format!("sharing the release fence: {}", e.message()))?;
        let release_handle = owned(handle);
        // SAFETY: an unnamed auto-reset event, owned below.
        let event = unsafe { CreateEventW(None, false, false, None) }.map_err(failed("CreateEvent"))?;
        Ok(Self {
            copied,
            copied_value: 0,
            event: owned(event),
            release,
            _release_handle: release_handle,
            release_name,
            value: 0,
            player,
            generation: 0,
            stale: surface.last_error(),
            surface,
            size: [0, 0],
            slots: Vec::new(),
            outgrown: Vec::new(),
        })
    }

    /// `[0, 0]` when freed.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Reallocates for `size`, under new names; zero frees everything, as does a failure, but for what
    /// Rune may still open.
    pub fn resize(&mut self, d3d: &D3d, size: [u32; 2]) -> Result<(), String> {
        self.size = [0, 0];
        self.outgrown.append(&mut self.slots);
        self.let_go();
        if size.contains(&0) {
            return Ok(());
        }
        self.generation += 1;
        self.slots = (0..SLOTS).map(|i| self.slot(d3d, size, i)).collect::<Result<_, _>>()?;
        self.size = size;
        Ok(())
    }

    /// Frees the textures of earlier sizes Rune is done with. The last frame pushed stays: Rune draws from
    /// it until the next one, and opens it again on a new GPU device.
    fn let_go(&mut self) {
        // SAFETY: a plain query on a live fence.
        let read = unsafe { self.release.GetCompletedValue() };
        let last = self.value;
        self.outgrown.retain(|s| s.pushed.is_some_and(|value| value > read || value == last));
        let extra = self.outgrown.len().saturating_sub(OUTGROWN);
        self.outgrown.drain(..extra);
    }

    fn slot(&self, d3d: &D3d, size: [u32; 2], i: usize) -> Result<Slot, String> {
        let texture = d3d.texture(size, Kind::Named)?;
        let name = shared_name(std::process::id(), self.player, &format!("{}-{i}", self.generation));
        let resource = texture.cast::<IDXGIResource1>().map_err(|e| format!("IDXGIResource1: {}", e.message()))?;
        let access = DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0;
        // SAFETY: shares a live texture by a name unique to this player and size; the handle is owned below.
        let handle = unsafe { resource.CreateSharedHandle(None, access, &HSTRING::from(&name)) }
            .map_err(|e| format!("sharing a frame texture: {}", e.message()))?;
        Ok(Slot { texture, _handle: owned(handle), name, pushed: None })
    }

    /// A texture to write the next frame into; None while Rune may still read every one. Err:
    /// Rune couldn't read one.
    pub fn free(&self) -> Result<Option<usize>, String> {
        if self.value > 0
            && let Some(why) = self.surface.last_error()
            && self.stale.as_ref() != Some(&why)
        {
            return Err(format!("Rune couldn't read the shared frame: {why}"));
        }
        // SAFETY: a plain query on a live fence.
        let completed = unsafe { self.release.GetCompletedValue() };
        let pushed: Vec<Option<u64>> = self.slots.iter().map(|s| s.pushed).collect();
        Ok(free_slot(&pushed, completed))
    }

    pub fn texture(&self, slot: usize) -> Option<&ID3D11Texture2D> {
        self.slots.get(slot).map(|s| &s.texture)
    }

    /// The frame written into `slot` is complete once this returns, ready to push.
    pub fn finish(&mut self, d3d: &D3d, slot: usize) -> Result<SharedTexture, String> {
        let [w, h] = self.size;
        let slot = self.slots.get_mut(slot).ok_or("no shared texture to finish the frame in")?;
        self.copied_value += 1;
        // SAFETY: D3D11 calls on live objects of this device.
        let signalled = unsafe {
            let signalled = d3d.context.Signal(&self.copied, self.copied_value);
            d3d.context.Flush();
            signalled
        };
        signalled.map_err(|e| format!("signalling the copy fence: {}", e.message()))?;
        wait(&self.copied, self.copied_value, &self.event)?;
        self.value += 1;
        slot.pushed = Some(self.value);
        let frame = SharedTexture::named(&slot.name, w, h).release_fence(&self.release_name, self.value);
        self.let_go();
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes into the free slot and finishes it, as a renderer does.
    fn push(frames: &mut SharedFrames, d3d: &D3d) -> usize {
        let slot = frames.free().unwrap().unwrap();
        frames.finish(d3d, slot).unwrap();
        slot
    }

    fn names(frames: &SharedFrames) -> Vec<String> {
        frames.slots.iter().map(|s| s.name.clone()).collect()
    }

    #[test]
    fn three_slots_are_handed_out_and_freed_by_the_release_fence() {
        let d3d = D3d::new(None, false).unwrap();
        let mut frames = SharedFrames::new(&d3d, NativeSurface::new()).unwrap();
        assert_eq!((frames.size(), frames.free().unwrap()), ([0, 0], None));
        frames.resize(&d3d, [64, 32]).unwrap();
        assert_eq!(frames.size(), [64, 32]);
        assert_eq!([0; 3].map(|_| push(&mut frames, &d3d)), [0, 1, 2]);
        assert_eq!(frames.free().unwrap(), None);
        read(&frames, &d3d, 1);
        assert_eq!(frames.free().unwrap(), Some(0));

        let before = names(&frames);
        frames.resize(&d3d, [32, 16]).unwrap();
        let after = names(&frames);
        assert_eq!(after.len(), SLOTS);
        assert!(after.iter().all(|name| !before.contains(name)), "{before:?} {after:?}");
        assert!(frames.texture(0).is_some() && frames.texture(SLOTS).is_none());
        frames.resize(&d3d, [0, 0]).unwrap();
        assert_eq!((frames.size(), frames.free().unwrap()), ([0, 0], None));
        assert!(frames.texture(0).is_none());
    }

    fn outgrown(frames: &SharedFrames) -> Vec<Option<u64>> {
        frames.outgrown.iter().map(|s| s.pushed).collect()
    }

    /// As Rune does once it has read the frame of `value`.
    fn read(frames: &SharedFrames, d3d: &D3d, value: u64) {
        // SAFETY: signals a live fence of this device.
        unsafe {
            d3d.context.Signal(&frames.release, value).unwrap();
            d3d.context.Flush();
        }
        wait(&frames.release, value, &frames.event).unwrap();
    }

    #[test]
    fn a_resize_keeps_the_frames_rune_has_yet_to_open() {
        let d3d = D3d::new(None, false).unwrap();
        let mut frames = SharedFrames::new(&d3d, NativeSurface::new()).unwrap();
        frames.resize(&d3d, [64, 32]).unwrap();
        push(&mut frames, &d3d);
        push(&mut frames, &d3d);
        frames.resize(&d3d, [32, 16]).unwrap();
        assert_eq!(outgrown(&frames), [Some(1), Some(2)], "the slot never pushed goes");
        read(&frames, &d3d, 2);
        frames.resize(&d3d, [0, 0]).unwrap();
        assert_eq!(outgrown(&frames), [Some(2)], "Rune draws the last one until there's another");
        frames.resize(&d3d, [64, 32]).unwrap();
        push(&mut frames, &d3d);
        assert_eq!(outgrown(&frames), [], "read, and no longer the last");
    }

    #[test]
    fn resizing_while_rune_draws_nothing_keeps_a_few() {
        let d3d = D3d::new(None, false).unwrap();
        let mut frames = SharedFrames::new(&d3d, NativeSurface::new()).unwrap();
        for side in 1..=10 {
            frames.resize(&d3d, [side * 8, 32]).unwrap();
            push(&mut frames, &d3d);
        }
        frames.resize(&d3d, [0, 0]).unwrap();
        assert_eq!(outgrown(&frames), [5, 6, 7, 8, 9, 10].map(Some));
    }
}
