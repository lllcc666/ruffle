use crate::buffer_builder::BufferBuilder;
use crate::buffer_pool::{
    BufferPool, TexturePool, TexturePoolLimits, MAX_CACHED_READBACK_BYTES,
};
use crate::context3d::WgpuContext3D;
use crate::filters::FilterSource;
use crate::mesh::{CommonGradient, DrawType, Mesh, PendingDraw, as_mesh};
use crate::pixel_bender::{ShaderMode, run_pixelbender_shader_impl};
use crate::surface::buffers::ChunkBuffers;
use crate::surface::{LayerRef, Surface};
use crate::target::{MaybeOwnedBuffer, TextureTarget};
use crate::target::{RenderTargetFrame, TextureBufferInfo};
use crate::utils::{BufferDimensions, run_copy_pipeline};
use crate::{
    Descriptors, Error, QueueSyncHandle, RenderTarget, SwapChainTarget, Texture, as_texture,
    format_list, get_backend_names,
};
use image::imageops::FilterType;
use ruffle_render::backend::{
    BitmapCacheEntry, Context3D, Context3DProfile, PixelBenderOutput, PixelBenderTarget,
};
use ruffle_render::backend::{RenderBackend, RenderFrameBreakdown, RenderMemoryStats, ShapeHandle, ViewportDimensions};
use ruffle_render::bitmap::{
    Bitmap, BitmapFormat, BitmapHandle, BitmapSource, PixelRegion, RgbaBufRead, SyncHandle,
};
use ruffle_render::commands::{Command, CommandList};
use ruffle_render::error::Error as BitmapError;
use ruffle_render::filters::Filter;
use ruffle_render::pixel_bender::{PixelBenderShader, PixelBenderShaderHandle};
use ruffle_render::pixel_bender_support::PixelBenderShaderArgument;
use ruffle_render::quality::StageQuality;
use ruffle_render::shape_utils::DistilledShape;
use ruffle_render::tessellator::ShapeTessellator;
use std::any::Any;
use std::borrow::Cow;
use std::cell::Cell;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use swf::Color;
use tracing::instrument;
use wgpu::SubmissionIndex;
use wgpu_profiler::{GpuProfiler, GpuProfilerSettings};

/// How many submitted frames pass between opt-in `MOLEHERO_GPU_REPORT` summaries.
const GPU_REPORT_INTERVAL_FRAMES: u64 = 1800;

/// `MOLEHERO_GPU_REPORT=1` (or `true`) enables the periodic wgpu memory report.
///
/// The environment is read exactly once; with the variable unset every frame
/// only pays a `OnceLock` load and a bool test.
fn gpu_report_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("MOLEHERO_GPU_REPORT").is_ok_and(|value| {
            let value = value.trim();
            value == "1" || value.eq_ignore_ascii_case("true")
        })
    })
}

#[cfg(not(target_family = "wasm"))]
type FrameInstant = std::time::Instant;
#[cfg(target_family = "wasm")]
type FrameInstant = Option<f64>;

fn frame_now() -> FrameInstant {
    #[cfg(not(target_family = "wasm"))]
    { std::time::Instant::now() }
    #[cfg(target_family = "wasm")]
    { web_sys::window().and_then(|window| window.performance()).map(|p| p.now()) }
}

fn frame_elapsed_us(start: FrameInstant) -> u64 {
    #[cfg(not(target_family = "wasm"))]
    { start.elapsed().as_micros().min(u64::MAX as u128) as u64 }
    #[cfg(target_family = "wasm")]
    { start.and_then(|start| web_sys::window().and_then(|w| w.performance()).map(|p| ((p.now() - start) * 1000.0).max(0.0) as u64)).unwrap_or(0) }
}

#[inline(always)]
fn bitmap_has_nonzero_bytes(data: &[u8]) -> bool {
    let (chunks, tail) = data.as_chunks::<16>();
    chunks.iter().any(|chunk| u128::from_ne_bytes(*chunk) != 0)
        || tail.iter().any(|&byte| byte != 0)
}

/// Creates a wgpu instance with Ruffle's required configuration.
///
/// This disables indirect call validation because wgpu's validation runs a compute
/// shader that uses `array<u32>`, which requires the `DYNAMIC_ARRAY_SIZE` feature.
/// However, wgpu runs this shader without first checking if the device supports
/// that feature, causing device creation to fail on GPUs that lack it.
/// Since Ruffle doesn't use indirect draws, disabling this validation has no
/// functional impact.
///
/// See <https://github.com/gfx-rs/wgpu/issues/8799>
pub fn create_wgpu_instance(
    backends: wgpu::Backends,
    backend_options: wgpu::BackendOptions,
    display: Option<Box<dyn wgpu::wgt::WgpuHasDisplayHandle>>,
) -> wgpu::Instance {
    let descriptor = match display {
        Some(display) => wgpu::InstanceDescriptor::new_with_display_handle(display),
        None => wgpu::InstanceDescriptor::new_without_display_handle(),
    };
    wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends,
        flags: wgpu::InstanceFlags::default()
            .difference(wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL)
            .with_env(),
        backend_options,
        ..descriptor
    })
}

// Bound MSAA attachment size for both bitmap caches and BitmapData.draw.
fn offscreen_quality(quality: StageQuality, width: u32, height: u32) -> StageQuality {
    const UI_PIXEL_BUDGET: u64 = 524_288;
    if u64::from(width) * u64::from(height) > UI_PIXEL_BUDGET {
        StageQuality::Low
    } else if quality.sample_count() > 4 {
        StageQuality::High
    } else {
        quality
    }
}

fn offscreen_fallback(
    commands: &CommandList,
    target_handle: &BitmapHandle,
    target_texture: &wgpu::Texture,
) -> Option<&'static str> {
    use ruffle_render::commands::RenderBlendMode;
    commands.commands.iter().find_map(|command| match command {
        Command::RenderBitmap { bitmap, .. }
            if bitmap == target_handle || &as_texture(bitmap).texture == target_texture => Some("bitmap_alias"),
        Command::RenderShape { shape, .. }
            if as_mesh(shape).draws.iter().any(|draw| {
                matches!(&draw.draw_type, DrawType::Bitmap { texture, .. } if texture == target_texture)
            }) => Some("shape_alias"),
        Command::RenderStage3D { .. } => Some("stage3d"),
        Command::Blend(_, RenderBlendMode::Shader(_)) => Some("shader_blend"),
        Command::Blend(nested, RenderBlendMode::Builtin(_)) =>
            offscreen_fallback(nested, target_handle, target_texture),
        Command::RenderAlphaMask { maskee_commands, mask_commands } =>
            offscreen_fallback(maskee_commands, target_handle, target_texture)
                .or_else(|| offscreen_fallback(mask_commands, target_handle, target_texture)),
        Command::RenderBitmap { .. } | Command::RenderShape { .. }
        | Command::DrawRect { .. } | Command::DrawLine { .. } | Command::DrawLineRect { .. }
        | Command::PushMask | Command::ActivateMask | Command::DeactivateMask | Command::PopMask => None,
    })
}

pub struct WgpuRenderBackend<T: RenderTarget> {
    pub(crate) descriptors: Arc<Descriptors>,
    target: T,
    surface: Surface,
    shape_tessellator: ShapeTessellator,
    // This is currently unused - we just store it to report in
    // `get_viewport_dimensions`
    viewport_scale_factor: f64,
    texture_pool: TexturePool,
    offscreen_texture_pool: TexturePool,
    active_bitmap_bytes: Arc<AtomicU64>,
    active_shape_bytes: Arc<AtomicU64>,
    /// Live GPU resource ledger. Updated on create/release only.
    live: Arc<crate::live::GpuLiveAccounting>,
    submit_cpu_us: Arc<AtomicU64>,
    pub(crate) offscreen_buffer_pool: Arc<BufferPool<wgpu::Buffer, BufferDimensions>>,
    chunk_buffers: ChunkBuffers,
    active_frame: ActiveFrame,
    profiler: GpuProfiler,
    /// Frames submitted since start-up; only used by the opt-in GPU report.
    gpu_report_frames: u64,
    #[cfg(test)]
    force_fresh_offscreen: bool,
}

impl WgpuRenderBackend<SwapChainTarget> {
    #[cfg(target_family = "wasm")]
    pub async fn for_canvas(
        canvas: web_sys::HtmlCanvasElement,
        webgpu: bool,
    ) -> Result<Self, Error> {
        let backends = if webgpu {
            wgpu::Backends::BROWSER_WEBGPU
        } else {
            wgpu::Backends::GL
        };
        let instance = create_wgpu_instance(
            backends,
            wgpu::BackendOptions {
                gl: wgpu::GlBackendOptions {
                    // See <https://github.com/gfx-rs/wgpu/releases/tag/v25.0.0>
                    fence_behavior: wgpu::GlFenceBehavior::AutoFinish,
                    ..Default::default()
                },
                ..Default::default()
            },
            None,
        );
        let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas))?;
        let (adapter, device, queue) = request_adapter_and_device(
            backends,
            &instance,
            Some(&surface),
            wgpu::PowerPreference::HighPerformance,
        )
        .await?;
        let descriptors = Descriptors::new(instance, adapter, device, queue);
        let target =
            SwapChainTarget::new(surface, &descriptors.adapter, (1, 1), &descriptors.device);
        Self::new(Arc::new(descriptors), target)
    }

    /// # Safety
    ///  See [`wgpu::SurfaceTargetUnsafe`] variants for safety requirements.
    ///
    /// Since wgpu 29, a display handle is needed at instance creation time:
    /// pass one via `display`, or make sure the `window` target carries a raw
    /// display handle (note that `SurfaceTargetUnsafe::from_window` does not
    /// provide one). Prefer passing `display` - some backends (e.g. GL via
    /// EGL) select their platform when the instance is created, before the
    /// target's display handle is seen.
    #[cfg(not(target_family = "wasm"))]
    pub unsafe fn for_window_unsafe(
        window: wgpu::SurfaceTargetUnsafe,
        size: (u32, u32),
        backend: wgpu::Backends,
        power_preference: wgpu::PowerPreference,
        display: Option<Box<dyn wgpu::wgt::WgpuHasDisplayHandle>>,
    ) -> Result<Self, Error> {
        if wgpu::Backends::SECONDARY.contains(backend) {
            tracing::warn!(
                "{} graphics backend support may not be fully supported.",
                format_list(&get_backend_names(backend), "and")
            );
        }
        let instance = create_wgpu_instance(backend, wgpu::BackendOptions::default(), display);
        let surface = unsafe { instance.create_surface_unsafe(window)? };
        let (adapter, device, queue) = futures::executor::block_on(request_adapter_and_device(
            backend,
            &instance,
            Some(&surface),
            power_preference,
        ))?;
        let descriptors = Descriptors::new(instance, adapter, device, queue);
        let target = SwapChainTarget::new(surface, &descriptors.adapter, size, &descriptors.device);
        Self::new(Arc::new(descriptors), target)
    }

    /// # Safety
    ///  See [`wgpu::SurfaceTargetUnsafe`] variants for safety requirements.
    #[cfg(not(target_family = "wasm"))]
    pub unsafe fn recreate_surface_unsafe(
        &mut self,
        window: wgpu::SurfaceTargetUnsafe,
        size: (u32, u32),
    ) -> Result<(), Error> {
        let descriptors = &self.descriptors;
        let surface = unsafe { descriptors.wgpu_instance.create_surface_unsafe(window)? };
        self.target =
            SwapChainTarget::new(surface, &descriptors.adapter, size, &descriptors.device);
        Ok(())
    }

    pub fn request_region_capture(
        &mut self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        callback: crate::target::RegionCaptureCallback,
    ) -> bool {
        self.target.request_region_capture(x, y, width, height, callback)
    }
}

