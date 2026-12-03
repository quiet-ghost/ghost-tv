//! Zero-copy frames: Vulkan between mpv's OpenGL and Rune.
//!
//! Rune imports dmabufs that are single-plane, linear `ARGB8888`. On NVIDIA's driver OpenGL
//! can neither render into nor copy into a linear dmabuf (it imports them read-only), and its
//! GBM can't allocate renderable linear buffers. Its Vulkan can, so a frame goes:
//!
//! 1. mpv renders into a [`SharedImage`] (optimal tiling, RGBA) that Vulkan allocates and GL
//!    imports (`GL_EXT_memory_object_fd`).
//! 2. GL signals a shared semaphore; Vulkan waits on it and blits (with the RGBA → BGRA swap)
//!    into one of a few [`LinearImage`]s it exports as dmabufs.
//! 3. The render thread sleeps on a fence until the blit is done, then hands the dmabuf to Rune,
//!    which copies it GPU to GPU into its own texture and says when it has.
//!
//! No pixel crosses the CPU, and nothing is allocated per frame.

use ash::vk;
use std::ffi::CStr;
use std::os::fd::{FromRawFd, OwnedFd};

/// `DRM_FORMAT_MOD_LINEAR`.
const LINEAR: u64 = 0;
const FENCE_TIMEOUT_NS: u64 = 1_000_000_000;

pub struct Bridge {
    _entry: ash::Entry,
    instance: ash::Instance,
    device: ash::Device,
    queue: vk::Queue,
    family: u32,
    pool: vk::CommandPool,
    fence: vk::Fence,
    memory_fd: ash::khr::external_memory_fd::Device,
    semaphore_fd: ash::khr::external_semaphore_fd::Device,
    memory_types: vk::PhysicalDeviceMemoryProperties,
    driver: vk::DriverId,
}

/// The image mpv renders into: optimal tiling, shared with GL as an opaque fd.
pub struct SharedImage {
    image: vk::Image,
    memory: vk::DeviceMemory,
    pub size: [u32; 2],
    /// The allocation's size, which GL's import needs.
    pub bytes: u64,
}

/// A linear BGRA image exported as a dmabuf, with the blit that fills it.
pub struct LinearImage {
    image: vk::Image,
    memory: vk::DeviceMemory,
    blit: vk::CommandBuffer,
    pub offset: u32,
    pub pitch: u32,
}

/// Semaphores between GL and Vulkan: GL → Vulkan ("rendered"), Vulkan → GL ("blitted").
pub struct Semaphores {
    rendered: vk::Semaphore,
    blitted: vk::Semaphore,
}

fn vk_err(what: &str) -> impl Fn(vk::Result) -> String + '_ {
    move |e| format!("Vulkan {what} failed ({e:?})")
}

const COLOR: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

