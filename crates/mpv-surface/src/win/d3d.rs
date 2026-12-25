//! The D3D11 device both Windows renderers draw through, on the adapter Rune draws with, and
//! what they do with it: textures, fences and reading pixels back.

use crate::win_plan::{Listed, likely_adapter, pci_ids};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::Win32::Foundation::{HANDLE, HMODULE, LUID, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_FENCE_FLAG, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11Device5,
    ID3D11DeviceContext, ID3D11DeviceContext4, ID3D11Fence, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_GPU_PREFERENCE_MINIMUM_POWER, IDXGIFactory6, IDXGIAdapter, IDXGIAdapter1, IDXGIFactory4,
};
use windows::Win32::Graphics::Gdi::{DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICEW, EnumDisplayDevicesW};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::Interface;

/// How long D3D11 may take to finish one frame before its path is given up.
const COPY_TIMEOUT_MS: u32 = 1000;

/// A D3D11 device, on Rune's adapter or the default one.
pub(crate) struct D3d {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext4,
    /// The adapter's LUID, `(HighPart, LowPart)`.
    pub luid: (i32, u32),
    /// The adapter draws on the CPU (WARP, the basic render driver).
    pub software: bool,
}

impl D3d {
    /// On the adapter with `luid`, or else the one Rune draws with unless told otherwise ([`likely`]). `video`: for hardware decoding too, where the
    /// driver has it.
    pub fn new(luid: Option<(i32, u32)>, video: bool) -> Result<Self, String> {
        // SAFETY: plain D3D11 and DXGI calls with valid arguments and out-pointers to locals.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().map_err(failed("CreateDXGIFactory1"))?;
            let adapter: IDXGIAdapter = match luid {
                Some((high, low)) => factory.EnumAdapterByLuid(LUID { LowPart: low, HighPart: high }).map_err(failed("EnumAdapterByLuid"))?,
                None => likely(&factory)?,
            };
            let create = |flags: D3D11_CREATE_DEVICE_FLAG| {
                let (mut device, mut context): (Option<ID3D11Device>, Option<ID3D11DeviceContext>) = (None, None);
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    flags,
                    Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
                .map(|()| (device, context))
            };
            // WARP and some drivers refuse video support; they still render.
            let (device, context) = match video.then(|| create(D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT)) {
                Some(Ok(made)) => made,
                _ => create(D3D11_CREATE_DEVICE_BGRA_SUPPORT).map_err(failed("D3D11CreateDevice"))?,
            };
            let device = device.ok_or("D3D11CreateDevice returned no device")?;
            let context = context.ok_or("D3D11CreateDevice returned no context")?;
            // ID3D11DeviceContext4 (fences): Windows 10 1703 or later.
            let context = context.cast::<ID3D11DeviceContext4>().map_err(failed("D3D11 fences (ID3D11DeviceContext4)"))?;
            if video {
                // mpv decodes on the device from a thread of its own.
                let protect = device.cast::<ID3D11Multithread>().map_err(failed("ID3D11Multithread"))?;
                let _was_protected = protect.SetMultithreadProtected(true);
            }
            let desc = adapter.cast::<IDXGIAdapter1>().and_then(|a| a.GetDesc1()).map_err(failed("describing the adapter"))?;
            let luid = (desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart);
            Ok(Self { device, context, luid, software: listed_as(&desc).software() })
        }
    }

    pub fn texture(&self, [w, h]: [u32; 2], kind: Kind) -> Result<ID3D11Texture2D, String> {
        let target = D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0;
        let (usage, bind, cpu, misc) = match kind {
            Kind::Render => (D3D11_USAGE_DEFAULT, target, 0, D3D11_RESOURCE_MISC_SHARED.0),
            Kind::Named => (D3D11_USAGE_DEFAULT, target, 0, D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0),
            Kind::Plain => (D3D11_USAGE_DEFAULT, target, 0, 0),
            Kind::Staging => (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0, 0),
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: usage,
            BindFlags: bind as u32,
            CPUAccessFlags: cpu as u32,
            MiscFlags: misc as u32,
        };
        let mut texture = None;
        // SAFETY: a valid description and an out-pointer to a local.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .map_err(|e| format!("a {w}x{h} D3D11 texture: {}", e.message()))?;
        texture.ok_or_else(|| format!("a {w}x{h} D3D11 texture: none returned"))
    }

    pub fn fence(&self, flag: D3D11_FENCE_FLAG) -> Result<ID3D11Fence, String> {
        let device = self.device.cast::<ID3D11Device5>().map_err(|e| format!("D3D11 fences (ID3D11Device5): {}", e.message()))?;
        let mut fence: Option<ID3D11Fence> = None;
        // SAFETY: an out-pointer to a local.
        unsafe { device.CreateFence(0, flag, &mut fence) }.map_err(|e| format!("a D3D11 fence: {}", e.message()))?;
        fence.ok_or_else(|| "a D3D11 fence: none returned".into())
    }

    /// Why the device is gone (a driver reset, a GPU removed), if it is.
    pub fn removed(&self) -> Option<String> {
        // SAFETY: a plain query on a live device.
        let reason = unsafe { self.device.GetDeviceRemovedReason() };
        reason.err().map(|e| format!("the Direct3D device is gone: {} ({:#010x})", e.message(), e.code().0))
    }

    /// `texture` (of `size`) read back as tightly packed BGRA. Waits for the GPU.
    pub fn read_bgra(&self, texture: &ID3D11Texture2D, size: [u32; 2]) -> Result<Vec<u8>, String> {
        let staging = self.texture(size, Kind::Staging)?;
        let [w, h] = size.map(|side| side as usize);
        let row = w * 4;
        let mut pixels = vec![0; row * h];
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: D3D11 calls on live textures of one device. The staging texture has `h` rows of
        // at least `row` bytes, `RowPitch` apart, mapped until Unmap.
        unsafe {
            self.context.CopyResource(&staging, texture);
            self.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).map_err(failed("mapping a D3D11 texture"))?;
            for (y, out) in pixels.chunks_exact_mut(row).enumerate() {
                let from = (mapped.pData as *const u8).add(mapped.RowPitch as usize * y);
                out.copy_from_slice(std::slice::from_raw_parts(from, row));
            }
            self.context.Unmap(&staging, 0);
        }
        Ok(pixels)
    }
}