#[cfg(not(target_family = "wasm"))]
impl WgpuRenderBackend<crate::target::TextureTarget> {
    pub fn for_offscreen(
        size: (u32, u32),
        backend: wgpu::Backends,
        power_preference: wgpu::PowerPreference,
    ) -> Result<Self, Error> {
        if wgpu::Backends::SECONDARY.contains(backend) {
            tracing::warn!(
                "{} graphics backend support may not be fully supported.",
                format_list(&get_backend_names(backend), "and")
            );
        }
        let instance = create_wgpu_instance(backend, wgpu::BackendOptions::default(), None);
        let (adapter, device, queue) = futures::executor::block_on(request_adapter_and_device(
            backend,
            &instance,
            None,
            power_preference,
        ))?;
        let descriptors = Descriptors::new(instance, adapter, device, queue);
        let target = crate::target::TextureTarget::new(&descriptors.device, size)?;
        Self::new(Arc::new(descriptors), target)
    }

    pub fn capture_frame(&self) -> Option<image::RgbaImage> {
        use crate::utils::try_buffer_to_image;
        if let Some(buffer_info) = &self.target.buffer {
            let (buffer, dimensions) = buffer_info.buffer.inner();
            match try_buffer_to_image(
                &self.descriptors.device, buffer, dimensions, None, self.target.size,
            ) {
                Ok(image) => Some(image),
                Err(error) => {
                    if let MaybeOwnedBuffer::Borrowed(entry, _) = &buffer_info.buffer {
                        entry.poison();
                    }
                    tracing::error!("Frame capture failed: {error}");
                    None
                }
            }
        } else {
            None
        }
    }
}

impl<T: RenderTarget> WgpuRenderBackend<T> {
    pub fn new(descriptors: Arc<Descriptors>, target: T) -> Result<Self, Error> {
        if target.width() > descriptors.limits.max_texture_dimension_2d
            || target.height() > descriptors.limits.max_texture_dimension_2d
        {
            return Err(format!(
                "Render target texture cannot be larger than {}px on either dimension (requested {} x {})",
                descriptors.limits.max_texture_dimension_2d,
                target.width(),
                target.height()
            )
                .into());
        }

        let surface = Surface::new(
            &descriptors,
            StageQuality::Low,
            target.width(),
            target.height(),
            target.format(),
        );

        // The limit covers idle logical buffer bytes, not in-flight resources or
        // allocation overhead. Large buffers are dropped instead of kept forever.
        let offscreen_buffer_pool = BufferPool::new_bounded(
            Box::new(|descriptors: &Descriptors, dimensions: &BufferDimensions| {
                descriptors.device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: dimensions.size(),
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                })
            }),
            MAX_CACHED_READBACK_BYTES,
            |(buffer, _): &(wgpu::Buffer, BufferDimensions)| buffer.size(),
        )
        .with_buffer_destroy(
            |buffer| buffer.destroy(),
            crate::buffer_pool::MAX_READBACK_IDLE_FRAMES,
        );

        let chunk_buffers = ChunkBuffers::new(&descriptors);
        let submit_cpu_us = Arc::new(AtomicU64::new(0));
        let active_frame = ActiveFrame::with_submit_counter(&descriptors, Arc::clone(&submit_cpu_us));

        let profiler_settings = GpuProfilerSettings {
            enable_timer_queries: cfg!(feature = "profile-with-tracy"),
            enable_debug_groups: cfg!(feature = "render_debug_labels"),
            ..Default::default()
        };
        #[cfg(feature = "profile-with-tracy")]
        let profiler = GpuProfiler::new_with_tracy_client(
            profiler_settings,
            descriptors.backend,
            &descriptors.device,
            &descriptors.queue,
        )?;
        #[cfg(not(feature = "profile-with-tracy"))]
        let profiler = GpuProfiler::new(&descriptors.device, profiler_settings)?;

        // Vulkan keeps large idle textures resident far longer than DX12 and the
        // R7 measurements showed 16-64 MiB steady-state frames parked on the idle
        // cache. Tighten *only* the idle bounds there; DX12 keeps the validated
        // 32 MiB / 90 frames, and MAX_CACHED_TEXTURE_BYTES stays at 128 MiB.
        let texture_pool = if descriptors.adapter.get_info().backend == wgpu::Backend::Vulkan {
            TexturePool::new_with_limits(TexturePoolLimits::vulkan())
        } else {
            TexturePool::new()
        };
        let offscreen_texture_pool = texture_pool.with_shared_budget();

        // Clone before the struct literal consumes `descriptors`.
        let live = Arc::clone(&descriptors.live);
        Ok(Self {
            descriptors,
            target,
            surface,
            shape_tessellator: ShapeTessellator::new(),
            viewport_scale_factor: 1.0,
            texture_pool,
            offscreen_texture_pool,
            active_bitmap_bytes: Arc::new(AtomicU64::new(0)),
            active_shape_bytes: Arc::new(AtomicU64::new(0)),
            live,
            submit_cpu_us,
            offscreen_buffer_pool: Arc::new(offscreen_buffer_pool),
            chunk_buffers,
            active_frame,
            profiler,
            gpu_report_frames: 0,
            #[cfg(test)]
            force_fresh_offscreen: false,
        })
    }

    /// Opt-in, low-frequency GPU memory summary. A no-op unless
    /// `MOLEHERO_GPU_REPORT=1` was set when the process started.
    fn maybe_report_gpu_memory(&mut self) {
        if !gpu_report_enabled() {
            return;
        }
        self.gpu_report_frames = self.gpu_report_frames.wrapping_add(1);
        if self.gpu_report_frames % GPU_REPORT_INTERVAL_FRAMES != 0 {
            return;
        }
        let (pool_idle_bytes, pool_reserved_bytes) = self.texture_pool.memory_stats();
        let (deferred_texture_count, deferred_texture_bytes) =
            self.descriptors.deferred_destroys.deferred_snapshot();
        let (deferred_buffer_count, deferred_buffer_bytes) =
            self.descriptors.deferred_destroy_buffers.deferred_snapshot();
        let mib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
        tracing::info!(
            "GPU report @{} frames: pool_idle={:.1}MiB pool_reserved={:.1}MiB deferred_tex={}({:.1}MiB) deferred_buf={}({:.1}MiB)",
            self.gpu_report_frames,
            mib(pool_idle_bytes),
            mib(pool_reserved_bytes),
            deferred_texture_count,
            mib(deferred_texture_bytes),
            deferred_buffer_count,
            mib(deferred_buffer_bytes),
        );
        self.log_gpu_report();
    }

    /// wgpu's own report lists every live resource, so only the head of it is
    /// logged; the numbers above are the ones that matter for the ledger.
    #[cfg(not(target_family = "wasm"))]
    fn log_gpu_report(&self) {
        let report = format!("{:?}", self.descriptors.wgpu_instance.generate_report());
        let summary: String = report.chars().take(600).collect();
        tracing::info!("GPU report detail: {summary}");
    }

    #[cfg(target_family = "wasm")]
    fn log_gpu_report(&self) {
        tracing::info!("GPU report detail: unavailable on this target");
    }

    fn register_shape_internal(
        &mut self,
        shape: DistilledShape,
        bitmap_source: &dyn BitmapSource,
        scale: f32,
    ) -> Mesh {
        let shape_id = shape.id;
        let lyon_mesh =
            self.shape_tessellator
                .tessellate_shape_with_scale(shape, bitmap_source, scale);

        let mut bounds: Option<[f32; 4]> = None;
        let mut finite_vertices = true;
        for vertex in lyon_mesh.draws.iter().flat_map(|draw| &draw.vertices) {
            if !vertex.x.is_finite() || !vertex.y.is_finite() {
                finite_vertices = false;
                break;
            }
            match &mut bounds {
                Some([min_x, min_y, max_x, max_y]) => {
                    *min_x = min_x.min(vertex.x);
                    *min_y = min_y.min(vertex.y);
                    *max_x = max_x.max(vertex.x);
                    *max_y = max_y.max(vertex.y);
                }
                None => bounds = Some([vertex.x, vertex.y, vertex.x, vertex.y]),
            }
        }
        if !finite_vertices {
            bounds = None;
        }

        let mut draws = Vec::with_capacity(lyon_mesh.draws.len());
        let mut uniform_buffer = BufferBuilder::new(
            &self.descriptors.limits,
            self.descriptors.limits.min_uniform_buffer_offset_alignment,
        );
        let mut vertex_buffer = BufferBuilder::new(&self.descriptors.limits, 0);
        let mut index_buffer = BufferBuilder::new(&self.descriptors.limits, 0);
        let mut indices_so_far = 0;
        let mut gradients = Vec::with_capacity(lyon_mesh.gradients.len());

        for gradient in lyon_mesh.gradients {
            gradients.push(CommonGradient::new(
                &self.descriptors,
                gradient,
                &mut uniform_buffer,
            ));
        }

        for draw in lyon_mesh.draws {
            let draw_id = draws.len();
            if let Some(draw) = PendingDraw::new(
                self,
                bitmap_source,
                draw,
                shape_id,
                draw_id,
                &mut vertex_buffer,
                &mut index_buffer,
                &mut indices_so_far,
            ) {
                draws.push(draw);
            }
        }

        let uniform_buffer = uniform_buffer.finish(
            &self.descriptors.device,
            create_debug_label!("Shape {} uniforms", shape_id),
            wgpu::BufferUsages::UNIFORM,
        );
        let vertex_buffer = vertex_buffer.finish(
            &self.descriptors.device,
            create_debug_label!("Shape {} vertices", shape_id),
            wgpu::BufferUsages::VERTEX,
        );
        let index_buffer = index_buffer.finish(
            &self.descriptors.device,
            create_debug_label!("Shape {} indices", shape_id),
            wgpu::BufferUsages::INDEX,
        );

        let draws = draws
            .into_iter()
            .map(|d| d.finish(&self.descriptors, &uniform_buffer, &gradients))
            .collect();

        let vertex_bytes = vertex_buffer.size();
        let index_bytes = index_buffer.size();
        let bytes = vertex_bytes + index_bytes;
        Mesh {
            bounds,
            draws,
            vertex_buffer: crate::TrackedBuffer::new(
                vertex_buffer,
                Some(Arc::new(crate::live::BufferCharge::new(
                    Arc::clone(&self.live),
                    true,
                    vertex_bytes,
                ))),
                Some(Arc::clone(&self.descriptors.deferred_destroy_buffers)),
            ),
            index_buffer: crate::TrackedBuffer::new(
                index_buffer,
                Some(Arc::new(crate::live::BufferCharge::new(
                    Arc::clone(&self.live),
                    true,
                    index_bytes,
                ))),
                Some(Arc::clone(&self.descriptors.deferred_destroy_buffers)),
            ),
            _memory_charge: crate::MemoryCharge::new(&self.active_shape_bytes, bytes),
        }
    }

    fn clamp_bitmap(&self, bitmap: &mut Bitmap) -> bool {
        let max_size = self.descriptors.limits.max_texture_dimension_2d;
        if bitmap.width() > max_size || bitmap.height() > max_size {
            let image =
                image::RgbaImage::from_raw(bitmap.width(), bitmap.height(), bitmap.data().to_vec())
                    .expect("Width and height of bitmap must match bitmap data");

            let ratio = bitmap.width() as f32 / bitmap.height() as f32;
            let mut width = bitmap.width();
            let mut height = bitmap.height();
            if width > max_size {
                width = max_size;
                height = (max_size as f32 / ratio) as u32;
            }
            if height > max_size {
                height = max_size;
                width = (max_size as f32 * ratio) as u32;
            }
            let resized = image::imageops::resize(&image, width, height, FilterType::CatmullRom);
            *bitmap = Bitmap::new(width, height, BitmapFormat::Rgba, resized.into_raw());
            true
        } else {
            false
        }
    }

    fn collect_frame_activity(&mut self) {
        let (bytes, creates, uploads) = self.texture_pool.take_activity();
        self.active_frame.note_transient_bytes(bytes);
        self.active_frame.breakdown.texture_creates = self.active_frame.breakdown.texture_creates
            .saturating_add(creates.min(u32::MAX as u64) as u32);
        self.active_frame.breakdown.tex_pool_miss = self.active_frame.breakdown.tex_pool_miss
            .saturating_add(creates.min(u32::MAX as u64) as u32);
        let buffer_uploads = self.chunk_buffers.take_upload_bytes().saturating_add(uploads);
        self.active_frame.breakdown.upload_buf_bytes = self.active_frame.breakdown.upload_buf_bytes
            .saturating_add(buffer_uploads);
        self.active_frame.breakdown.upload_bytes = self.active_frame.breakdown.upload_bytes
            .saturating_add(buffer_uploads);
    }

    pub fn descriptors(&self) -> &Arc<Descriptors> {
        &self.descriptors
    }

    pub fn target(&self) -> &T {
        &self.target
    }

    pub fn target_mut(&mut self) -> &mut T {
        &mut self.target
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.descriptors.device
    }

    pub fn make_queue_sync_handle(
        &self,
        target: TextureTarget,
        index: Option<SubmissionIndex>,
        destination: BitmapHandle,
        copy_area: PixelRegion,
    ) -> Box<QueueSyncHandle> {
        match target.take_buffer() {
            None => Box::new(QueueSyncHandle::NotCopied {
                handle: destination,
                copy_area,
                descriptors: self.descriptors.clone(),
                pool: self.offscreen_buffer_pool.clone(),
            }),
            Some(TextureBufferInfo {
                buffer: MaybeOwnedBuffer::Borrowed(buffer, copy_dimensions),
                ..
            }) => Box::new(QueueSyncHandle::AlreadyCopied {
                index,
                buffer,
                copy_dimensions,
                descriptors: self.descriptors.clone(),
            }),
            Some(TextureBufferInfo {
                buffer: MaybeOwnedBuffer::Owned(..),
                ..
            }) => unreachable!("Buffer must be Borrowed as it was set to be Borrowed earlier"),
        }
    }
}