impl Bridge {
    /// A device on the GPU at `render_node` (`/dev/dri/renderD128`), or the first discrete GPU.
    pub fn new(render_node: Option<&str>) -> Result<Self, String> {
        // SAFETY: loading the system Vulkan loader; every handle made below is destroyed in Drop.
        unsafe {
            let entry = ash::Entry::load().map_err(|e| format!("the Vulkan loader isn't available ({e})"))?;
            let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_2);
            let instance = entry
                .create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None)
                .map_err(vk_err("instance creation"))?;
            Self::with_instance(entry, instance.clone(), render_node).inspect_err(|_| instance.destroy_instance(None))
        }
    }

    unsafe fn with_instance(entry: ash::Entry, instance: ash::Instance, render_node: Option<&str>) -> Result<Self, String> {
        // SAFETY: (the whole fn) queries and creation on the live instance passed in.
        unsafe {
            let wanted_minor = render_node.and_then(|n| n.rsplit("renderD").next()?.parse::<i64>().ok());
            let needed: [&CStr; 4] = [
                ash::khr::external_memory_fd::NAME,
                ash::khr::external_semaphore_fd::NAME,
                ash::ext::external_memory_dma_buf::NAME,
                ash::ext::image_drm_format_modifier::NAME,
            ];
            let mut chosen = None;
            for physical in instance.enumerate_physical_devices().map_err(vk_err("device enumeration"))? {
                let exts = instance.enumerate_device_extension_properties(physical).unwrap_or_default();
                let has = |n: &CStr| exts.iter().any(|e| e.extension_name_as_c_str() == Ok(n));
                if !needed.iter().all(|n| has(n)) {
                    continue;
                }
                let props = instance.get_physical_device_properties(physical);
                let matches = match wanted_minor {
                    Some(minor) if has(ash::ext::physical_device_drm::NAME) => {
                        let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
                        let mut p2 = vk::PhysicalDeviceProperties2::default().push_next(&mut drm);
                        instance.get_physical_device_properties2(physical, &mut p2);
                        drm.has_render == vk::TRUE && drm.render_minor == minor
                    }
                    _ => props.device_type == vk::PhysicalDeviceType::DISCRETE_GPU,
                };
                if matches || chosen.is_none() {
                    chosen = Some(physical);
                    if matches {
                        break;
                    }
                }
            }
            let physical = chosen.ok_or("no GPU shares memory between OpenGL and Vulkan here")?;
            let mut driver = vk::PhysicalDeviceDriverProperties::default();
            instance.get_physical_device_properties2(physical, &mut vk::PhysicalDeviceProperties2::default().push_next(&mut driver));
            // Blits need a graphics queue.
            let family = instance
                .get_physical_device_queue_family_properties(physical)
                .iter()
                .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                .ok_or("the GPU has no graphics queue")? as u32;
            let priorities = [1.0];
            let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&priorities)];
            let names: Vec<*const std::ffi::c_char> = needed.iter().map(|n| n.as_ptr()).collect();
            let device = instance
                .create_device(physical, &vk::DeviceCreateInfo::default().queue_create_infos(&queues).enabled_extension_names(&names), None)
                .map_err(vk_err("device creation"))?;
            let queue = device.get_device_queue(family, 0);
            let pool = device
                .create_command_pool(
                    &vk::CommandPoolCreateInfo::default().queue_family_index(family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                    None,
                )
                .map_err(vk_err("command pool creation"))?;
            let fence = device.create_fence(&vk::FenceCreateInfo::default(), None).map_err(vk_err("fence creation"))?;
            Ok(Self {
                memory_fd: ash::khr::external_memory_fd::Device::new(&instance, &device),
                semaphore_fd: ash::khr::external_semaphore_fd::Device::new(&instance, &device),
                memory_types: instance.get_physical_device_memory_properties(physical),
                driver: driver.driver_id,
                _entry: entry,
                instance,
                device,
                queue,
                family,
                pool,
                fence,
            })
        }
    }

    /// The Vulkan driver behind the device.
    pub fn driver(&self) -> vk::DriverId {
        self.driver
    }

    fn device_local(&self, bits: u32) -> Option<u32> {
        (0..self.memory_types.memory_type_count).find(|&i| {
            bits & (1 << i) != 0 && self.memory_types.memory_types[i as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
        })
    }

    /// Dedicated, exportable memory for `image`, bound; and its fd of `kind`.
    unsafe fn bind_exported(&self, image: vk::Image, kind: vk::ExternalMemoryHandleTypeFlags) -> Result<(vk::DeviceMemory, u64, OwnedFd), String> {
        // SAFETY: (the whole fn) allocation and binding on this live device; failures free what was made.
        unsafe {
            let req = self.device.get_image_memory_requirements(image);
            let index = self.device_local(req.memory_type_bits).ok_or("no device-local memory fits the image")?;
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
            let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(kind);
            let info = vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(index).push_next(&mut dedicated).push_next(&mut export);
            let memory = self.device.allocate_memory(&info, None).map_err(vk_err("memory allocation"))?;
            let bound = self.device.bind_image_memory(image, memory, 0).map_err(vk_err("memory binding")).and_then(|()| {
                self.memory_fd
                    .get_memory_fd(&vk::MemoryGetFdInfoKHR::default().memory(memory).handle_type(kind))
                    .map_err(vk_err("memory export"))
            });
            match bound {
                Ok(fd) => Ok((memory, req.size, OwnedFd::from_raw_fd(fd))),
                Err(e) => {
                    self.device.free_memory(memory, None);
                    Err(e)
                }
            }
        }
    }

    /// The image mpv renders into, and the opaque fd GL imports it from.
    pub fn shared_image(&self, size: [u32; 2]) -> Result<(SharedImage, OwnedFd), String> {
        // SAFETY: creation on this live device; failures free what was made.
        unsafe {
            let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::OPAQUE_FD);
            let info = vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(vk::Format::R8G8B8A8_UNORM)
                .extent(vk::Extent3D { width: size[0], height: size[1], depth: 1 })
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .tiling(vk::ImageTiling::OPTIMAL)
                .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::SAMPLED)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .initial_layout(vk::ImageLayout::UNDEFINED)
                .push_next(&mut external);
            let image = self.device.create_image(&info, None).map_err(vk_err("shared image creation"))?;
            match self.bind_exported(image, vk::ExternalMemoryHandleTypeFlags::OPAQUE_FD) {
                Ok((memory, bytes, fd)) => Ok((SharedImage { image, memory, size, bytes }, fd)),
                Err(e) => {
                    self.device.destroy_image(image, None);
                    Err(e)
                }
            }
        }
    }

    /// A linear BGRA image exported as a dmabuf, with its blit from `src` recorded.
    pub fn linear_image(&self, src: &SharedImage) -> Result<(LinearImage, OwnedFd), String> {
        let size = src.size;
        // SAFETY: creation and recording on this live device; failures free what was made.
        unsafe {
            let modifiers = [LINEAR];
            let mut drm = vk::ImageDrmFormatModifierListCreateInfoEXT::default().drm_format_modifiers(&modifiers);
            let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
            let info = vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(vk::Format::B8G8R8A8_UNORM)
                .extent(vk::Extent3D { width: size[0], height: size[1], depth: 1 })
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
                .usage(vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::SAMPLED)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .initial_layout(vk::ImageLayout::UNDEFINED)
                .push_next(&mut external)
                .push_next(&mut drm);
            let image = self.device.create_image(&info, None).map_err(vk_err("linear image creation"))?;
            let (memory, _, fd) = match self.bind_exported(image, vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT) {
                Ok(m) => m,
                Err(e) => {
                    self.device.destroy_image(image, None);
                    return Err(e);
                }
            };
            let layout = self.device.get_image_subresource_layout(
                image,
                vk::ImageSubresource { aspect_mask: vk::ImageAspectFlags::MEMORY_PLANE_0_EXT, mip_level: 0, array_layer: 0 },
            );
            let blit = match self.record_blit(src, image) {
                Ok(b) => b,
                Err(e) => {
                    self.device.destroy_image(image, None);
                    self.device.free_memory(memory, None);
                    return Err(e);
                }
            };
            Ok((LinearImage { image, memory, blit, offset: layout.offset as u32, pitch: layout.row_pitch as u32 }, fd))
        }
    }

    /// The command buffer that takes `src` from GL, blits it into `dst` and hands both back
    /// (`src` to GL, `dst` to whoever imports the dmabuf).
    unsafe fn record_blit(&self, src: &SharedImage, dst: vk::Image) -> Result<vk::CommandBuffer, String> {
        // SAFETY: (the whole fn) recording into a fresh command buffer from this device's pool.
        unsafe {
            let cmd = self
                .device
                .allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(self.pool).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1))
                .map_err(vk_err("command buffer allocation"))?[0];
            self.device.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()).map_err(vk_err("recording"))?;
            let take = [
                // From GL (left in TRANSFER_SRC by `glSignalSemaphoreEXT`).
                vk::ImageMemoryBarrier::default()
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_EXTERNAL)
                    .dst_queue_family_index(self.family)
                    .image(src.image)
                    .subresource_range(COLOR),
                // The previous contents don't matter.
                vk::ImageMemoryBarrier::default()
                    .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(dst)
                    .subresource_range(COLOR),
            ];
            self.device.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER, vk::DependencyFlags::empty(), &[], &[], &take);
            let layers = vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 };
            let corner = vk::Offset3D { x: src.size[0] as i32, y: src.size[1] as i32, z: 1 };
            let region = vk::ImageBlit {
                src_subresource: layers,
                src_offsets: [vk::Offset3D::default(), corner],
                dst_subresource: layers,
                dst_offsets: [vk::Offset3D::default(), corner],
            };
            self.device.cmd_blit_image(
                cmd,
                src.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                dst,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[region],
                vk::Filter::NEAREST,
            );
            let give = [
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_queue_family_index(self.family)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_EXTERNAL)
                    .image(src.image)
                    .subresource_range(COLOR),
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .new_layout(vk::ImageLayout::GENERAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(dst)
                    .subresource_range(COLOR),
            ];
            self.device.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::BOTTOM_OF_PIPE, vk::DependencyFlags::empty(), &[], &[], &give);
            self.device.end_command_buffer(cmd).map_err(vk_err("recording"))?;
            Ok(cmd)
        }
    }

    /// Two exportable semaphores and their opaque fds for GL (rendered, blitted).
    pub fn semaphores(&self) -> Result<(Semaphores, OwnedFd, OwnedFd), String> {
        // SAFETY: creation and export on this live device.
        unsafe {
            let make = || -> Result<(vk::Semaphore, OwnedFd), String> {
                let mut export = vk::ExportSemaphoreCreateInfo::default().handle_types(vk::ExternalSemaphoreHandleTypeFlags::OPAQUE_FD);
                let s = self.device.create_semaphore(&vk::SemaphoreCreateInfo::default().push_next(&mut export), None).map_err(vk_err("semaphore creation"))?;
                match self.semaphore_fd.get_semaphore_fd(&vk::SemaphoreGetFdInfoKHR::default().semaphore(s).handle_type(vk::ExternalSemaphoreHandleTypeFlags::OPAQUE_FD)) {
                    Ok(fd) => Ok((s, OwnedFd::from_raw_fd(fd))),
                    Err(e) => {
                        self.device.destroy_semaphore(s, None);
                        Err(vk_err("semaphore export")(e))
                    }
                }
            };
            let (rendered, rendered_fd) = make()?;
            let (blitted, blitted_fd) = make().inspect_err(|_| self.device.destroy_semaphore(rendered, None))?;
            Ok((Semaphores { rendered, blitted }, rendered_fd, blitted_fd))
        }
    }

    /// Blits `dst`'s frame once GL signals `rendered`, signals `blitted` for GL, and sleeps until
    /// the GPU is done.
    pub fn blit(&self, dst: &LinearImage, sems: &Semaphores) -> Result<(), String> {
        // SAFETY: submission on this device's queue with live handles; the fence is waited and
        // reset before it's used again.
        unsafe {
            let waits = [sems.rendered];
            let stages = [vk::PipelineStageFlags::TRANSFER];
            let cmds = [dst.blit];
            let signals = [sems.blitted];
            let submit = vk::SubmitInfo::default().wait_semaphores(&waits).wait_dst_stage_mask(&stages).command_buffers(&cmds).signal_semaphores(&signals);
            self.device.queue_submit(self.queue, &[submit], self.fence).map_err(vk_err("blit submission"))?;
            let waited = self.device.wait_for_fences(&[self.fence], true, FENCE_TIMEOUT_NS).map_err(vk_err("blit wait"));
            self.device.reset_fences(&[self.fence]).map_err(vk_err("fence reset"))?;
            waited
        }
    }

    /// Waits for the queue to finish everything (before freeing images it used).
    pub fn idle(&self) {
        // SAFETY: a plain wait on this live device.
        let waited = unsafe { self.device.device_wait_idle() };
        // It fails only with the device lost, when freeing is all that's left to do.
        waited.ok();
    }

    pub fn free_shared(&self, image: SharedImage) {
        // SAFETY: this device's image and memory; the caller made the device idle first.
        unsafe {
            self.device.destroy_image(image.image, None);
            self.device.free_memory(image.memory, None);
        }
    }

    pub fn free_linear(&self, image: LinearImage) {
        // SAFETY: as above; Rune has finished reading (the caller waits for its callback).
        unsafe {
            self.device.free_command_buffers(self.pool, &[image.blit]);
            self.device.destroy_image(image.image, None);
            self.device.free_memory(image.memory, None);
        }
    }

    pub fn free_semaphores(&self, sems: Semaphores) {
        // SAFETY: this device's semaphores; no submission waits on them any more.
        unsafe {
            self.device.destroy_semaphore(sems.rendered, None);
            self.device.destroy_semaphore(sems.blitted, None);
        }
    }
}

