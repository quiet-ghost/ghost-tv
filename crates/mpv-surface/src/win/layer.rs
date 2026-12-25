//! The layer the video is presented on: a BGRA swapchain on a DirectComposition surface handle
//! (`IDXGIFactoryMedia`), which Rune shows on a visual of its own under the interface.

use crate::win::d3d::{D3d, failed, owned};
use rune::native_surface::LayerSurface;
use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice1, IDXGIFactoryMedia, IDXGISwapChain1,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{HRESULT, Interface, s, w};

/// `DCompositionCreateSurfaceHandle` (dcomp.h).
type CreateSurfaceHandle = unsafe extern "system" fn(u32, *const c_void, *mut HANDLE) -> HRESULT;

/// `COMPOSITIONSURFACE_ALL_ACCESS`.
const ALL_ACCESS: u32 = 0x3;

/// The next layer's id. Windows gives a new handle the value of one just closed, so the handle
/// can't tell the window that its visual shows a layer that is gone.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) struct Layer {
    id: u64,
    swap: IDXGISwapChain1,
    /// The surface the swapchain presents to. Declared after it, so it's closed after it.
    handle: OwnedHandle,
    size: [u32; 2],
}

impl Layer {
    pub fn new(d3d: &D3d, size: [u32; 2]) -> Result<Self, String> {
        let handle = surface_handle()?;
        let device: IDXGIDevice1 = d3d.device.cast().map_err(failed("IDXGIDevice1"))?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size[0],
            Height: size[1],
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 3,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        // SAFETY: plain DXGI calls on a live device, with the composition surface handle made
        // above, which outlives the swapchain.
        let swap = unsafe {
            // One frame queued, so a display slower than the video holds the render thread back
            // and mpv notices.
            device.SetMaximumFrameLatency(1).map_err(failed("SetMaximumFrameLatency"))?;
            let factory: IDXGIFactoryMedia = device.GetAdapter().and_then(|a| a.GetParent()).map_err(failed("IDXGIFactoryMedia"))?;
            factory
                .CreateSwapChainForCompositionSurfaceHandle(&d3d.device, Some(HANDLE(handle.as_raw_handle())), &desc, None)
                .map_err(failed("making the video layer's swapchain"))?
        };
        Ok(Self { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), swap, handle, size })
    }

    /// The id (unique in this process, never 0) and the handle Rune wraps in a visual.
    pub fn surface(&self) -> LayerSurface {
        LayerSurface { id: self.id, handle: self.handle.as_raw_handle() as usize }
    }

    /// Resizes the buffers when `size` differs. Every [`Layer::buffer`] must be dropped first:
    /// DXGI can't resize while one is referenced.
    pub fn fit(&mut self, size: [u32; 2]) -> Result<(), String> {
        if size == self.size {
            return Ok(());
        }
        // SAFETY: a resize of this layer's swapchain; it fails, as a value, while a buffer is
        // referenced.
        unsafe { self.swap.ResizeBuffers(0, size[0], size[1], DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)) }
            .map_err(failed("resizing the video layer"))?;
        self.size = size;
        Ok(())
    }

    /// The buffer the next [`Layer::present`] shows. The caller drops it before [`Layer::fit`].
    pub fn buffer(&self) -> Result<ID3D11Texture2D, String> {
        // SAFETY: buffer 0 of a D3D11 flip-model swapchain is always the one to draw into.
        unsafe { self.swap.GetBuffer(0) }.map_err(failed("the video layer's buffer"))
    }

    /// Shows the buffer at the display's next refresh. Success codes (the window occluded) count.
    pub fn present(&self) -> Result<(), String> {
        // SAFETY: a present on this layer's swapchain.
        let presented = unsafe { self.swap.Present(1, DXGI_PRESENT(0)) };
        presented.ok().map_err(failed("presenting the video layer"))
    }

    /// Lets the swapchain go and keeps the surface, for a window that may still show it.
    pub fn into_handle(self) -> OwnedHandle {
        let Self { swap, handle, .. } = self;
        drop(swap);
        handle
    }
}

/// A new DirectComposition surface handle. dcomp.dll is loaded at run time, so a system without
/// it still starts the app.
fn surface_handle() -> Result<OwnedHandle, String> {
    // SAFETY: loads a system DLL from the system folder only; it stays loaded.
    let dcomp = unsafe { LoadLibraryExW(w!("dcomp.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.map_err(failed("loading dcomp.dll"))?;
    // SAFETY: a NUL-terminated export name on a loaded module.
    let export = unsafe { GetProcAddress(dcomp, s!("DCompositionCreateSurfaceHandle")) }.ok_or("dcomp.dll has no DCompositionCreateSurfaceHandle")?;
    // SAFETY: the export is the function of this name, whose signature dcomp.h declares.
    let create = unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateSurfaceHandle>(export) };
    let mut handle = HANDLE::default();
    // SAFETY: the documented arguments, with an out-pointer to a local.
    let made = unsafe { create(ALL_ACCESS, ptr::null(), &mut handle) };
    made.ok().map_err(failed("DCompositionCreateSurfaceHandle"))?;
    Ok(owned(handle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;
    use windows::Win32::Foundation::GetHandleInformation;

    #[test]
    fn a_layer_presents_resizes_and_leaves_a_live_handle() {
        let (done, finished) = mpsc::channel();
        // A present nothing consumes could block: the test fails then instead of hanging.
        let test = std::thread::spawn(move || {
            let d3d = D3d::new(None, false).unwrap();
            let mut layer = Layer::new(&d3d, [64, 32]).unwrap();
            let other = Layer::new(&d3d, [64, 32]).unwrap();
            let (first, second) = (layer.surface(), other.surface());
            assert!(first.id != 0 && second.id != 0 && first.id != second.id, "{first:?} {second:?}");
            drop(layer.buffer().unwrap());
            layer.present().unwrap();
            layer.fit([80, 48]).unwrap();
            assert_eq!(layer.surface(), first);
            drop(layer.buffer().unwrap());
            layer.present().unwrap();
            let handle = layer.into_handle();
            let mut flags = 0;
            // SAFETY: a query of a handle, with an out-pointer to a local.
            unsafe { GetHandleInformation(HANDLE(handle.as_raw_handle()), &mut flags) }.unwrap();
            done.send(()).unwrap();
        });
        if let Err(mpsc::RecvTimeoutError::Timeout) = finished.recv_timeout(Duration::from_secs(30)) {
            panic!("the layer didn't answer within 30 s");
        }
        test.join().unwrap();
    }
}