impl<T: RenderTarget + 'static> RenderBackend for WgpuRenderBackend<T> {
    fn memory_stats(&self) -> Option<RenderMemoryStats> {
        let (texture_cached_bytes, texture_reserved_bytes) = self.texture_pool.memory_stats();
        let (readback_cached_bytes, readback_reserved_bytes) = self.offscreen_buffer_pool.memory_stats();
        let (pool_active_bytes, pool_active_unknown_items) = self.texture_pool.active_stats();
        Some(RenderMemoryStats {
            texture_cached_bytes,
            texture_reserved_bytes,
            readback_cached_bytes,
            readback_reserved_bytes,
            active_bitmap_bytes: Some(self.active_bitmap_bytes.load(Ordering::Relaxed)),
            active_shape_bytes: Some(self.active_shape_bytes.load(Ordering::Relaxed)),
            pool_active_bytes: Some(pool_active_bytes),
            readback_active_bytes: Some(self.offscreen_buffer_pool.active_bytes()),
            pool_active_unknown_items,
        })
    }

    fn set_background_memory_mode(&mut self, enabled: bool) {
        self.texture_pool.set_background_mode(enabled);
        self.offscreen_texture_pool.set_background_mode(enabled);
        self.offscreen_buffer_pool.set_background_mode(enabled);
        self.descriptors.deferred_destroys.set_background_mode(enabled);
        self.descriptors.deferred_destroy_buffers.set_background_mode(enabled);
        tracing::info!("background memory mode: enabled={enabled}");
    }

    fn take_submit_cpu_us(&mut self) -> u64 {
        crate::take_submit_cpu_us(&self.submit_cpu_us)
    }

    fn take_frame_breakdown(&mut self) -> RenderFrameBreakdown {
        self.collect_frame_activity();
        std::mem::take(&mut self.active_frame.breakdown)
    }

    fn readback_bitmap(
        &mut self,
        handle: &BitmapHandle,
        with_rgba: &mut dyn FnMut(&[u8], u32),
    ) -> Result<(), BitmapError> {
        let texture = (&*handle.0 as &dyn Any).downcast_ref::<Texture>()
            .ok_or_else(|| BitmapError::ReadbackFailed("invalid bitmap handle".into()))?;
        let copy_area = PixelRegion::for_whole_size(texture.texture.width(), texture.texture.height());
        let sync = QueueSyncHandle::NotCopied {
            handle: handle.clone(),
            copy_area,
            descriptors: self.descriptors.clone(),
            pool: self.offscreen_buffer_pool.clone(),
        };
        sync.capture(|bytes, pitch| with_rgba(bytes, pitch), &mut self.active_frame)
    }

    fn set_viewport_dimensions(&mut self, dimensions: ViewportDimensions) {
        // Avoid panics from creating 0-sized framebuffers.
        // TODO: find a way to bubble an error when the size is too large
        let width = std::cmp::max(
            std::cmp::min(
                dimensions.width,
                self.descriptors.limits.max_texture_dimension_2d,
            ),
            1,
        );
        let height = std::cmp::max(
            std::cmp::min(
                dimensions.height,
                self.descriptors.limits.max_texture_dimension_2d,
            ),
            1,
        );
        self.target.resize(&self.descriptors.device, width, height);

        self.surface = Surface::new(
            &self.descriptors,
            self.surface.quality(),
            width,
            height,
            self.target.format(),
        );

        self.viewport_scale_factor = dimensions.scale_factor;
        self.texture_pool = self.offscreen_texture_pool.with_shared_budget();
    }

    fn create_context3d(
        &mut self,
        profile: Context3DProfile,
    ) -> Result<Box<dyn Context3D>, BitmapError> {
        Ok(Box::new(WgpuContext3D::new(
            self.descriptors.clone(),
            profile,
            Arc::clone(&self.submit_cpu_us),
        )))
    }

    fn debug_info(&self) -> Cow<'static, str> {
        let mut result = vec![];
        result.push("Renderer: wgpu".to_string());

        let info = self.descriptors.adapter.get_info();
        result.push(format!("Adapter Backend: {:?}", info.backend));
        result.push(format!("Adapter Name: {:?}", info.name));
        result.push(format!("Adapter Device Type: {:?}", info.device_type));
        result.push(format!("Adapter Driver Name: {:?}", info.driver));
        result.push(format!("Adapter Driver Info: {:?}", info.driver_info));

        let enabled_features = self.descriptors.device.features();
        let available_features = self.descriptors.adapter.features() - enabled_features;
        let current_limits = &self.descriptors.limits;

        result.push(format!("Enabled features: {enabled_features:?}"));
        result.push(format!("Available features: {available_features:?}"));
        result.push(format!("Current limits: {current_limits:?}"));
        result.push(format!("Surface quality: {}", self.surface.quality()));
        result.push(format!("Surface samples: {}", self.surface.sample_count()));
        result.push(format!("Surface size: {:?}", self.surface.size()));

        Cow::Owned(result.join("\n"))
    }

    fn name(&self) -> &'static str {
        if cfg!(target_family = "wasm") {
            let info = self.descriptors.adapter.get_info();
            if info.backend == wgpu::Backend::BrowserWebGpu {
                "webgpu"
            } else {
                "wgpu-webgl"
            }
        } else {
            "wgpu"
        }
    }

    fn set_quality(&mut self, quality: StageQuality) {
        self.surface = Surface::new(
            &self.descriptors,
            quality,
            self.surface.size().width,
            self.surface.size().height,
            self.target.format(),
        );
    }

    fn viewport_dimensions(&self) -> ViewportDimensions {
        ViewportDimensions {
            width: self.target.width(),
            height: self.target.height(),
            scale_factor: self.viewport_scale_factor,
        }
    }

    #[instrument(level = "debug", skip_all)]
    fn register_shape(
        &mut self,
        shape: DistilledShape,
        bitmap_source: &dyn BitmapSource,
    ) -> ShapeHandle {
        let mesh = self.register_shape_internal(shape, bitmap_source, 1.0);
        ShapeHandle(Arc::new(mesh))
    }

    #[instrument(level = "debug", skip_all)]
    fn register_shape_with_scale(
        &mut self,
        shape: DistilledShape,
        bitmap_source: &dyn BitmapSource,
        scale: f32,
    ) -> ShapeHandle {
        let mesh = self.register_shape_internal(shape, bitmap_source, scale);
        ShapeHandle(Arc::new(mesh))
    }

    #[instrument(level = "debug", skip_all)]
    fn gpu_live_breakdown(&self) -> Option<ruffle_render::backend::GpuLiveBreakdown> {
        let (pool_idle_bytes, _pool_reserved_bytes) = self.texture_pool.memory_stats();
        let (pool_active_bytes, _pool_active_unknown_items) = self.texture_pool.active_stats();
        // Resources whose owner is gone but whose allocation is still committed
        // belong in the live ledger, exactly like the resources still in use.
        let (deferred_texture_count, deferred_texture_bytes) =
            self.descriptors.deferred_destroys.deferred_snapshot();
        let (deferred_buffer_count, deferred_buffer_bytes) =
            self.descriptors.deferred_destroy_buffers.deferred_snapshot();
        let (empty_pooled_count, empty_pooled_bytes) =
            self.descriptors.deferred_destroys.reusable_snapshot();
        Some(self.live.breakdown_with(crate::live::LiveExtras {
            pool_idle_bytes,
            pool_active_bytes,
            deferred_texture_count,
            deferred_texture_bytes,
            deferred_buffer_count,
            deferred_buffer_bytes,
            empty_pooled_count,
            empty_pooled_bytes,
        }))
    }

    #[instrument(level = "debug", skip_all)]
    fn submit_frame(
        &mut self,
        clear: Color,
        commands: CommandList,
        cache_entries: Vec<BitmapCacheEntry>,
    ) {
        let Some(frame_output) = self.target.get_next_texture() else {
            // Attempt to recreate the swap chain in this case.
            self.target.resize(
                &self.descriptors.device,
                self.target.width(),
                self.target.height(),
            );
            return;
        };

        for entry in cache_entries {
            let draw_started = frame_now();
            let texture = as_texture(&entry.handle);
            let cache_segments_before = self.offscreen_texture_pool.streamed_segments();
            let surface = Surface::new(
                &self.descriptors,
                offscreen_quality(self.surface.quality(), texture.texture.width(), texture.texture.height()),
                texture.texture.width(),
                texture.texture.height(),
                wgpu::TextureFormat::Rgba8Unorm,
            );
            if entry.filters.is_empty() {
                surface.draw_commands(
                    RenderTargetMode::ExistingWithColor(
                        texture.texture.clone(),
                        wgpu::Color {
                            r: f64::from(entry.clear.r) / 255.0,
                            g: f64::from(entry.clear.g) / 255.0,
                            b: f64::from(entry.clear.b) / 255.0,
                            a: f64::from(entry.clear.a) / 255.0,
                        },
                    ),
                    &self.descriptors,
                    entry.commands,
                    &mut self.active_frame.staging_belt,
                    &mut self.chunk_buffers,
                    &mut self
                        .profiler
                        .scope("Draw to CAB", &mut self.active_frame.command_encoder),
                    LayerRef::None,
                    &mut self.offscreen_texture_pool,
                );
            } else {
                let mut scope = self
                    .profiler
                    .scope("Filters", &mut self.active_frame.command_encoder);
                // We're relying on there being no impotent filters here,
                // so that we can safely start by using the actual CAB texture.
                // It's guaranteed that at least one filter would have used it and moved the target to something else,
                // letting us safely copy back to it later.
                let mut target = surface.draw_commands(
                    RenderTargetMode::ExistingWithColor(
                        texture.texture.clone(),
                        wgpu::Color {
                            r: f64::from(entry.clear.r) / 255.0,
                            g: f64::from(entry.clear.g) / 255.0,
                            b: f64::from(entry.clear.b) / 255.0,
                            a: f64::from(entry.clear.a) / 255.0,
                        },
                    ),
                    &self.descriptors,
                    entry.commands,
                    &mut self.active_frame.staging_belt,
                    &mut self.chunk_buffers,
                    &mut scope.scope("Draw to CAB"),
                    LayerRef::None,
                    &mut self.offscreen_texture_pool,
                );
                for filter in entry.filters {
                    target = self.descriptors.filters.apply(
                        &self.descriptors,
                        &mut scope.scope(filter.name()),
                        &mut self.offscreen_texture_pool,
                        &mut self.active_frame.staging_belt,
                        FilterSource::for_entire_texture(target.color_texture()),
                        filter,
                    );
                }
                run_copy_pipeline(
                    &self.descriptors,
                    texture.texture.format(),
                    &texture.texture.create_view(&Default::default()),
                    target.color_view(),
                    target.color_texture().sample_count(),
                    &mut scope.scope("Copy filtered to CAB"),
                );
            }
            self.active_frame.breakdown.draw_commands_us = self.active_frame.breakdown.draw_commands_us
                .saturating_add(frame_elapsed_us(draw_started));
            self.collect_frame_activity();
            // Periodically flush GPU work to prevent OOM when many cache entries
            // accumulate (e.g. when a large container's cacheAsBitmap is skipped
            // but its hundreds of children each have their own bitmap caches).
            let streamed_segments_delta = self
                .offscreen_texture_pool
                .streamed_segments()
                .saturating_sub(cache_segments_before);
            let flush_weight = (streamed_segments_delta as u32).saturating_mul(4).max(1);
            self.active_frame
                .maybe_flush_with_weight(&self.descriptors, flush_weight);
        }

        let draw_started = frame_now();
        self.surface.draw_commands_and_copy_to(
            frame_output.view(),
            RenderTargetMode::FreshWithColor(wgpu::Color {
                r: f64::from(clear.r) / 255.0,
                g: f64::from(clear.g) / 255.0,
                b: f64::from(clear.b) / 255.0,
                a: f64::from(clear.a) / 255.0,
            }),
            &self.descriptors,
            &mut self.active_frame.staging_belt,
            &mut self.chunk_buffers,
            &mut self
                .profiler
                .scope("Frame commands", &mut self.active_frame.command_encoder),
            commands,
            LayerRef::None,
            &mut self.texture_pool,
        );
        self.active_frame.breakdown.draw_commands_us = self.active_frame.breakdown.draw_commands_us
            .saturating_add(frame_elapsed_us(draw_started));
        self.collect_frame_activity();
        self.profiler
            .resolve_queries(&mut self.active_frame.command_encoder);

        self.active_frame
            .submit_for_target(&self.descriptors, &self.target, frame_output);
        // The offscreen pool used to be replaced here on every frame, which threw away the
        // render targets the map caches had just paid for and left the pool useless for the
        // one workload it exists for. Its byte budget in `buffer_pool.rs` keeps it bounded.
        let maintenance_started = frame_now();
        self.offscreen_texture_pool.advance_frame();
        self.offscreen_buffer_pool.advance_frame();
        self.chunk_buffers.finish_frame(&self.descriptors.device);
        self.active_frame.breakdown.pool_maint_us = self.active_frame.breakdown.pool_maint_us
            .saturating_add(frame_elapsed_us(maintenance_started));
        // Make progress on deferred resource destruction without waiting for the GPU.
        let poll_started = frame_now();
        if let Err(error) = self.descriptors.device.poll(wgpu::PollType::Poll) {
            tracing::error!("GPU device poll failed: {error}");
        }
        self.active_frame.breakdown.device_poll_us = self.active_frame.breakdown.device_poll_us
            .saturating_add(frame_elapsed_us(poll_started));
        // Explicitly destroy textures whose owners dropped them at least three
        // submitted frames ago. Keeping the handles alive while commands may
        // still reference them protects against use-after-destroy; once the
        // delay has elapsed this releases the underlying DX12 allocation to the
        // allocator instead of leaving it committed until process exit.
        self.descriptors.deferred_destroys.advance_frame();
        for texture in self
            .descriptors
            .deferred_destroys
            .take_ready(crate::DEFERRED_DESTROY_FRAMES)
        {
            texture.destroy();
        }
        // Buffers follow the same rule: a mesh can be evicted while commands
        // that reference its vertex/index buffers are still in flight. The
        // queue also holds the ledger charge, so the live counters keep counting
        // these bytes until the allocation is actually released here.
        self.descriptors.deferred_destroy_buffers.advance_frame();
        for retired in self
            .descriptors
            .deferred_destroy_buffers
            .take_ready(crate::DEFERRED_DESTROY_FRAMES)
        {
            retired.destroy();
        }
        for texture in self
            .descriptors
            .deferred_destroys
            .promote_reusable(crate::DEFERRED_DESTROY_FRAMES)
        {
            texture.destroy();
        }
        self.profiler
            .end_frame()
            .expect("Frame should end successfully");
        let timestamp_period = self.descriptors.queue.get_timestamp_period();
        self.profiler.process_finished_frame(timestamp_period);
        self.maybe_report_gpu_memory();

    }

    #[instrument(level = "debug", skip_all)]
    fn register_bitmap(&mut self, bitmap: Bitmap<'_>) -> Result<BitmapHandle, BitmapError> {
        let mut bitmap = bitmap.to_rgba();

        self.clamp_bitmap(&mut bitmap);

        let extent = wgpu::Extent3d {
            width: bitmap.width(),
            height: bitmap.height(),
            depth_or_array_layers: 1,
        };

        // Bitmap reuse is disabled: dropping the BitmapHandle does not guarantee that
        // meshes, wgpu texture/view clones, or bind groups have released the resource.
        // Queue writes for reused textures can also precede older unsubmitted commands.
        // Observed reuse was only about 1-2.5% in field logs.
        let texture_label = create_debug_label!("Bitmap");
        let texture = self
            .descriptors
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: texture_label.as_deref(),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC,
            });

        // wgpu zero-initializes new textures before use; skip a redundant blank upload.
        // Above 4 MiB, avoid scanning an entire blank image just to skip the upload.
        self.active_frame.breakdown.texture_creates = self.active_frame.breakdown.texture_creates.saturating_add(1);
        self.active_frame.breakdown.tex_bmp = self.active_frame.breakdown.tex_bmp.saturating_add(1);
        if bitmap.data().len() > 64 * 1024 || bitmap_has_nonzero_bytes(bitmap.data()) {
            self.active_frame.breakdown.upload_bytes = self.active_frame.breakdown.upload_bytes.saturating_add(bitmap.data().len() as u64);
            self.active_frame.breakdown.upload_bmp_bytes = self.active_frame.breakdown.upload_bmp_bytes.saturating_add(bitmap.data().len() as u64);
            self.descriptors.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: Default::default(),
                    aspect: wgpu::TextureAspect::All,
                },
                bitmap.data(),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * extent.width),
                    rows_per_image: None,
                },
                extent,
            );
        }

        let bytes = u64::from(extent.width) * u64::from(extent.height) * 4;
        // A bitmap upload is exactly the class of resource the live ledger exists
        // for: it is invisible to `active_bitmap_bytes` once the handle drops, yet
        // DX12 keeps the committed block until the deferred destroy runs.
        let charge = Arc::new(crate::live::TextureCharge::new(
            Arc::clone(&self.live),
            crate::live::TextureClass::Bmp,
            bytes,
            1,
        ));
        let handle = BitmapHandle(Arc::new(Texture {
            retire: Some(crate::RetireTarget::tracked_destroy_only(
                Arc::clone(&self.descriptors.deferred_destroys),
                charge,
            )),
            _memory_charge: Some(crate::MemoryCharge::new(&self.active_bitmap_bytes, bytes)),
            view: texture.create_view(&Default::default()),
            texture,
            repeating_linear: Default::default(),
            repeating_nearest: Default::default(),
            clamped_linear: Default::default(),
            clamped_nearest: Default::default(),
            copy_count: Cell::new(0),
        }));

        Ok(handle)
    }

    #[instrument(level = "debug", skip_all)]
    fn update_texture(
        &mut self,
        handle: &BitmapHandle,
        bitmap: Bitmap<'_>,
        mut region: PixelRegion,
    ) -> Result<(), BitmapError> {
        if region.width() == 0 || region.height() == 0 {
            // Nothing to do. It's important to bail out now, as the
            // write_texture call panics when the source buffer is of zero size.
            return Ok(());
        }

        let texture = as_texture(handle);

        let mut bitmap = bitmap.to_rgba();
        if self.clamp_bitmap(&mut bitmap) {
            // If we're updating a resized texture, just redo the whole thing.
            // We can't trivially map pixel regions as we use a filter to resize.
            region = PixelRegion::for_whole_size(bitmap.width(), bitmap.height());
        }

        let extent = wgpu::Extent3d {
            width: region.width(),
            height: region.height(),
            depth_or_array_layers: 1,
        };

        if self.active_frame.has_recorded_commands() {
            // Commands recorded earlier in this frame may reference the texture,
            // so the write has to be submitted before it. When nothing has been
            // recorded yet the upload is ordered with the next submission and the
            // forced flush (which breaks batching) is unnecessary.
            self.active_frame.submit_direct(&self.descriptors);
        }
        self.active_frame.breakdown.upload_bytes = self.active_frame.breakdown.upload_bytes
            .saturating_add(u64::from(extent.width) * u64::from(extent.height) * 4);
        self.active_frame.breakdown.upload_upd_bytes = self.active_frame.breakdown.upload_upd_bytes
            .saturating_add(u64::from(extent.width) * u64::from(extent.height) * 4);
        self.descriptors.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: region.x_min,
                    y: region.y_min,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &bitmap.data()[(region.y_min * texture.texture.width() * 4) as usize
                ..(region.y_max * texture.texture.width() * 4) as usize],
            wgpu::TexelCopyBufferLayout {
                offset: (region.x_min * 4) as wgpu::BufferAddress,
                bytes_per_row: Some(4 * texture.texture.width()),
                rows_per_image: None,
            },
            extent,
        );

        Ok(())
    }

    #[instrument(level = "debug", skip_all)]
    fn render_offscreen(
        &mut self,
        handle: BitmapHandle,
        commands: CommandList,
        quality: StageQuality,
        bounds: PixelRegion,
    ) -> Option<Box<dyn SyncHandle>> {
        let draw_started = frame_now();
        let streamed_before = self.offscreen_texture_pool.streamed_surfaces();
        let texture = as_texture(&handle);

        let extent = wgpu::Extent3d {
            width: texture.texture.width(),
            height: texture.texture.height(),
            depth_or_array_layers: 1,
        };

        let offscreen_quality = offscreen_quality(quality, extent.width, extent.height);

        let target = TextureTarget {
            size: extent,
            texture: texture.texture.clone(),
            format: wgpu::TextureFormat::Rgba8Unorm,
            buffer: None,
        };

        let surface = Surface::new(
            &self.descriptors,
            offscreen_quality,
            texture.texture.width(),
            texture.texture.height(),
            wgpu::TextureFormat::Rgba8Unorm,
        );
        // Draw directly when no command (including nested blends and alpha masks)
        // samples the destination. Unknown shader and Stage3D inputs stay on the
        // copy path because their complete texture dependencies are not visible here.
        let fallback = offscreen_fallback(&commands, &handle, &texture.texture);
        #[cfg(test)]
        let fallback = if self.force_fresh_offscreen {
            Some("test_forced")
        } else {
            fallback
        };
        let direct = fallback.is_none();
        let mode = if direct {
            RenderTargetMode::ExistingWithTexture(target.get_texture())
        } else {
            RenderTargetMode::FreshWithTexture(target.get_texture())
        };
        let mut encoder = self
            .profiler
            .scope("Offscreen commands", &mut self.active_frame.command_encoder);
        if direct {
            let _target = surface.draw_commands(
                mode,
                &self.descriptors,
                commands,
                &mut self.active_frame.staging_belt,
                &mut self.chunk_buffers,
                &mut encoder,
                LayerRef::Current,
                &mut self.offscreen_texture_pool,
            );
        } else {
            surface.draw_commands_and_copy_to(
                &target.texture.create_view(&Default::default()),
                mode,
                &self.descriptors,
                &mut self.active_frame.staging_belt,
                &mut self.chunk_buffers,
                &mut encoder,
                commands,
                LayerRef::Current,
                &mut self.offscreen_texture_pool,
            );
        }
        drop(encoder);
        self.active_frame.breakdown.draw_commands_us = self.active_frame.breakdown.draw_commands_us
            .saturating_add(frame_elapsed_us(draw_started));
        self.collect_frame_activity();
        let streamed_surfaces_delta = self
            .offscreen_texture_pool
            .streamed_surfaces()
            .saturating_sub(streamed_before);
        let flush_weight = if streamed_surfaces_delta > 0 {
            ActiveFrame::MAX_DRAWS_PER_FLUSH
        } else {
            1
        };
        self.active_frame
            .maybe_flush_with_weight(&self.descriptors, flush_weight);
        Some(self.make_queue_sync_handle(target, None, handle, bounds))
    }

    fn is_filter_supported(&self, filter: &Filter) -> bool {
        matches!(
            filter,
            Filter::BlurFilter(_)
                | Filter::GlowFilter(_)
                | Filter::DropShadowFilter(_)
                | Filter::ColorMatrixFilter(_)
                | Filter::ShaderFilter(_)
                | Filter::BevelFilter(_)
                | Filter::DisplacementMapFilter(_)
        )
    }

    fn is_offscreen_supported(&self) -> bool {
        true
    }

    fn apply_filter(
        &mut self,
        source: BitmapHandle,
        source_point: (u32, u32),
        source_size: (u32, u32),
        destination: BitmapHandle,
        dest_point: (i32, i32),
        filter: Filter,
    ) -> Option<Box<dyn SyncHandle>> {
        let source_texture = as_texture(&source);
        let dest_texture = as_texture(&destination);

        let copy_area = PixelRegion::for_whole_size(
            dest_texture.texture.width(),
            dest_texture.texture.height(),
        );

        let target = TextureTarget {
            size: wgpu::Extent3d {
                width: dest_texture.texture.width(),
                height: dest_texture.texture.height(),
                depth_or_array_layers: 1,
            },
            texture: dest_texture.texture.clone(),
            format: wgpu::TextureFormat::Rgba8Unorm,
            buffer: None,
        };

        let draw_started = frame_now();
        let applied_filter = self.descriptors.filters.apply(
            &self.descriptors,
            &mut self.active_frame.command_encoder,
            &mut self.offscreen_texture_pool,
            &mut self.active_frame.staging_belt,
            FilterSource {
                texture: &source_texture.texture,
                point: source_point,
                size: source_size,
            },
            filter,
        );

        self.active_frame.breakdown.draw_commands_us = self.active_frame.breakdown.draw_commands_us
            .saturating_add(frame_elapsed_us(draw_started));
        self.collect_frame_activity();
        let (dest_x, dest_y) = dest_point;

        let src_offset_x = dest_x.min(0).unsigned_abs();
        let src_offset_y = dest_y.min(0).unsigned_abs();

        let final_dest_x = dest_x.max(0) as u32;
        let final_dest_y = dest_y.max(0) as u32;

        let available_width = applied_filter.width().saturating_sub(src_offset_x);
        let available_height = applied_filter.height().saturating_sub(src_offset_y);
        let dest_available_width = dest_texture.texture.width().saturating_sub(final_dest_x);
        let dest_available_height = dest_texture.texture.height().saturating_sub(final_dest_y);

        let copy_width = available_width.min(dest_available_width);
        let copy_height = available_height.min(dest_available_height);

        if copy_width == 0 || copy_height == 0 {
            return None;
        }

        self.active_frame.command_encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: applied_filter.color_texture(),
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: src_offset_x,
                    y: src_offset_y,
                    z: 0,
                },
                aspect: Default::default(),
            },
            wgpu::TexelCopyTextureInfo {
                texture: &dest_texture.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: final_dest_x,
                    y: final_dest_y,
                    z: 0,
                },
                aspect: Default::default(),
            },
            wgpu::Extent3d {
                width: copy_width,
                height: copy_height,
                depth_or_array_layers: 1,
            },
        );

        self.active_frame.maybe_flush(&self.descriptors);
        Some(self.make_queue_sync_handle(target, None, destination, copy_area))
    }

    fn compile_pixelbender_shader(
        &mut self,
        shader: PixelBenderShader,
    ) -> Result<PixelBenderShaderHandle, BitmapError> {
        self.compile_pixelbender_shader_impl(shader)
    }

    fn run_pixelbender_shader(
        &mut self,
        shader: PixelBenderShaderHandle,
        arguments: &[PixelBenderShaderArgument],
        target: &PixelBenderTarget,
    ) -> Result<PixelBenderOutput, BitmapError> {
        let output_channels = shader
            .0
            .parsed_shader()
            .output_channels()
            .expect("No output parameter");
        let has_padding = output_channels == 3;

        let texture_format =
            crate::pixel_bender::temporary_texture_format_for_channels(output_channels as u32);

        let target_handle = match target {
            PixelBenderTarget::Bitmap(handle) => handle.clone(),
            PixelBenderTarget::Bytes { width, height } => {
                let extent = wgpu::Extent3d {
                    width: *width,
                    height: *height,
                    depth_or_array_layers: 1,
                };
                // FIXME - cache this texture somehow. We might also want to consider using
                // a compute shader
                let texture_label = create_debug_label!("Temporary pixelbender output texture");
                let texture = self
                    .descriptors
                    .device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: texture_label.as_deref(),
                        size: extent,
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: texture_format,
                        view_formats: &[texture_format],
                        usage: wgpu::TextureUsages::TEXTURE_BINDING
                            | wgpu::TextureUsages::COPY_DST
                            | wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::COPY_SRC,
                    });
                self.active_frame.breakdown.texture_creates = self.active_frame.breakdown.texture_creates.saturating_add(1);
                self.active_frame.breakdown.tex_bmp = self.active_frame.breakdown.tex_bmp.saturating_add(1);
                let charge = Arc::new(crate::live::TextureCharge::new(
                    Arc::clone(&self.live),
                    crate::live::TextureClass::Empty,
                    u64::from(extent.width) * u64::from(extent.height) * 4,
                    1,
                ));
                BitmapHandle(Arc::new(Texture {
                    retire: Some(crate::RetireTarget::tracked_destroy_only(
                        Arc::clone(&self.descriptors.deferred_destroys),
                        charge,
                    )),
                    _memory_charge: None,
                    view: texture.create_view(&Default::default()),
                    texture,
                    repeating_linear: Default::default(),
                    repeating_nearest: Default::default(),
                    clamped_linear: Default::default(),
                    clamped_nearest: Default::default(),
                    copy_count: Cell::new(0),
                }))
            }
        };

        let target_texture = as_texture(&target_handle);

        let extent = wgpu::Extent3d {
            width: target_texture.texture.width(),
            height: target_texture.texture.height(),
            depth_or_array_layers: 1,
        };

        let copy_dimensions = BufferDimensions::new(
            target_texture.texture.width() as usize,
            target_texture.texture.height() as usize,
            target_texture.texture.format(),
        );
        let buffer_info = Some(TextureBufferInfo {
            buffer: MaybeOwnedBuffer::Borrowed(
                self.offscreen_buffer_pool
                    .take(&self.descriptors, copy_dimensions.clone()),
                copy_dimensions,
            ),
            copy_area: PixelRegion::for_whole_size(
                target_texture.texture.width(),
                target_texture.texture.height(),
            ),
        });

        let mut texture_target = TextureTarget {
            size: extent,
            texture: target_texture.texture.clone(),
            format: target_texture.texture.format(),
            buffer: buffer_info,
        };

        let frame_output = texture_target
            .get_next_texture()
            .expect("TextureTargetFrame.get_next_texture is infallible");

        run_pixelbender_shader_impl(
            &self.descriptors,
            shader,
            ShaderMode::ShaderJob,
            arguments,
            &target_texture.texture,
            &mut self.active_frame.command_encoder,
            &mut self.active_frame.staging_belt,
            Some(wgpu::RenderPassColorAttachment {
                view: frame_output.view(),
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            }),
            1,
            // When running a standalone shader, we always process the entire image
            &FilterSource::for_entire_texture(&target_texture.texture),
        )?;

        let index = Some(self.active_frame.submit_for_target(
            &self.descriptors,
            &texture_target,
            frame_output,
        ));

        let sync_handle = self.make_queue_sync_handle(
            texture_target,
            index,
            target_handle,
            PixelRegion::for_whole_size(extent.width, extent.height),
        );

        match target {
            PixelBenderTarget::Bitmap(_) => Ok(PixelBenderOutput::Bitmap(sync_handle)),
            PixelBenderTarget::Bytes { width, .. } => {
                let mut output = None;
                self.resolve_sync_handle(
                    sync_handle,
                    Box::new(|raw_pixels, buffer_width| {
                        let width = *width as usize;

                        if buffer_width as usize
                            != width * output_channels * std::mem::size_of::<f32>()
                        {
                            let mut new_pixels = Vec::new();
                            for row in raw_pixels.chunks(buffer_width as usize) {
                                let actual_row = &row[0..(width * std::mem::size_of::<[f32; 4]>())];

                                for pixel in actual_row
                                    .as_chunks::<{ std::mem::size_of::<[f32; 4]>() }>()
                                    .0
                                {
                                    if has_padding {
                                        // Take the first three channels
                                        new_pixels.extend_from_slice(
                                            &pixel[0..(3 * std::mem::size_of::<f32>())],
                                        );
                                    } else {
                                        // Copy the pixel as-is
                                        new_pixels.extend_from_slice(pixel);
                                    }
                                }
                            }
                            output = Some(new_pixels);
                        } else {
                            output = Some(raw_pixels.to_vec());
                        };
                    }),
                )?;
                Ok(PixelBenderOutput::Bytes(output.unwrap()))
            }
        }
    }

    fn create_empty_texture(
        &mut self,
        width: NonZeroU32,
        height: NonZeroU32,
    ) -> Result<BitmapHandle, BitmapError> {
        let width = width.get();
        let height = height.get();

        if width > self.descriptors.limits.max_texture_dimension_2d
            || height > self.descriptors.limits.max_texture_dimension_2d
        {
            return Err(BitmapError::TooLarge);
        }

        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };

        let bytes = u64::from(width) * u64::from(height) * 4;
        let reusable = bytes <= crate::MAX_REUSABLE_EMPTY_TEXTURE_BYTES;
        if !reusable {
            self.active_frame.breakdown.tex_empty_oversize =
                self.active_frame.breakdown.tex_empty_oversize.saturating_add(1);
        }
        let queue = Arc::clone(&self.descriptors.deferred_destroys);
        let retire = if reusable {
            crate::RetireTarget::reusable_empty(queue, width, height, bytes)
        } else {
            crate::RetireTarget::destroy_only(queue)
        };

        let (texture, reused, recycled_charge) = match self
            .descriptors
            .deferred_destroys
            .take_reusable_empty(width, height)
        {
            Some(entry) => {
                self.active_frame.breakdown.tex_empty_hit =
                    self.active_frame.breakdown.tex_empty_hit.saturating_add(1);
                // The pooled texture still holds the charge it was retired with;
                // carrying it over keeps the ledger from counting these bytes twice.
                let (texture, charge) = entry.into_parts();
                (texture, true, charge)
            }
            None => {
                self.active_frame.breakdown.tex_empty_miss =
                    self.active_frame.breakdown.tex_empty_miss.saturating_add(1);
                let texture_label = create_debug_label!("Bitmap");
                let texture = self
                    .descriptors
                    .device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: texture_label.as_deref(),
                        size: extent,
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
                        usage: wgpu::TextureUsages::TEXTURE_BINDING
                            | wgpu::TextureUsages::COPY_DST
                            | wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::COPY_SRC,
                    });
                self.active_frame.breakdown.texture_creates = self
                    .active_frame
                    .breakdown
                    .texture_creates
                    .saturating_add(1);
                (texture, false, None)
            }
        };
        let view = texture.create_view(&Default::default());
        if reused {
            // A reused texture may still hold pixels from its previous life.
            // Clear it to transparent black in the current command stream (no
            // extra submit) so the result is pixel-identical to the zeroed
            // memory a freshly created texture would provide.
            let _clear_pass = self.active_frame.command_encoder.begin_render_pass(
                &wgpu::RenderPassDescriptor {
                    label: Some("Clear reused empty texture"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                },
            );
        }
        // A reused texture brings its charge back; a fresh one needs a new charge.
        let charge = recycled_charge.unwrap_or_else(|| {
            Arc::new(crate::live::TextureCharge::new(
                Arc::clone(&self.live),
                crate::live::TextureClass::Empty,
                bytes,
                1,
            ))
        });
        Ok(BitmapHandle(Arc::new(Texture {
            retire: Some(retire.with_charge(charge)),
            _memory_charge: Some(crate::MemoryCharge::new(&self.active_bitmap_bytes, bytes)),
            view,
            texture,
            repeating_linear: Default::default(),
            repeating_nearest: Default::default(),
            clamped_linear: Default::default(),
            clamped_nearest: Default::default(),
            copy_count: Cell::new(0),
        })))
    }

    fn resolve_sync_handle(
        &mut self,
        handle: Box<dyn SyncHandle>,
        with_rgba: RgbaBufRead,
    ) -> Result<(), ruffle_render::error::Error> {
        let handle = Box::<dyn Any>::downcast::<QueueSyncHandle>(handle)
            .map_err(|_| BitmapError::ReadbackFailed("invalid synchronization handle".into()))?;
        handle.capture(with_rgba, &mut self.active_frame)
    }
}

