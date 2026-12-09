use crate::Error;
use crate::buffer_pool::PoolEntry;
use crate::utils::{BufferDimensions, remove_srgb};
use ruffle_render::bitmap::PixelRegion;
use std::cell::RefCell;
use std::fmt::Debug;
use std::ops::Deref;
use std::sync::atomic::AtomicU64;
use tracing::instrument;

pub trait RenderTargetFrame: Debug {
    fn into_view(self) -> wgpu::TextureView;

    fn view(&self) -> &wgpu::TextureView;
}

pub trait RenderTarget: Debug + 'static {
    type Frame: RenderTargetFrame;

    fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32);

    fn format(&self) -> wgpu::TextureFormat;

    fn width(&self) -> u32;

    fn height(&self) -> u32;

    /// Returns the frame to render into, or `None` if no frame could be
    /// acquired - in which case the caller should skip this frame, and
    /// may attempt to recreate the swap chain via [`RenderTarget::resize`].
    fn get_next_texture(&mut self) -> Option<Self::Frame>;

    fn submit<I: IntoIterator<Item = wgpu::CommandBuffer>>(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        command_buffers: I,
        frame: Self::Frame,
    ) -> wgpu::SubmissionIndex;

    fn submit_timed<I: IntoIterator<Item = wgpu::CommandBuffer>>(
        &self, device: &wgpu::Device, queue: &wgpu::Queue,
        command_buffers: I, frame: Self::Frame, _counter: &AtomicU64,
    ) -> wgpu::SubmissionIndex {
        self.submit(device, queue, command_buffers, frame)
    }
}

pub struct SwapChainTarget {
    window_surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    can_copy_src: bool,
    pending_capture: RefCell<Option<RegionCaptureRequest>>,
}

impl Debug for SwapChainTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SwapChainTarget")
            .field("window_surface", &self.window_surface)
            .field("surface_config", &self.surface_config)
            .field("can_copy_src", &self.can_copy_src)
            .field("pending_capture", &self.pending_capture.borrow().is_some())
            .finish()
    }
}


pub type RegionCaptureCallback = Box<dyn FnOnce(Option<(u32, u32, Vec<u8>)>) + Send>;

pub struct RegionCaptureRequest {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub callback: RegionCaptureCallback,
}

/// Submit pending rendering commands plus one region copy from `source`,
/// then synchronously read the copied region back as tightly packed RGBA8.
/// `counter` selects timed submission when present (swap-chain frames).
pub fn submit_region_capture<I: IntoIterator<Item = wgpu::CommandBuffer>>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    command_buffers: I,
    counter: Option<&AtomicU64>,
    source: &wgpu::Texture,
    format: wgpu::TextureFormat,
    req: RegionCaptureRequest,
) -> wgpu::SubmissionIndex {
    let RegionCaptureRequest { x, y, width, height, callback } = req;
    let source_w = source.width();
    let source_h = source.height();
    let cx = x.min(source_w);
    let cy = y.min(source_h);
    let w = width.min(source_w.saturating_sub(cx));
    let h = height.min(source_h.saturating_sub(cy));
    if w == 0 || h == 0 {
        callback(None);
        return match counter {
            Some(counter) => crate::timed_submit(queue, command_buffers, counter),
            None => queue.submit(command_buffers),
        };
    }
    let dimensions = BufferDimensions::new(w as usize, h as usize, format);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("MoleHero region capture buffer"),
        size: dimensions.padded_bytes_per_row as u64 * dimensions.height as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("MoleHero region capture encoder"),
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: source,
            mip_level: 0,
            origin: wgpu::Origin3d { x: cx, y: cy, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(dimensions.padded_bytes_per_row),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    let buffers = command_buffers.into_iter().chain(Some(encoder.finish()));
    let index = match counter {
        Some(counter) => crate::timed_submit(queue, buffers, counter),
        None => queue.submit(buffers),
    };
    let slice = buffer.slice(..);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    let poll_ok = device
        .poll(wgpu::PollType::Wait { submission_index: Some(index.clone()), timeout: None })
        .is_ok();
    let mapped_ok = poll_ok && matches!(receiver.recv(), Ok(Ok(())));
    if !mapped_ok {
        callback(None);
        return index;
    }
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    {
        if let Ok(mapped) = slice.get_mapped_range() {
            let padded = dimensions.padded_bytes_per_row as usize;
            let unpadded = dimensions.unpadded_bytes_per_row;
            for row in 0..h as usize {
                let start = row * padded;
                let end = start + unpadded;
                if end <= mapped.len() {
                    rgba.extend_from_slice(&mapped[start..end]);
                }
            }
        }
    }
    buffer.unmap();
    if rgba.len() != w as usize * h as usize * 4 {
        callback(None);
        return index;
    }
    if matches!(format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb) {
        for px in rgba.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
    }
    callback(Some((w, h, rgba)));
    index
}
#[derive(Debug)]
pub struct SwapChainTargetFrame {
    texture: wgpu::SurfaceTexture,
    view: wgpu::TextureView,
}

impl RenderTargetFrame for SwapChainTargetFrame {
    fn into_view(self) -> wgpu::TextureView {
        self.view
    }

    fn view(&self) -> &wgpu::TextureView {
        &self.view
    }
}

impl SwapChainTarget {
    pub fn request_region_capture(
        &mut self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        callback: RegionCaptureCallback,
    ) -> bool {
        if !self.can_copy_src {
            callback(None);
            return false;
        }
        let mut slot = self.pending_capture.borrow_mut();
        if slot.is_some() {
            drop(slot);
            callback(None);
            return false;
        }
        *slot = Some(RegionCaptureRequest { x, y, width, height, callback });
        true
    }

    pub fn new(
        surface: wgpu::Surface<'static>,
        adapter: &wgpu::Adapter,
        (width, height): (u32, u32),
        device: &wgpu::Device,
    ) -> Self {
        // Flash colors and blending are done in sRGB space -- we don't want the GPU to
        // adjust the colors. We prefer a non-sRGB surface format directly, but on platforms
        // that only expose sRGB surface formats we view the surface texture as its non-sRGB
        // counterpart so writes skip the linear->sRGB encode step.
        let capabilities = surface.get_capabilities(adapter);
        let format = capabilities
            .formats
            .iter()
            .find(|format| {
                matches!(
                    format,
                    wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
                )
            })
            .or_else(|| capabilities.formats.first())
            .copied()
            // No surface (rendering to texture), default to linear RBGA.
            .unwrap_or(wgpu::TextureFormat::Rgba8Unorm);

        let linear_format = remove_srgb(format);
        let can_copy_src = capabilities.usages.contains(wgpu::TextureUsages::COPY_SRC);
        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | if can_copy_src { wgpu::TextureUsages::COPY_SRC } else { wgpu::TextureUsages::empty() },
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width,
            height,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: capabilities.alpha_modes[0],
            view_formats: if linear_format == format {
                vec![format]
            } else {
                vec![format, linear_format]
            },
        };
        surface.configure(device, &surface_config);
        Self {
            surface_config,
            window_surface: surface,
            can_copy_src,
            pending_capture: RefCell::new(None),
        }
    }
}