impl Bridge {
    /// The pixels of a linear BGRA dmabuf as tightly packed rows, read the way Rune reads one
    /// (wgpu-hal's `texture_from_dmabuf_fd`: imported with an explicit linear modifier into the
    /// first memory type that takes it, then copied out of `UNDEFINED` layout).
    pub fn read_dmabuf(&self, fd: OwnedFd, offset: u32, pitch: u32, size: [u32; 2]) -> Result<Vec<u8>, String> {
        use std::os::fd::IntoRawFd;
        let len = size[0] as usize * size[1] as usize * 4;
        let (mut image, mut memory) = (vk::Image::null(), vk::DeviceMemory::null());
        let (mut buffer, mut host) = (vk::Buffer::null(), vk::DeviceMemory::null());
        let mut cmd = vk::CommandBuffer::null();
        let mut fd = Some(fd);
        // SAFETY: creation, one submission and its wait on this live device; every handle made is
        // freed below once the queue is idle (destroying a null handle does nothing), and the
        // mapped range is read only after the copy into it has finished.
        unsafe {
            let read = (|| -> Result<Vec<u8>, String> {
                let layout = vk::SubresourceLayout { offset: offset.into(), row_pitch: pitch.into(), size: 0, array_pitch: 0, depth_pitch: 0 };
                let mut drm = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default().drm_format_modifier(LINEAR).plane_layouts(std::slice::from_ref(&layout));
                let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
                let info = vk::ImageCreateInfo::default()
                    .image_type(vk::ImageType::TYPE_2D)
                    .format(vk::Format::B8G8R8A8_UNORM)
                    .extent(vk::Extent3D { width: size[0], height: size[1], depth: 1 })
                    .mip_levels(1)
                    .array_layers(1)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
                    .usage(vk::ImageUsageFlags::TRANSFER_SRC)
                    .sharing_mode(vk::SharingMode::EXCLUSIVE)
                    .initial_layout(vk::ImageLayout::UNDEFINED)
                    .push_next(&mut external)
                    .push_next(&mut drm);
                image = self.device.create_image(&info, None).map_err(vk_err("dmabuf image creation"))?;
                let req = self.device.get_image_memory_requirements(image);
                let raw = fd.take().ok_or("the dmabuf was already taken")?.into_raw_fd();
                let mut props = vk::MemoryFdPropertiesKHR::default();
                let imported = self
                    .memory_fd
                    .get_memory_fd_properties(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT, raw, &mut props)
                    .map_err(vk_err("dmabuf properties"))
                    .and_then(|()| {
                        let bits = req.memory_type_bits & props.memory_type_bits;
                        let index = (0..32).find(|i| bits & (1 << i) != 0).ok_or("no memory type takes the dmabuf")?;
                        let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
                        let mut import = vk::ImportMemoryFdInfoKHR::default().handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT).fd(raw);
                        let info = vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(index).push_next(&mut dedicated).push_next(&mut import);
                        self.device.allocate_memory(&info, None).map_err(vk_err("dmabuf import"))
                    });
                // Vulkan owns the descriptor only once the import succeeds.
                memory = imported.inspect_err(|_| {
                    libc::close(raw);
                })?;
                self.device.bind_image_memory(image, memory, 0).map_err(vk_err("dmabuf binding"))?;

                buffer = self
                    .device
                    .create_buffer(&vk::BufferCreateInfo::default().size(len as u64).usage(vk::BufferUsageFlags::TRANSFER_DST), None)
                    .map_err(vk_err("buffer creation"))?;
                let req = self.device.get_buffer_memory_requirements(buffer);
                let visible = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
                let fits = |i: &u32, flags: vk::MemoryPropertyFlags| req.memory_type_bits & (1 << i) != 0 && self.memory_types.memory_types[*i as usize].property_flags.contains(flags);
                // Cached when it can be: the CPU reads every pixel, and uncached reads crawl.
                let index = (0..self.memory_types.memory_type_count)
                    .find(|i| fits(i, visible | vk::MemoryPropertyFlags::HOST_CACHED))
                    .or_else(|| (0..self.memory_types.memory_type_count).find(|i| fits(i, visible)))
                    .ok_or("no host-visible memory to read into")?;
                host = self.device.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(index), None).map_err(vk_err("memory allocation"))?;
                self.device.bind_buffer_memory(buffer, host, 0).map_err(vk_err("buffer binding"))?;

                cmd = self
                    .device
                    .allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(self.pool).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1))
                    .map_err(vk_err("command buffer allocation"))?[0];
                self.device.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()).map_err(vk_err("recording"))?;
                let take = vk::ImageMemoryBarrier::default()
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(COLOR);
                self.device.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER, vk::DependencyFlags::empty(), &[], &[], &[take]);
                let region = vk::BufferImageCopy::default()
                    .image_subresource(vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 })
                    .image_extent(vk::Extent3D { width: size[0], height: size[1], depth: 1 });
                self.device.cmd_copy_image_to_buffer(cmd, image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, buffer, &[region]);
                let to_host = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::HOST_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(buffer)
                    .size(vk::WHOLE_SIZE);
                self.device.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::HOST, vk::DependencyFlags::empty(), &[], &[to_host], &[]);
                self.device.end_command_buffer(cmd).map_err(vk_err("recording"))?;

                let cmds = [cmd];
                self.device.queue_submit(self.queue, &[vk::SubmitInfo::default().command_buffers(&cmds)], self.fence).map_err(vk_err("read submission"))?;
                let waited = self.device.wait_for_fences(&[self.fence], true, FENCE_TIMEOUT_NS).map_err(vk_err("read wait"));
                self.device.reset_fences(&[self.fence]).map_err(vk_err("fence reset"))?;
                waited?;
                let mapped = self.device.map_memory(host, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()).map_err(vk_err("buffer mapping"))?;
                let pixels = std::slice::from_raw_parts(mapped as *const u8, len).to_vec();
                self.device.unmap_memory(host);
                Ok(pixels)
            })();
            self.device.device_wait_idle().ok();
            if cmd != vk::CommandBuffer::null() {
                self.device.free_command_buffers(self.pool, &[cmd]);
            }
            self.device.destroy_buffer(buffer, None);
            self.device.free_memory(host, None);
            self.device.destroy_image(image, None);
            self.device.free_memory(memory, None);
            read
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        // SAFETY: the handles this bridge made, destroyed once, after the queue drains.
        unsafe {
            self.device.device_wait_idle().ok();
            self.device.destroy_fence(self.fence, None);
            self.device.destroy_command_pool(self.pool, None);
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}