pub async fn request_adapter_and_device(
    backend: wgpu::Backends,
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'static>>,
    power_preference: wgpu::PowerPreference,
) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), Error> {
    let adapter = instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference,
        compatible_surface: surface,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }).await
        .map_err(|_e| {
            let names = get_backend_names(backend);
            if names.is_empty() {
                "Ruffle requires hardware acceleration, but no compatible graphics device was found (no backend provided?)".to_string()
            } else if cfg!(target_vendor = "apple") {
                "Ruffle does not support OpenGL on macOS/iOS.".to_string()
            } else {
                format!("Ruffle requires hardware acceleration, but no compatible graphics device was found supporting {}", format_list(&names, "or"))
            }
        })?;

    let (device, queue) = request_device(&adapter).await?;
    Ok((adapter, device, queue))
}

// We try to request the highest limits we can get away with
async fn request_device(
    adapter: &wgpu::Adapter,
) -> Result<(wgpu::Device, wgpu::Queue), wgpu::RequestDeviceError> {
    // We start off with the lowest limits we actually need - basically GL-ES 3.0
    let mut limits = wgpu::Limits::downlevel_webgl2_defaults();
    // Then we increase parts of it to the maximum supported by the adapter, to take advantage of
    // more powerful hardware or capabilities
    limits = limits.using_resolution(adapter.limits());
    limits = limits.using_alignment(adapter.limits());
    limits.max_uniform_buffer_binding_size = adapter.limits().max_uniform_buffer_binding_size;
    limits.max_inter_stage_shader_variables = adapter.limits().max_inter_stage_shader_variables;
    // This will be a default limit in a future wgpu version (down from 8).
    // It's required for some WebGL devices to be supported.
    limits.max_color_attachments = 4;

    let mut features = Default::default();

    let optional_features = wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
        | wgpu::Features::TEXTURE_COMPRESSION_BC
        | wgpu::Features::FLOAT32_FILTERABLE
        | GpuProfiler::ALL_WGPU_TIMER_FEATURES;

    features |= optional_features & adapter.features();

    adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: None,
            required_features: features,
            required_limits: limits,
            memory_hints: memory_hints_from_env(),
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
        })
        .await
}