impl RenderTarget for SwapChainTarget {
    type Frame = SwapChainTargetFrame;

    fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.surface_config.width = width;
        self.surface_config.height = height;
        self.window_surface.configure(device, &self.surface_config);
    }

    fn format(&self) -> wgpu::TextureFormat {
        remove_srgb(self.surface_config.format)
    }

    fn width(&self) -> u32 {
        self.surface_config.width
    }

    fn height(&self) -> u32 {
        self.surface_config.height
    }

    fn get_next_texture(&mut self) -> Option<Self::Frame> {
        let texture = match self.window_surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(surface_texture) => surface_texture,
            // The texture is still usable - no reason to waste an already
            // acquired frame. Ideally the surface should also be reconfigured
            // before the next acquire; we don't currently do that (matching
            // pre-wgpu-29 behavior, which never checked the suboptimal flag).
            wgpu::CurrentSurfaceTexture::Suboptimal(surface_texture) => surface_texture,
            state => {
                tracing::warn!("Couldn't acquire surface texture: {:?}", state);
                return None;
            }
        };
        let view_format = remove_srgb(self.surface_config.format);

        let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(view_format),
            ..Default::default()
        });

        Some(SwapChainTargetFrame { texture, view })
    }

    #[instrument(level = "debug", skip_all)]
    fn submit<I: IntoIterator<Item = wgpu::CommandBuffer>>(
        &self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        command_buffers: I,
        frame: Self::Frame,
    ) -> wgpu::SubmissionIndex {
        self.submit_timed(_device, queue, command_buffers, frame, &AtomicU64::new(0))
    }

    fn submit_timed<I: IntoIterator<Item = wgpu::CommandBuffer>>(
        &self, device: &wgpu::Device, queue: &wgpu::Queue,
        command_buffers: I, frame: Self::Frame, counter: &AtomicU64,
    ) -> wgpu::SubmissionIndex {
        let pending = self.pending_capture.borrow_mut().take();
        match pending {
            None => {
                let index = crate::timed_submit(queue, command_buffers, counter);
                queue.present(frame.texture);
                index
            }
            Some(req) => {
                let index = submit_region_capture(
                    device,
                    queue,
                    command_buffers,
                    Some(counter),
                    &frame.texture.texture,
                    self.surface_config.format,
                    req,
                );
                queue.present(frame.texture);
                index
            }
        }
    }
}