/// The adapter Rune picks for its window ([`likely_adapter`]).
fn likely(factory: &IDXGIFactory4) -> Result<IDXGIAdapter, String> {
    // SAFETY: DXGI calls on a live factory and its adapters; past the last one it's an error.
    let (listed, low_power): (Vec<_>, Vec<_>) = unsafe {
        let described = |a: IDXGIAdapter1| a.GetDesc1().ok().map(|desc| (a, desc));
        let listed = (0..).map_while(|i| factory.EnumAdapters1(i).ok()).filter_map(described).collect();
        let by_power = factory.cast::<IDXGIFactory6>().ok();
        let low_power = (0..).map_while(|i| by_power.as_ref()?.EnumAdapterByGpuPreference(i, DXGI_GPU_PREFERENCE_MINIMUM_POWER).ok());
        (listed, low_power.filter_map(described).collect())
    };
    let plain: Vec<Listed> = listed.iter().map(|(_, desc)| listed_as(desc)).collect();
    let same = |a: &DXGI_ADAPTER_DESC1, b: &DXGI_ADAPTER_DESC1| (a.AdapterLuid.HighPart, a.AdapterLuid.LowPart) == (b.AdapterLuid.HighPart, b.AdapterLuid.LowPart);
    let preferred = low_power.iter().find(|(_, desc)| !listed_as(desc).software()).and_then(|(_, wanted)| listed.iter().position(|(_, desc)| same(desc, wanted)));
    let picked = likely_adapter(&plain, &display_devices(), preferred).and_then(|i| listed.get(i));
    let (adapter, _) = picked.ok_or("there's no graphics adapter")?;
    adapter.cast().map_err(failed("IDXGIAdapter"))
}