/// Device memory hints.
///
/// R5 forced `MemoryHints::Manual` with an 8 MiB suballocated block size by
/// default, which field logs showed to be slower than the driver-tuned default
/// (`render_total` +20%, slow-frame `draw` +52%, 111 ms surface-acquire
/// stalls). Manual sizing is now opt-in through `MOLEHERO_WGPU_BLOCK_MIB`;
/// without it we keep `MemoryHints::MemoryUsage`, the R3/R4 steady state.
fn memory_hints_from_env() -> wgpu::MemoryHints {
    #[cfg(not(target_family = "wasm"))]
    if let Some(mib) = std::env::var("MOLEHERO_WGPU_BLOCK_MIB")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
    {
        let mib = mib.clamp(4, 64);
        return wgpu::MemoryHints::Manual {
            suballocated_device_memory_block_size: ((mib / 2).max(4) * 1024 * 1024)
                ..(mib * 1024 * 1024),
        };
    }
    wgpu::MemoryHints::MemoryUsage
}

/// Determines how we choose our frame buffer
#[derive(Clone)]
pub enum RenderTargetMode {
    // Construct a new frame buffer, clearng it with the provided color.
    // This is used when rendering to the actual display,
    // or when applying a filter. In both cases, we have a fixed background color,
    // and don't need to blend with anything else
    FreshWithColor(wgpu::Color),
    // Construct a new frame buffer, cleared with an existing texture.
    // we will blend with the previous contents of the texture.
    // This is used in `render_offscreen`, as we need to blend with the previous
    // contents of our `BitmapData` texture
    FreshWithTexture(wgpu::Texture),
    // Use the provided texture as our frame buffer, and clear it with the given color.
    ExistingWithColor(wgpu::Texture, wgpu::Color),
    // Preserve the provided texture and draw directly into it.
    ExistingWithTexture(wgpu::Texture),
}