#[derive(Debug)]
pub enum MaybeOwnedBuffer {
    Borrowed(PoolEntry<wgpu::Buffer, BufferDimensions>, BufferDimensions),
    Owned(wgpu::Buffer, BufferDimensions),
}

impl MaybeOwnedBuffer {
    pub fn inner(&self) -> (&wgpu::Buffer, &BufferDimensions) {
        match &self {
            MaybeOwnedBuffer::Borrowed(entry, dimensions) => ((*entry).deref(), dimensions),
            MaybeOwnedBuffer::Owned(buffer, dimensions) => (buffer, dimensions),
        }
    }
}

#[derive(Debug)]
pub struct TextureBufferInfo {
    pub buffer: MaybeOwnedBuffer,
    pub copy_area: PixelRegion,
}

#[derive(Debug)]
pub struct TextureTarget {
    pub size: wgpu::Extent3d,
    pub texture: wgpu::Texture,
    pub format: wgpu::TextureFormat,
    pub buffer: Option<TextureBufferInfo>,
}

#[derive(Debug)]
pub struct TextureTargetFrame(wgpu::TextureView);

impl RenderTargetFrame for TextureTargetFrame {
    fn view(&self) -> &wgpu::TextureView {
        &self.0
    }

    fn into_view(self) -> wgpu::TextureView {
        self.0
    }
}

impl TextureTarget {
    pub fn new(device: &wgpu::Device, size: (u32, u32)) -> Result<Self, Error> {
        if size.0 > device.limits().max_texture_dimension_2d
            || size.1 > device.limits().max_texture_dimension_2d
            || size.0 < 1
            || size.1 < 1
        {
            return Err(format!(
                "Texture target cannot be smaller than 1 or larger than {}px on either dimension (requested {} x {})",
                device.limits().max_texture_dimension_2d,
                size.0,
                size.1
            )
            .into());
        }
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let buffer_dimensions = BufferDimensions::new(size.0 as usize, size.1 as usize, format);
        let size = wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        };
        let texture_label = create_debug_label!("Render target texture");
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: texture_label.as_deref(),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            view_formats: &[format],
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
        });
        let buffer_label = create_debug_label!("Render target buffer");
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: buffer_label.as_deref(),
            size: (buffer_dimensions.padded_bytes_per_row as u64 * buffer_dimensions.height as u64),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Ok(Self {
            size,
            texture,
            format,
            buffer: Some(TextureBufferInfo {
                buffer: MaybeOwnedBuffer::Owned(buffer, buffer_dimensions),
                copy_area: PixelRegion::for_whole_size(size.width, size.height),
            }),
        })
    }

    pub fn get_texture(&self) -> wgpu::Texture {
        self.texture.clone()
    }

    pub fn take_buffer(self) -> Option<TextureBufferInfo> {
        self.buffer
    }
}

impl RenderTarget for TextureTarget {
    type Frame = TextureTargetFrame;

    fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        *self =
            TextureTarget::new(device, (width, height)).expect("Unable to resize texture target");
    }

    fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    fn width(&self) -> u32 {
        self.size.width
    }

    fn height(&self) -> u32 {
        self.size.height
    }

    fn get_next_texture(&mut self) -> Option<Self::Frame> {
        Some(TextureTargetFrame(
            self.texture.create_view(&Default::default()),
        ))
    }

    #[instrument(level = "debug", skip_all)]
    fn submit<I: IntoIterator<Item = wgpu::CommandBuffer>>(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        command_buffers: I,
        _frame: Self::Frame,
    ) -> wgpu::SubmissionIndex {
        self.submit_timed(device, queue, command_buffers, _frame, &AtomicU64::new(0))
    }

    fn submit_timed<I: IntoIterator<Item = wgpu::CommandBuffer>>(
        &self, device: &wgpu::Device, queue: &wgpu::Queue,
        command_buffers: I, _frame: Self::Frame, counter: &AtomicU64,
    ) -> wgpu::SubmissionIndex {
        if let Some(TextureBufferInfo { buffer, copy_area }) = &self.buffer {
            let label = create_debug_label!("Render target transfer encoder");
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: label.as_deref(),
            });
            let (buffer, dimensions) = buffer.inner();
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: copy_area.x_min,
                        y: copy_area.y_min,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(dimensions.padded_bytes_per_row),
                        rows_per_image: None,
                    },
                },
                wgpu::Extent3d {
                    width: copy_area.width(),
                    height: copy_area.height(),
                    depth_or_array_layers: 1,
                },
            );
            crate::timed_submit(queue, command_buffers.into_iter().chain(Some(encoder.finish())), counter)
        } else {
            crate::timed_submit(queue, command_buffers, counter)
        }
    }
}