fn listed_as(desc: &DXGI_ADAPTER_DESC1) -> Listed {
    Listed { ids: (desc.VendorId, desc.DeviceId), flagged: desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 }
}

/// The cards driving the desktop's displays, the primary one's first.
fn display_devices() -> Vec<(u32, u32)> {
    let mut found = Vec::new();
    for index in 0.. {
        let mut device = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        // SAFETY: a local with its size set, as the call asks.
        if !unsafe { EnumDisplayDevicesW(None, index, &mut device, 0) }.as_bool() {
            break;
        }
        let id = String::from_utf16_lossy(&device.DeviceID);
        if device.StateFlags.contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP)
            && let Some(ids) = pci_ids(&id)
        {
            let at = if device.StateFlags.contains(DISPLAY_DEVICE_PRIMARY_DEVICE) { 0 } else { found.len() };
            found.insert(at, ids);
        }
    }
    found
}

/// What a D3D11 texture is for.
pub(crate) enum Kind {
    /// GL renders into it (registered with the interop).
    Render,
    /// Rune opens it by name.
    Named,
    /// Rendered into and shared with nothing.
    Plain,
    /// The CPU reads it.
    Staging,
}

pub(crate) fn failed(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("{what} failed: {}", e.message())
}

/// Waits on the CPU until `fence` reaches `value`.
pub(crate) fn wait(fence: &ID3D11Fence, value: u64, event: &OwnedHandle) -> Result<(), String> {
    let event = HANDLE(event.as_raw_handle());
    // SAFETY: a live fence and event.
    unsafe { fence.SetEventOnCompletion(value, event) }.map_err(|e| format!("waiting for the copy: {}", e.message()))?;
    // SAFETY: a live event.
    match unsafe { WaitForSingleObject(event, COPY_TIMEOUT_MS) } {
        WAIT_OBJECT_0 => Ok(()),
        other => Err(format!("D3D11 didn't finish copying a frame within {COPY_TIMEOUT_MS} ms (wait result {:#x})", other.0)),
    }
}

/// Takes ownership of a handle just created for the caller.
pub(crate) fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: a handle just created for the caller, owned by nothing else.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D11::ID3D11RenderTargetView;

    #[test]
    fn a_device_is_made_with_and_without_video_support() {
        let plain = D3d::new(None, false).unwrap();
        let video = D3d::new(Some(plain.luid), true).unwrap();
        assert_eq!(video.luid, plain.luid);
        assert_eq!(video.software, plain.software);
        assert_eq!((plain.removed(), video.removed()), (None, None));
    }

    #[test]
    fn a_texture_reads_back_tightly_packed() {
        let d3d = D3d::new(None, false).unwrap();
        // A width whose rows the driver pads.
        let size = [301, 77];
        let texture = d3d.texture(size, Kind::Plain).unwrap();
        let mut view: Option<ID3D11RenderTargetView> = None;
        // SAFETY: a render target view of a live texture on this device, cleared whole.
        unsafe {
            d3d.device.CreateRenderTargetView(&texture, None, Some(&mut view)).unwrap();
            // 0.2 is exactly 51 of 255, so no rounding is the driver's to choose.
            d3d.context.ClearRenderTargetView(&view.unwrap(), &[1.0, 0.2, 0.0, 1.0]);
        }
        let pixels = d3d.read_bgra(&texture, size).unwrap();
        assert_eq!(pixels.len(), 301 * 77 * 4);
        assert!(pixels.as_chunks::<4>().0.iter().all(|p| *p == [0, 51, 255, 255]));
    }
}