impl RenderTargetMode {
    pub fn color(&self) -> Option<wgpu::Color> {
        match self {
            RenderTargetMode::FreshWithColor(color) => Some(*color),
            RenderTargetMode::FreshWithTexture(_) => None,
            RenderTargetMode::ExistingWithColor(_, color) => Some(*color),
            RenderTargetMode::ExistingWithTexture(_) => None,
        }
    }
}

pub struct ActiveFrame {
    pub staging_belt: wgpu::util::StagingBelt,
    pub command_encoder: wgpu::CommandEncoder,
    draws_since_flush: u32,
    transient_since_flush: u64,
    breakdown: RenderFrameBreakdown,
    submit_cpu_us: Arc<AtomicU64>,
}

impl ActiveFrame {
    const MAX_DRAWS_PER_FLUSH: u32 = 100;
    const MAX_TRANSIENT_BYTES_PER_FLUSH: u64 = 16 * 1024 * 1024;

    pub fn new(descriptors: &Descriptors) -> Self {
        Self::with_submit_counter(descriptors, Arc::new(AtomicU64::new(0)))
    }

    fn with_submit_counter(descriptors: &Descriptors, submit_cpu_us: Arc<AtomicU64>) -> Self {
        Self {
            submit_cpu_us,
            command_encoder: descriptors
                .device
                .create_command_encoder(&Default::default()),
            staging_belt: wgpu::util::StagingBelt::new(descriptors.device.clone(), 65536),
            draws_since_flush: 0,
            transient_since_flush: 0,
            breakdown: RenderFrameBreakdown::default(),
        }
    }

    pub fn submit_for_target<T: RenderTarget>(
        &mut self,
        descriptors: &Descriptors,
        target: &T,
        frame: T::Frame,
    ) -> SubmissionIndex {
        self.draws_since_flush = 0;
        self.transient_since_flush = 0;
        self.staging_belt.finish();
        let draw_encoder = std::mem::replace(
            &mut self.command_encoder,
            descriptors
                .device
                .create_command_encoder(&Default::default()),
        );
        let index = target.submit_timed(
            &descriptors.device,
            &descriptors.queue,
            Some(draw_encoder.finish()),
            frame,
            &self.submit_cpu_us,
        );
        self.staging_belt.recall();
        index
    }

    /// Returns true when commands have been recorded for the current frame but
    /// not submitted yet.
    pub fn has_recorded_commands(&self) -> bool {
        self.draws_since_flush != 0 || self.transient_since_flush != 0
    }

    pub fn submit_direct(&mut self, descriptors: &Descriptors) -> SubmissionIndex {
        self.draws_since_flush = 0;
        self.transient_since_flush = 0;
        self.staging_belt.finish();
        let draw_encoder = std::mem::replace(
            &mut self.command_encoder,
            descriptors.device.create_command_encoder(&Default::default()),
        );
        let index = crate::timed_submit(&descriptors.queue, Some(draw_encoder.finish()), &self.submit_cpu_us);
        self.staging_belt.recall();
        index
    }

    pub fn note_transient_bytes(&mut self, bytes: u64) {
        self.transient_since_flush = self.transient_since_flush.saturating_add(bytes);
        self.breakdown.transient_bytes = self.breakdown.transient_bytes.saturating_add(bytes);
    }

    pub fn maybe_flush(&mut self, descriptors: &Descriptors) {
        self.maybe_flush_with_weight(descriptors, 1);
    }

    pub fn maybe_flush_with_weight(&mut self, descriptors: &Descriptors, weight: u32) {
        // [NA] This is kind of a hack.
        // If we do "too much" during one frame, the submission ends up being way too large and goes OutOfMemory.
        // What it is that we're OOMing on is likely buffers and temporary textures and such from render_offscreen
        // Hard to track that though... so let's just flush it out if we do more than X draws per frame
        self.draws_since_flush = self.draws_since_flush.saturating_add(weight.max(1));

        if self.draws_since_flush > Self::MAX_DRAWS_PER_FLUSH
            || self.transient_since_flush >= Self::MAX_TRANSIENT_BYTES_PER_FLUSH
        {
            self.submit_direct(descriptors);
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
mod offscreen_direct_tests {
    use super::*;
    use ruffle_render::bitmap::{Bitmap, BitmapFormat, PixelSnapping};
    use ruffle_render::commands::{CommandHandler, RenderBlendMode};
    use ruffle_render::matrix::Matrix;
    use ruffle_render::transform::Transform;
    use swf::{BlendMode, Twips};

    const WIDTH: u32 = 32;
    const HEIGHT: u32 = 24;

    fn dx12_backend(size: (u32, u32)) -> WgpuRenderBackend<TextureTarget> {
        WgpuRenderBackend::for_offscreen(size, wgpu::Backends::DX12, wgpu::PowerPreference::HighPerformance)
            .expect("A DX12 device is required for this offline GPU fixture")
    }

    fn rect(x: i32, y: i32, width: f32, height: f32) -> Matrix {
        Matrix::create_box(
            width,
            height,
            Twips::from_pixels_i32(x),
            Twips::from_pixels_i32(y),
        )
    }

    fn color(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }

    fn make_commands(mode: Option<BlendMode>, alpha_mask: bool, stencil: bool) -> CommandList {
        let mut commands = CommandList::new();
        commands.draw_rect(color(240, 40, 20, 180), rect(1, 1, 19.0, 16.0));
        if stencil {
            commands.push_mask();
            commands.draw_rect(color(0, 0, 0, 255), rect(4, 3, 15.0, 13.0));
            commands.activate_mask();
            commands.draw_rect(color(0, 200, 50, 160), rect(0, 0, 25.0, 20.0));
            commands.deactivate_mask();
            commands.draw_rect(color(0, 0, 0, 255), rect(4, 3, 15.0, 13.0));
            commands.pop_mask();
        }
        if alpha_mask {
            let mut content = CommandList::new();
            content.draw_rect(color(10, 50, 230, 180), rect(8, 5, 17.0, 12.0));
            let mut mask = CommandList::new();
            mask.draw_rect(color(255, 255, 255, 120), rect(10, 4, 11.0, 14.0));
            commands.render_alpha_mask(content, mask);
        }
        if let Some(mode) = mode {
            let mut layer = CommandList::new();
            layer.draw_rect(color(40, 70, 220, 150), rect(7, 4, 17.0, 15.0));
            if mode == BlendMode::Layer {
                let mut erase = CommandList::new();
                erase.draw_rect(color(255, 255, 255, 130), rect(11, 8, 5.0, 6.0));
                layer.blend(erase, RenderBlendMode::Builtin(BlendMode::Erase));
                let mut alpha = CommandList::new();
                alpha.draw_rect(color(255, 255, 255, 200), rect(5, 3, 18.0, 14.0));
                layer.blend(alpha, RenderBlendMode::Builtin(BlendMode::Alpha));
            }
            commands.blend(layer, RenderBlendMode::Builtin(mode));
        }
        commands.draw_rect(color(10, 80, 230, 120), rect(18, 12, 9.0, 8.0));
        commands
    }

    fn initial_pixels() -> Vec<u8> {
        (0..WIDTH * HEIGHT)
            .flat_map(|i| {
                let alpha = [0u8, 96, 180, 255][(i as usize) % 4];
                [alpha / 4, alpha / 3, alpha / 2, alpha]
            })
            .collect()
    }

    fn render(
        backend: &mut WgpuRenderBackend<TextureTarget>,
        commands: CommandList,
        force_fresh: bool,
        quality: StageQuality,
    ) -> Vec<u8> {
        let initial = initial_pixels();
        let handle = backend
            .register_bitmap(Bitmap::new(WIDTH, HEIGHT, BitmapFormat::Rgba, initial))
            .unwrap();
        assert_eq!(
            offscreen_fallback(&commands, &handle, &as_texture(&handle).texture),
            None
        );
        backend.force_fresh_offscreen = force_fresh;
        let sync = backend
            .render_offscreen(
                handle,
                commands,
                quality,
                PixelRegion::for_whole_size(WIDTH, HEIGHT),
            )
            .unwrap();
        let mut output = Vec::new();
        backend
            .resolve_sync_handle(
                sync,
                Box::new(|bytes, pitch| {
                    for y in 0..HEIGHT as usize {
                        let start = y * pitch as usize;
                        output.extend_from_slice(&bytes[start..start + WIDTH as usize * 4]);
                    }
                }),
            )
            .unwrap();
        output
    }

    #[test]
    fn ui_offscreen_quality_respects_pixel_and_sample_budgets() {
        assert_eq!(offscreen_quality(StageQuality::High, 1024, 512), StageQuality::High);
        assert_eq!(offscreen_quality(StageQuality::High, 724, 724), StageQuality::High);
        assert_eq!(offscreen_quality(StageQuality::High, 1025, 512), StageQuality::Low);
        assert_eq!(offscreen_quality(StageQuality::High, 3200, 2240).sample_count(), 1);
        assert_eq!(offscreen_quality(StageQuality::Medium, 256, 128), StageQuality::Medium);
        assert_eq!(offscreen_quality(StageQuality::High16x16, 256, 128).sample_count(), 4);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn dx12_offscreen_thin_horizontal_stroke_has_coverage() {
        const W: u32 = 256;
        const H: u32 = 128;
        let mut backend = dx12_backend((W, H));
        let quality = offscreen_quality(StageQuality::High, W, H);
        let surface = Surface::new(&backend.descriptors, quality, W, H, wgpu::TextureFormat::Rgba8Unorm);
        assert_eq!(surface.sample_count(), 4, "DX12 fixture requires 4x MSAA support");
        assert_eq!(offscreen_quality(StageQuality::High, 3200, 2240).sample_count(), 1);
        let target = backend.register_bitmap(Bitmap::new(
            W, H, BitmapFormat::Rgba, vec![0; (W * H * 4) as usize],
        )).unwrap();
        let mut commands = CommandList::new();
        commands.draw_rect(Color::WHITE, Matrix::create_box(
            180.0, 0.5, Twips::from_pixels_i32(24), Twips::from_pixels(10.05),
        ));
        let sync = backend.render_offscreen(
            target, commands, StageQuality::High, PixelRegion::for_whole_size(W, H),
        ).unwrap();
        let mut row = Vec::new();
        backend.resolve_sync_handle(sync, Box::new(|bytes, pitch| {
            let start = 10 * pitch as usize;
            row.extend_from_slice(&bytes[start..start + W as usize * 4]);
        })).unwrap();
        for x in 24..204 {
            assert!(row[x * 4 + 3] > 0, "missing coverage at x={x}");
        }
    }

    #[test]
    #[ignore = "requires a DX12 device"]
    fn gpu_bmpframe_scaled_negative_child_matches_full_surface() {
        let mut backend = dx12_backend((WIDTH, HEIGHT));
        // BmpFrame supplies a 2x matrix and offset; a child starts at negative coordinates.
        let capture = Matrix::create_box(
            2.0, 2.0, Twips::from_pixels_i32(18), Twips::from_pixels_i32(12),
        );
        let mut layer = CommandList::new();
        layer.draw_rect(color(180, 70, 40, 175), capture * rect(-7, -4, 10.0, 7.0));
        let mut commands = CommandList::new();
        commands.draw_rect(color(90, 150, 200, 255), rect(0, 0, WIDTH as f32, HEIGHT as f32));
        commands.blend(layer, RenderBlendMode::Builtin(BlendMode::Multiply));
        for quality in [StageQuality::Low, StageQuality::Medium, StageQuality::High] {
            crate::surface::FORCE_FULL_BLENDS.with(|flag| flag.set(true));
            let full = render(&mut backend, commands.clone(), true, quality);
            crate::surface::FORCE_FULL_BLENDS.with(|flag| flag.set(false));
            let bounded = render(&mut backend, commands.clone(), true, quality);
            let direct = render(&mut backend, commands.clone(), false, quality);
            assert_eq!(bounded, full, "bounded layer differs for {quality:?}");
            assert_eq!(direct, full, "direct draw differs for {quality:?}");
            assert_ne!(full, initial_pixels(), "fixture must draw pixels");
        }
    }

    #[test]
    #[ignore = "requires a DX12 device"]
    fn gpu_local_blends_match_full_surface() {
        let mut backend = dx12_backend((WIDTH, HEIGHT));
        for quality in [StageQuality::Low, StageQuality::Medium, StageQuality::High] {
            for mode in [BlendMode::Normal, BlendMode::Multiply, BlendMode::Layer, BlendMode::Overlay] {
                for (alpha, stencil) in [(false, false), (true, false), (false, true)] {
                    let commands = make_commands(Some(mode), alpha, stencil);
                    crate::surface::FORCE_FULL_BLENDS.with(|flag| flag.set(true));
                    let full = render(&mut backend, commands.clone(), true, quality);
                    crate::surface::FORCE_FULL_BLENDS.with(|flag| flag.set(false));
                    let bounded = render(&mut backend, commands.clone(), true, quality);
                    let direct = render(&mut backend, commands, false, quality);
                    assert_eq!(bounded, full, "bounded: {quality:?} {mode:?}");
                    assert_eq!(direct, full, "direct: {quality:?} {mode:?}");
                }
            }
        }
        let target = backend.register_bitmap(Bitmap::new(WIDTH, HEIGHT, BitmapFormat::Rgba, initial_pixels())).unwrap();
        let other = backend.register_bitmap(Bitmap::new(WIDTH, HEIGHT, BitmapFormat::Rgba, initial_pixels())).unwrap();
        let mut alias = CommandList::new();
        alias.render_bitmap(target.clone(), Transform::default(), false, PixelSnapping::Never, PixelRegion::for_whole_size(WIDTH, HEIGHT));
        let mut nested = CommandList::new();
        nested.blend(alias.clone(), RenderBlendMode::Builtin(BlendMode::Add));
        assert_eq!(offscreen_fallback(&nested, &target, &as_texture(&target).texture), Some("bitmap_alias"));
        assert_eq!(offscreen_fallback(&nested, &other, &as_texture(&other).texture), None);
        let mut mask = CommandList::new();
        mask.render_alpha_mask(CommandList::new(), alias.clone());
        assert_eq!(offscreen_fallback(&mask, &target, &as_texture(&target).texture), Some("bitmap_alias"));
        let mut stage3d = CommandList::new();
        stage3d.commands.push(Command::RenderStage3D { bitmap: target.clone(), transform: Transform::default() });
        assert_eq!(offscreen_fallback(&stage3d, &target, &as_texture(&target).texture), Some("stage3d"));
        for _ in 0..4 {
            let mut layer = CommandList::new();
            layer.draw_rect(color(100, 50, 20, 120), rect(1, 1, 4.0, 4.0));
            alias.blend(layer, RenderBlendMode::Builtin(BlendMode::Add));
        }
        crate::surface::FORCE_STREAMING.with(|flag| flag.set(true));
        let independent = crate::surface::streamable_segments(alias.clone(), &as_texture(&other).texture, 1);
        let aliased = crate::surface::streamable_segments(alias, &as_texture(&target).texture, 1);
        crate::surface::FORCE_STREAMING.with(|flag| flag.set(false));
        assert!(independent.len() > 1);
        assert_eq!(aliased.len(), 1);
    }
}

#[cfg(test)]
mod bitmap_zero_scan_tests {
    use super::bitmap_has_nonzero_bytes;

    fn assert_matches_scalar(data: &[u8], expected: bool) {
        let scalar = data.iter().any(|&byte| byte != 0);
        assert_eq!(scalar, expected);
        assert_eq!(bitmap_has_nonzero_bytes(data), scalar);
    }

    #[test]
    fn every_short_position_bit_and_alignment() {
        let mut storage = vec![0; 257 + 64];
        let mut alignments = [false; 16];
        for offset in 0..32 {
            for len in (0..=65).chain([127, 128, 129, 255, 256, 257]) {
                storage.fill(0);
                if offset > 0 {
                    storage[offset - 1] = 255;
                }
                storage[offset + len] = 255;
                alignments[storage[offset..].as_ptr() as usize % 16] = true;
                assert_matches_scalar(&storage[offset..offset + len], false);

                for pos in 0..len {
                    for value in [1, 2, 4, 8, 16, 32, 64, 128, 255] {
                        storage[offset + pos] = value;
                        assert_matches_scalar(&storage[offset..offset + len], true);
                    }
                    storage[offset + pos] = 0;
                }
            }
        }
        assert!(alignments.into_iter().all(|tested| tested));
    }

    #[test]
    fn every_nonzero_byte_value_near_chunk_boundaries() {
        for offset in [0, 1, 15, 31] {
            for len in [1, 15, 16, 17, 31, 32, 33, 63, 64, 65] {
                let mut storage = vec![0; offset + len + 1];
                storage[offset + len] = 255;
                for pos in 0..len {
                    for value in 1..=255 {
                        storage[offset + pos] = value;
                        assert_matches_scalar(&storage[offset..offset + len], true);
                    }
                    storage[offset + pos] = 0;
                }
            }
        }
    }

    #[test]
    fn long_buffers_and_mixed_bytes() {
        for len in [511, 512, 513, 4095, 4096, 4097, 4 * 1024 * 1024] {
            let mut storage = vec![0; len + 64];
            for offset in [0, 1, 7, 15, 31] {
                assert_matches_scalar(&storage[offset..offset + len], false);
                for pos in [0, 15, 16, len / 2, len - 1] {
                    storage[offset + pos] = 0x80;
                    assert_matches_scalar(&storage[offset..offset + len], true);
                    storage[offset + pos] = 0;
                }
            }
        }

        let mut state = 0xd1b54a32d192ed03_u64;
        for _ in 0..2_000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let len = state as usize % 1025;
            let offset = (state >> 20) as usize % 32;
            let mut storage = vec![0; offset + len + 32];
            for _ in 0..(state >> 32) % 9 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                if len != 0 {
                    storage[offset + state as usize % len] = (state >> 40) as u8;
                }
            }
            let data = &storage[offset..offset + len];
            assert_eq!(
                bitmap_has_nonzero_bytes(data),
                data.iter().any(|&byte| byte != 0)
            );
        }
    }
}
