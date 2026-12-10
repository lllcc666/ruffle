// Remove this when we decide on how to handle multithreaded rendering (especially on wasm)
#![allow(clippy::arc_with_non_send_sync)]

use crate::backend::ActiveFrame;
use crate::bitmaps::BitmapSamplers;
use crate::buffer_pool::{BufferPool, PoolEntry};
use crate::live::TextureCharge;
use crate::mesh::BitmapBinds;
use crate::pipelines::Pipelines;
use crate::target::{RenderTarget, SwapChainTarget};
use crate::utils::{BufferDimensions, capture_image, format_list, get_backend_names};
use bytemuck::{Pod, Zeroable};
use descriptors::Descriptors;
use ruffle_render::backend::RawTexture;
use ruffle_render::bitmap::{BitmapHandle, BitmapHandleImpl, PixelRegion, SyncHandle};
use ruffle_render::shape_utils::GradientType;
use ruffle_render::tessellator::{Gradient as TessGradient, Vertex as TessVertex};
use std::any::Any;
use std::cell::{Cell, OnceCell};
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use swf::GradientSpread;
pub use wgpu;
pub use wgpu_profiler;

type Error = Box<dyn std::error::Error>;

/// How many submitted frames must elapse before a retired GPU resource may be
/// destroyed. Three frames keep every command buffer that could still reference
/// the resource out of flight before the underlying DX12 allocation is released.
pub(crate) const DEFERRED_DESTROY_FRAMES: u64 = 3;

#[derive(Debug)]
struct RetiredResource<T> {
    frame: u64,
    resource: T,
    /// Set when the resource may be reused as an empty texture of this size.
    reusable: Option<(u32, u32, u64)>,
}

#[derive(Debug)]
struct ReusableEntry<T> {
    resource: T,
    width: u32,
    height: u32,
    bytes: u64,
    pooled_at: u64,
}

/// Largest single empty texture allowed to enter the reuse pool (4 MiB).
pub(crate) const MAX_REUSABLE_EMPTY_TEXTURE_BYTES: u64 = 4 * 1024 * 1024;
/// Total bytes of idle empty textures kept for reuse.
const MAX_REUSABLE_EMPTY_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum number of idle empty textures kept for reuse.
const MAX_REUSABLE_EMPTY_TEXTURES: usize = 64;
/// Idle empty textures older than this are destroyed instead of reused.
const MAX_REUSABLE_EMPTY_IDLE_FRAMES: u64 = 90;

/// How a `Texture` should be retired when its last handle is dropped.
#[derive(Debug)]
pub struct RetireTarget {
    queue: Arc<DeferredDestroyQueue>,
    reusable_empty: Option<(u32, u32, u64)>,
    /// Live-accounting charge; subtracting happens when the `Texture` wrapper is
    /// dropped, which is exactly when its logical owner released the resource.
    charge: Option<Arc<TextureCharge>>,
}

impl RetireTarget {
    /// Destroy the GPU texture after the safety delay; never reuse it.
    pub fn destroy_only(queue: Arc<DeferredDestroyQueue>) -> Self {
        Self {
            queue,
            reusable_empty: None,
            charge: None,
        }
    }

    /// Attach the live ledger to an already-built target.
    pub fn with_charge(mut self, charge: Arc<TextureCharge>) -> Self {
        self.charge = Some(charge);
        self
    }

    /// Destroy after the safety delay and charge the texture to the live ledger.
    pub fn tracked_destroy_only(
        queue: Arc<DeferredDestroyQueue>,
        charge: Arc<TextureCharge>,
    ) -> Self {
        Self {
            queue,
            reusable_empty: None,
            charge: Some(charge),
        }
    }

    /// Offer the GPU texture to the bounded empty-texture reuse pool after the
    /// safety delay; the pool falls back to destruction when it is full.
    pub fn reusable_empty(
        queue: Arc<DeferredDestroyQueue>,
        width: u32,
        height: u32,
        bytes: u64,
    ) -> Self {
        Self {
            queue,
            reusable_empty: Some((width, height, bytes)),
            charge: None,
        }
    }
}

/// A `wgpu::Texture` waiting in the deferred destroy queue together with the
/// ledger charge it holds. `.destroy()` runs only after the safety delay, and
/// the charge is released at that same moment, so the live ledger reports
/// textures that are still committed instead of textures that are merely
/// unreachable. This mirrors `TrackedDeferredBuffer` for buffers.
#[derive(Debug)]
pub struct TrackedDeferredTexture {
    texture: wgpu::Texture,
    charge: Option<Arc<TextureCharge>>,
    bytes: u64,
}

impl TrackedDeferredTexture {
    pub fn new(texture: wgpu::Texture, charge: Option<Arc<TextureCharge>>) -> Self {
        let bytes = charge.as_ref().map_or_else(
            || texture_logical_bytes(&texture),
            |charge| charge.logical_bytes(),
        );
        Self { texture, charge, bytes }
    }

    /// Splits the entry back into the GPU handle and its charge, so a pooled
    /// empty texture can be reused without charging the same bytes twice.
    pub fn into_parts(self) -> (wgpu::Texture, Option<Arc<TextureCharge>>) {
        (self.texture, self.charge)
    }

    /// Size of the underlying allocation, in logical bytes.
    pub fn size(&self) -> u64 {
        self.bytes
    }

    /// Releases the GPU allocation and, right after it, the ledger charge.
    pub fn destroy(self) {
        self.texture.destroy();
    }
}

impl Deref for TrackedDeferredTexture {
    type Target = wgpu::Texture;

    fn deref(&self) -> &wgpu::Texture {
        &self.texture
    }
}

/// Tracks GPU resources that were dropped by their logical owner but that may
/// still be referenced by commands that have not finished executing. The render
/// backend advances this queue once per submitted frame and destroys resources
/// only after they have been retired for at least `DEFERRED_DESTROY_FRAMES`.
///
/// Empty textures created by `create_empty_texture` may additionally be kept in
/// a small bounded pool so repeated blank bitmaps do not need fresh GPU
/// allocations. Pooled textures are cleared to transparent black before reuse.
#[derive(Debug)]
pub struct DeferredDestroyQueue<T = TrackedDeferredTexture> {
    frame: AtomicU64,
    background_mode: AtomicBool,
    retired: Mutex<Vec<RetiredResource<T>>>,
    reusable: Mutex<Vec<ReusableEntry<T>>>,
}

impl<T> Default for DeferredDestroyQueue<T> {
    fn default() -> Self {
        Self {
            frame: AtomicU64::new(0),
            background_mode: AtomicBool::new(false),
            retired: Mutex::new(Vec::new()),
            reusable: Mutex::new(Vec::new()),
        }
    }
}

impl<T> DeferredDestroyQueue<T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Current frame index.
    pub fn frame(&self) -> u64 {
        self.frame.load(Ordering::Relaxed)
    }

    /// Advances the frame index; called once per submitted frame.
    pub fn advance_frame(&self) -> u64 {
        self.frame.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Background bounds: the reusable-empty pool retains nothing and
    /// `promote_reusable` evicts every pooled entry (after the usual
    /// safety delay) for the caller to destroy non-blockingly.
    pub fn set_background_mode(&self, enabled: bool) {
        self.background_mode.store(enabled, Ordering::Relaxed);
    }

    pub fn background_mode(&self) -> bool {
        self.background_mode.load(Ordering::Relaxed)
    }

    /// Queues a resource for destruction after the safety delay.
    pub fn retire(&self, resource: T) {
        let frame = self.frame();
        self.retired
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(RetiredResource {
                frame,
                resource,
                reusable: None,
            });
    }

    /// Queues a resource for the empty-texture reuse pool after the safety delay.
    pub fn retire_reusable(&self, resource: T, width: u32, height: u32, bytes: u64) {
        let frame = self.frame();
        self.retired
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(RetiredResource {
                frame,
                resource,
                reusable: Some((width, height, bytes)),
            });
    }

    /// Removes and returns destroy-only resources retired at least
    /// `min_age_frames` frames ago. Reusable entries are left for promotion.
    pub fn take_ready(&self, min_age_frames: u64) -> Vec<T> {
        let now = self.frame();
        let mut guard = self
            .retired
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut pending = std::mem::take(&mut *guard);
        let mut ready = Vec::new();
        let mut keep = Vec::with_capacity(pending.len());
        for entry in pending.drain(..) {
            if entry.reusable.is_some() {
                keep.push(entry);
            } else if now.saturating_sub(entry.frame) >= min_age_frames {
                ready.push(entry.resource);
            } else {
                keep.push(entry);
            }
        }
        *guard = keep;
        ready
    }

    /// Promotes reusable entries that have been retired for at least
    /// `min_age_frames` frames into the bounded reuse pool. Returns textures
    /// evicted from the pool (idle too long, or over the count/byte budget) which
    /// the caller must destroy.
    pub fn promote_reusable(&self, min_age_frames: u64) -> Vec<T> {
        let now = self.frame();
        let mut promoted = Vec::new();
        {
            let mut guard = self
                .retired
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut pending = std::mem::take(&mut *guard);
            let mut keep = Vec::with_capacity(pending.len());
            for entry in pending.drain(..) {
                if let Some((width, height, bytes)) = entry.reusable {
                    if now.saturating_sub(entry.frame) >= min_age_frames {
                        promoted.push(ReusableEntry {
                            resource: entry.resource,
                            width,
                            height,
                            bytes,
                            pooled_at: now,
                        });
                    } else {
                        keep.push(entry);
                    }
                } else {
                    keep.push(entry);
                }
            }
            *guard = keep;
        }

        let mut evicted = Vec::new();
        let mut pool = self
            .reusable
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        pool.extend(promoted);

        let mut index = 0;
        while index < pool.len() {
            if now.saturating_sub(pool[index].pooled_at) >= MAX_REUSABLE_EMPTY_IDLE_FRAMES {
                evicted.push(pool.swap_remove(index).resource);
            } else {
                index += 1;
            }
        }

        let background = self.background_mode.load(Ordering::Relaxed);
        let max_textures = if background { 0 } else { MAX_REUSABLE_EMPTY_TEXTURES };
        let max_bytes = if background { 0 } else { MAX_REUSABLE_EMPTY_BYTES };
        while pool.len() > max_textures || reusable_bytes(&pool) > max_bytes {
            let Some(oldest) = pool
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.pooled_at)
                .map(|(index, _)| index)
            else {
                break;
            };
            evicted.push(pool.remove(oldest).resource);
        }
        evicted
    }

    /// Takes a pooled empty texture matching `(width, height)` exactly.
    pub fn take_reusable_empty(&self, width: u32, height: u32) -> Option<T> {
        if self.background_mode.load(Ordering::Relaxed) {
            return None;
        }
        let mut pool = self
            .reusable
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let index = pool
            .iter()
            .position(|entry| entry.width == width && entry.height == height)?;
        Some(pool.remove(index).resource)
    }

    #[cfg(test)]
    pub fn retired_len(&self) -> usize {
        self.retired
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    #[cfg(test)]
    pub fn reusable_len(&self) -> usize {
        self.reusable
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    pub fn reusable_bytes(&self) -> u64 {
        reusable_bytes(
            &self
                .reusable
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }
}

/// What a queued resource can report about the GPU bytes it still holds.
///
/// Used by the `GPU live:` snapshot to expose the deferred queues, which are
/// otherwise invisible to the lock-free live counters.
pub trait DeferredBytes {
    fn deferred_bytes(&self) -> u64;
}

impl<T: DeferredBytes> DeferredDestroyQueue<T> {
    /// `(count, bytes)` of resources retired but not yet destroyed.
    pub fn pending_snapshot(&self) -> (u64, u64) {
        let guard = self
            .retired
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let count = guard.len() as u64;
        let bytes = guard
            .iter()
            .map(|entry| entry.resource.deferred_bytes())
            .sum();
        (count, bytes)
    }

    /// `(count, bytes)` of resources pooled for reuse.
    pub fn reusable_snapshot(&self) -> (u64, u64) {
        let guard = self
            .reusable
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let count = guard.len() as u64;
        let bytes = guard
            .iter()
            .map(|entry| entry.resource.deferred_bytes())
            .sum();
        (count, bytes)
    }

    /// Number of resources pooled for reuse.
    pub fn reusable_count(&self) -> u64 {
        self.reusable_snapshot().0
    }

    /// `(count, bytes)` of everything the queue still holds.
    pub fn deferred_snapshot(&self) -> (u64, u64) {
        let (pending_count, pending_bytes) = self.pending_snapshot();
        let (reusable_count, reusable_bytes) = self.reusable_snapshot();
        (pending_count + reusable_count, pending_bytes + reusable_bytes)
    }
}

/// Logical bytes of an already-created texture, used when a resource reaches
/// the deferred queue without a ledger charge attached.
fn texture_logical_bytes(texture: &wgpu::Texture) -> u64 {
    let format = texture.format();
    let block_bytes = u64::from(format.block_copy_size(None).unwrap_or(4));
    let (block_width, block_height) = format.block_dimensions();
    u64::from(texture.width())
        .div_ceil(u64::from(block_width))
        .saturating_mul(u64::from(texture.height()).div_ceil(u64::from(block_height)))
        .saturating_mul(u64::from(texture.depth_or_array_layers()))
        .saturating_mul(block_bytes)
}

fn reusable_bytes<T>(pool: &[ReusableEntry<T>]) -> u64 {
    pool.iter().map(|entry| entry.bytes).sum()
}

#[derive(Debug)]
struct MemoryCharge {
    bytes: u64,
    counter: Arc<AtomicU64>,
}

impl MemoryCharge {
    fn new(counter: &Arc<AtomicU64>, bytes: u64) -> Self {
        counter.fetch_add(bytes, Ordering::Relaxed);
        Self { bytes, counter: Arc::clone(counter) }
    }
}

impl Drop for MemoryCharge {
    fn drop(&mut self) {
        self.counter.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

fn timed_submit<I: IntoIterator<Item = wgpu::CommandBuffer>>(
    queue: &wgpu::Queue,
    command_buffers: I,
    counter: &AtomicU64,
) -> wgpu::SubmissionIndex {
    #[cfg(not(target_family = "wasm"))]
    let start = std::time::Instant::now();
    #[cfg(target_family = "wasm")]
    let start = web_sys::window().and_then(|window| window.performance()).map(|p| p.now());
    let index = queue.submit(command_buffers);
    #[cfg(not(target_family = "wasm"))]
    let elapsed = start.elapsed().as_micros().min(u64::MAX as u128) as u64;
    #[cfg(target_family = "wasm")]
    let elapsed = start.and_then(|start| web_sys::window().and_then(|w| w.performance()).map(|p| ((p.now() - start) * 1000.0).max(0.0) as u64)).unwrap_or(0);
    counter.fetch_add(elapsed, Ordering::Relaxed);
    index
}

fn take_submit_cpu_us(counter: &AtomicU64) -> u64 {
    counter.swap(0, Ordering::Relaxed)
}

#[macro_use]
pub mod utils;

pub mod live;

mod bitmaps;
mod context3d;
mod globals;
mod pipelines;
mod pixel_bender;
pub mod target;

pub mod backend;
mod blend;
mod buffer_builder;
mod buffer_pool;
#[cfg(feature = "clap")]
pub mod clap;
pub mod descriptors;
mod filters;
mod layouts;
mod mesh;
mod shaders;
mod surface;

impl BitmapHandleImpl for Texture {}

pub fn as_texture(handle: &BitmapHandle) -> &Texture {
    <dyn Any>::downcast_ref(&*handle.0).unwrap()
}

pub fn raw_texture_as_texture(handle: &dyn RawTexture) -> &wgpu::Texture {
    <dyn Any>::downcast_ref(handle).unwrap()
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct Transforms {
    world_matrix: [[f32; 4]; 4],
    mult_color: [f32; 4],
    add_color: [f32; 4],
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct PosVertex {
    position: [f32; 2],
}

impl From<TessVertex> for PosVertex {
    fn from(vertex: TessVertex) -> Self {
        Self {
            position: [vertex.x, vertex.y],
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct PosUvVertex {
    position: [f32; 2],
    uv: [f32; 3],
}

impl PosUvVertex {
    pub fn new(x: f32, y: f32, u: f32, v: f32, t: f32) -> Self {
        let position = [x, y];
        let uv = [u, v, t];
        Self { position, uv }
    }

    pub fn from_tessellator(vertex: TessVertex, texture_matrix: &[[f32; 3]; 3]) -> Self {
        let position = [vertex.x, vertex.y];
        let uv = Self::transform_uv(texture_matrix, vertex.x, vertex.y);
        Self { position, uv }
    }

    fn transform_uv(matrix: &[[f32; 3]; 3], x: f32, y: f32) -> [f32; 3] {
        [
            matrix[0][0] * x + matrix[1][0] * y + matrix[2][0],
            matrix[0][1] * x + matrix[1][1] * y + matrix[2][1],
            1.0,
        ]
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct PosColorVertex {
    position: [f32; 2],
    color: [f32; 4],
}

impl From<TessVertex> for PosColorVertex {
    fn from(vertex: TessVertex) -> Self {
        Self {
            position: [vertex.x, vertex.y],
            color: [
                f32::from(vertex.color.r) / 255.0,
                f32::from(vertex.color.g) / 255.0,
                f32::from(vertex.color.b) / 255.0,
                f32::from(vertex.color.a) / 255.0,
            ],
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct GradientUniforms {
    focal_point: f32,
    interpolation: i32,
    shape: i32,
    repeat: i32,
}

impl From<TessGradient> for GradientUniforms {
    fn from(gradient: TessGradient) -> Self {
        Self {
            focal_point: gradient.focal_point.to_f32().clamp(-0.98, 0.98),
            interpolation: (gradient.interpolation == swf::GradientInterpolation::LinearRgb) as i32,
            shape: match gradient.gradient_type {
                GradientType::Linear => 1,
                GradientType::Radial => 2,
                GradientType::Focal => 3,
            },
            repeat: match gradient.repeat_mode {
                GradientSpread::Pad => 1,
                GradientSpread::Reflect => 2,
                GradientSpread::Repeat => 3,
            },
        }
    }
}

#[derive(Debug)]
pub enum QueueSyncHandle {
    AlreadyCopied {
        index: Option<wgpu::SubmissionIndex>,
        buffer: PoolEntry<wgpu::Buffer, BufferDimensions>,
        copy_dimensions: BufferDimensions,
        descriptors: Arc<Descriptors>,
    },
    NotCopied {
        handle: BitmapHandle,
        copy_area: PixelRegion,
        descriptors: Arc<Descriptors>,
        pool: Arc<BufferPool<wgpu::Buffer, BufferDimensions>>,
    },
}

impl SyncHandle for QueueSyncHandle {}

impl QueueSyncHandle {
    pub fn capture<R, F: FnOnce(&[u8], u32) -> R>(
        self,
        with_rgba: F,
        frame: &mut ActiveFrame,
    ) -> Result<R, ruffle_render::error::Error> {
        match self {
            QueueSyncHandle::AlreadyCopied {
                index,
                buffer,
                copy_dimensions,
                descriptors,
            } => {
                let result = capture_image(
                    &descriptors.device, &buffer, &copy_dimensions, index, with_rgba,
                );
                if result.is_err() { buffer.discard(); }
                result
            },
            QueueSyncHandle::NotCopied {
                handle,
                copy_area,
                descriptors,
                pool,
            } => {
                let texture = as_texture(&handle);

                let buffer_dimensions = BufferDimensions::new(
                    copy_area.width() as usize,
                    copy_area.height() as usize,
                    texture.texture.format(),
                );

                let buffer = pool.take(&descriptors, buffer_dimensions.clone());
                frame.command_encoder.copy_texture_to_buffer(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: copy_area.x_min,
                            y: copy_area.y_min,
                            z: 0,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(buffer_dimensions.padded_bytes_per_row),
                            rows_per_image: None,
                        },
                    },
                    wgpu::Extent3d {
                        width: copy_area.width(),
                        height: copy_area.height(),
                        depth_or_array_layers: 1,
                    },
                );
                let index = frame.submit_direct(&descriptors);

                let image = capture_image(
                    &descriptors.device,
                    &buffer,
                    &buffer_dimensions,
                    Some(index),
                    with_rgba,
                );

                // After we've read pixels from a texture enough times, we'll store this buffer so that
                // future reads will be faster (it'll copy as part of the draw process instead)
                if image.is_ok() {
                    texture.copy_count.set(texture.copy_count.get().saturating_add(1));
                } else {
                    buffer.discard();
                }

                image
            }
        }
    }
}

/// A `wgpu::Buffer` waiting in the deferred destroy queue together with the
/// ledger charge it holds. `.destroy()` runs only after the safety delay; the
/// charge is released at that same moment, so the live ledger reports resources
/// that are still committed instead of resources that are merely unreachable.
#[derive(Debug)]
pub struct TrackedDeferredBuffer {
    buffer: wgpu::Buffer,
    _charge: Option<Arc<crate::live::BufferCharge>>,
}

impl TrackedDeferredBuffer {
    /// Releases the DX12 allocation and, right after it, the ledger charge.
    pub fn destroy(self) {
        self.buffer.destroy();
    }

    /// Size of the underlying allocation, in bytes.
    pub fn size(&self) -> u64 {
        self.buffer.size()
    }
}

impl DeferredBytes for TrackedDeferredBuffer {
    fn deferred_bytes(&self) -> u64 {
        self.buffer.size()
    }
}

impl DeferredBytes for TrackedDeferredTexture {
    fn deferred_bytes(&self) -> u64 {
        self.bytes
    }
}

/// A mesh-owned GPU buffer that destroys itself once the GPU is done with it.
///
/// Mesh buffers are never shared: the tessellator builds them, the mesh owns
/// them, and the draws only carry `Range<BufferAddress>` offsets. Dropping the
/// mesh therefore means the last reference is gone, and since the handle cannot
/// be moved out of `self` in `Drop`, the value lives in an `Option` instead.
#[derive(Debug)]
pub struct TrackedBuffer {
    buffer: Option<wgpu::Buffer>,
    charge: Option<Arc<crate::live::BufferCharge>>,
    queue: Option<Arc<DeferredDestroyQueue<TrackedDeferredBuffer>>>,
}

impl TrackedBuffer {
    pub fn new(
        buffer: wgpu::Buffer,
        charge: Option<Arc<crate::live::BufferCharge>>,
        queue: Option<Arc<DeferredDestroyQueue<TrackedDeferredBuffer>>>,
    ) -> Self {
        Self {
            buffer: Some(buffer),
            charge,
            queue,
        }
    }

    /// Size of the underlying allocation, in bytes.
    pub fn size(&self) -> u64 {
        self.buffer.as_ref().map_or(0, wgpu::Buffer::size)
    }
}

impl Deref for TrackedBuffer {
    type Target = wgpu::Buffer;

    fn deref(&self) -> &wgpu::Buffer {
        self.buffer
            .as_ref()
            .expect("tracked buffer is only empty while being destroyed")
    }
}

impl Drop for TrackedBuffer {
    fn drop(&mut self) {
        let Some(buffer) = self.buffer.take() else {
            return;
        };
        match &self.queue {
            Some(queue) => queue.retire(TrackedDeferredBuffer {
                buffer,
                _charge: self.charge.take(),
            }),
            // No queue available (device lost, early shutdown): wgpu still frees
            // the allocation through its own drop path.
            None => drop(buffer),
        }
    }
}

#[derive(Debug)]
pub struct Texture {
    pub(crate) texture: wgpu::Texture,
    view: wgpu::TextureView,
    repeating_linear: OnceCell<BitmapBinds>,
    repeating_nearest: OnceCell<BitmapBinds>,
    clamped_linear: OnceCell<BitmapBinds>,
    clamped_nearest: OnceCell<BitmapBinds>,
    copy_count: Cell<u8>,
    _memory_charge: Option<MemoryCharge>,
    retire: Option<RetireTarget>,
}

impl Drop for Texture {
    fn drop(&mut self) {
        // Hand the GPU resource *and its ledger charge* to the deferred
        // destruction queue instead of letting wgpu recycle it immediately:
        // DX12 keeps committed heaps alive until the allocation is explicitly
        // destroyed after the GPU is done, so the charge must stay counted for
        // exactly as long. Releasing it here would under-report the committed
        // footprint for the whole safety delay.
        let Some(target) = self.retire.take() else {
            return;
        };
        let RetireTarget {
            queue,
            reusable_empty,
            charge,
        } = target;
        let tracked = TrackedDeferredTexture::new(self.texture.clone(), charge);
        match reusable_empty {
            Some((width, height, bytes)) => {
                queue.retire_reusable(tracked, width, height, bytes);
            }
            None => queue.retire(tracked),
        }
    }
}

#[cfg(test)]
mod accounting_tests {
    use super::*;

    #[test]
    fn deferred_destroy_waits_for_full_delay() {
        let queue: DeferredDestroyQueue<u32> = DeferredDestroyQueue::new();
        queue.retire(7);
        assert_eq!(queue.retired_len(), 1);
        // Same frame: nothing is ready.
        assert!(queue.take_ready(DEFERRED_DESTROY_FRAMES).is_empty());
        queue.advance_frame();
        assert!(queue.take_ready(DEFERRED_DESTROY_FRAMES).is_empty());
        queue.advance_frame();
        // Only two frames have elapsed since retirement: still unsafe to destroy.
        assert!(queue.take_ready(DEFERRED_DESTROY_FRAMES).is_empty());
        assert_eq!(queue.retired_len(), 1);
        queue.advance_frame();
        // Three frames elapsed: now the resource is handed back for destruction.
        assert_eq!(queue.take_ready(DEFERRED_DESTROY_FRAMES), vec![7]);
        assert_eq!(queue.retired_len(), 0);
        assert!(queue.take_ready(DEFERRED_DESTROY_FRAMES).is_empty());
    }

    #[test]
    fn deferred_destroy_keeps_recent_entries() {
        let queue: DeferredDestroyQueue<u32> = DeferredDestroyQueue::new();
        queue.retire(1); // frame 0
        queue.advance_frame(); // frame 1
        queue.retire(2); // frame 1
        queue.advance_frame(); // frame 2
        queue.advance_frame(); // frame 3
        // Entry 1 is three frames old (ready), entry 2 is only two frames old.
        assert_eq!(queue.take_ready(DEFERRED_DESTROY_FRAMES), vec![1]);
        assert_eq!(queue.retired_len(), 1);
        queue.advance_frame(); // frame 4
        assert_eq!(queue.take_ready(DEFERRED_DESTROY_FRAMES), vec![2]);
    }

    #[test]
    fn background_mode_retains_no_reusable_and_evicts_existing_after_delay() {
        let queue: DeferredDestroyQueue<u32> = DeferredDestroyQueue::new();
        queue.retire_reusable(3, 16, 16, 1024);
        queue.advance_frame();
        queue.advance_frame();
        queue.advance_frame();
        assert!(queue.promote_reusable(DEFERRED_DESTROY_FRAMES).is_empty());
        assert_eq!(queue.reusable_len(), 1);
        // Background: nothing is handed out and the next promotion
        // evicts the pooled entry for non-blocking destruction.
        queue.set_background_mode(true);
        assert!(queue.background_mode());
        assert_eq!(queue.take_reusable_empty(16, 16), None);
        assert_eq!(queue.promote_reusable(DEFERRED_DESTROY_FRAMES), vec![3]);
        assert_eq!(queue.reusable_len(), 0);
        // New retirements still wait out the safety delay, then evict.
        queue.retire_reusable(4, 8, 8, 256);
        queue.advance_frame();
        queue.advance_frame();
        assert!(queue.promote_reusable(DEFERRED_DESTROY_FRAMES).is_empty());
        queue.advance_frame();
        assert_eq!(queue.promote_reusable(DEFERRED_DESTROY_FRAMES), vec![4]);
        assert_eq!(queue.reusable_len(), 0);
        // Foreground restores retention and reuse.
        queue.set_background_mode(false);
        assert!(!queue.background_mode());
        queue.retire_reusable(5, 8, 8, 256);
        queue.advance_frame();
        queue.advance_frame();
        queue.advance_frame();
        assert!(queue.promote_reusable(DEFERRED_DESTROY_FRAMES).is_empty());
        assert_eq!(queue.reusable_len(), 1);
        assert_eq!(queue.take_reusable_empty(8, 8), Some(5));
    }
    #[test]
    fn reusable_empty_waits_three_frames_and_matches_size() {
        let queue: DeferredDestroyQueue<u32> = DeferredDestroyQueue::new();
        queue.retire_reusable(7, 16, 16, 1024);
        assert!(queue.take_reusable_empty(16, 16).is_none());
        queue.advance_frame();
        assert!(queue.take_reusable_empty(16, 16).is_none());
        queue.advance_frame();
        assert!(queue.take_reusable_empty(16, 16).is_none());
        queue.advance_frame();
        // Still retired: promotion only happens when the frame advances.
        assert!(queue.take_reusable_empty(16, 16).is_none());
        assert!(queue.promote_reusable(DEFERRED_DESTROY_FRAMES).is_empty());
        assert_eq!(queue.reusable_len(), 1);
        assert!(queue.take_reusable_empty(17, 16).is_none());
        assert_eq!(queue.take_reusable_empty(16, 16), Some(7));
        assert_eq!(queue.reusable_len(), 0);
        assert!(queue.take_reusable_empty(16, 16).is_none());
    }

    #[test]
    fn reusable_pool_enforces_byte_budget() {
        let queue: DeferredDestroyQueue<u32> = DeferredDestroyQueue::new();
        for i in 0..5 {
            queue.retire_reusable(i, 10 + i, 10, 4 * 1024 * 1024);
        }
        queue.advance_frame();
        queue.advance_frame();
        queue.advance_frame();
        let evicted = queue.promote_reusable(DEFERRED_DESTROY_FRAMES);
        assert_eq!(evicted, vec![0]);
        assert_eq!(queue.reusable_len(), 4);
        assert_eq!(queue.reusable_bytes(), MAX_REUSABLE_EMPTY_BYTES);
    }

    #[test]
    fn reusable_pool_caps_cover_stage_sized_textures() {
        assert_eq!(MAX_REUSABLE_EMPTY_TEXTURE_BYTES, 4 * 1024 * 1024);
        assert_eq!(MAX_REUSABLE_EMPTY_BYTES, 16 * 1024 * 1024);
        // A 1024x1024 RGBA surface (exactly 4 MiB) stays eligible.
        assert!(1024u64 * 1024 * 4 <= MAX_REUSABLE_EMPTY_TEXTURE_BYTES);
        // 1920x1080 RGBA (7.9 MiB) and 990x560@2x (8.5 MiB) exceed the cap.
        assert!(1920u64 * 1080 * 4 > MAX_REUSABLE_EMPTY_TEXTURE_BYTES);
        assert!(1980u64 * 1120 * 4 > MAX_REUSABLE_EMPTY_TEXTURE_BYTES);
    }

    #[test]
    fn reusable_pool_enforces_count_budget() {
        let queue: DeferredDestroyQueue<u32> = DeferredDestroyQueue::new();
        for i in 0..70 {
            queue.retire_reusable(i, 8, 8, 4);
        }
        queue.advance_frame();
        queue.advance_frame();
        queue.advance_frame();
        let evicted = queue.promote_reusable(DEFERRED_DESTROY_FRAMES);
        assert_eq!(evicted.len(), 6);
        assert_eq!(queue.reusable_len(), MAX_REUSABLE_EMPTY_TEXTURES);
    }

    #[test]
    fn reusable_pool_expires_idle_entries() {
        let queue: DeferredDestroyQueue<u32> = DeferredDestroyQueue::new();
        queue.retire_reusable(9, 8, 8, 64);
        queue.advance_frame();
        queue.advance_frame();
        queue.advance_frame();
        assert!(queue.promote_reusable(DEFERRED_DESTROY_FRAMES).is_empty());
        assert_eq!(queue.reusable_len(), 1);
        for _ in 0..MAX_REUSABLE_EMPTY_IDLE_FRAMES {
            queue.advance_frame();
        }
        assert_eq!(queue.promote_reusable(DEFERRED_DESTROY_FRAMES), vec![9]);
        assert_eq!(queue.reusable_len(), 0);
    }

    #[test]
    fn destroy_only_entries_never_reuse() {
        let queue: DeferredDestroyQueue<u32> = DeferredDestroyQueue::new();
        queue.retire(5);
        queue.advance_frame();
        queue.advance_frame();
        queue.advance_frame();
        assert!(queue.promote_reusable(DEFERRED_DESTROY_FRAMES).is_empty());
        assert_eq!(queue.take_reusable_empty(1, 1), None);
        assert_eq!(queue.take_ready(DEFERRED_DESTROY_FRAMES), vec![5]);
    }

    #[test]
    fn charge_tracks_shared_wrapper_lifetime() {
        let counter = Arc::new(AtomicU64::new(0));
        let charge = Arc::new(MemoryCharge::new(&counter, 128));
        let second = Arc::clone(&charge);
        assert_eq!(counter.load(Ordering::Relaxed), 128);
        drop(charge);
        assert_eq!(counter.load(Ordering::Relaxed), 128);
        drop(second);
        assert_eq!(counter.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn submit_counter_is_taken_once() {
        let counter = AtomicU64::new(37);
        assert_eq!(take_submit_cpu_us(&counter), 37);
        assert_eq!(take_submit_cpu_us(&counter), 0);
    }

    /// Stand-in for a GPU texture: the queue only needs the byte size and the
    /// ledger charge, so the real `wgpu::Texture` (which needs a device) is not
    /// required to test the accounting contract.
    #[derive(Debug)]
    struct QueuedTexture {
        bytes: u64,
        _charge: Option<Arc<TextureCharge>>,
    }

    impl DeferredBytes for QueuedTexture {
        fn deferred_bytes(&self) -> u64 {
            self.bytes
        }
    }

    /// A texture that is only reachable through the deferred queue must keep its
    /// charge until the queue really destroys it.
    #[test]
    fn queued_texture_charge_survives_until_destroy() {
        use crate::live::{GpuLiveAccounting, TextureClass};
        let accounting = Arc::new(GpuLiveAccounting::new());
        let charge = Arc::new(TextureCharge::new(
            Arc::clone(&accounting),
            TextureClass::Bmp,
            4096,
            1,
        ));
        let queue: DeferredDestroyQueue<QueuedTexture> = DeferredDestroyQueue::new();
        queue.retire(QueuedTexture { bytes: 4096, _charge: Some(charge) });
        assert_eq!(accounting.breakdown().bmp_count, 1);
        assert_eq!(queue.deferred_snapshot(), (1, 4096));
        queue.advance_frame();
        assert_eq!(accounting.breakdown().bmp_logical_bytes, 4096);
        for _ in 0..DEFERRED_DESTROY_FRAMES {
            queue.advance_frame();
        }
        let ready = queue.take_ready(DEFERRED_DESTROY_FRAMES);
        assert_eq!(ready.len(), 1);
        assert_eq!(
            accounting.breakdown().bmp_logical_bytes,
            4096,
            "the charge must survive until destroy actually runs"
        );
        assert_eq!(queue.deferred_snapshot(), (0, 0));
        drop(ready);
        assert_eq!(accounting.breakdown().bmp_logical_bytes, 0);
        assert_eq!(accounting.breakdown().bmp_count, 0);
    }

    /// Reusing a pooled empty texture must not charge the same bytes twice: the
    /// charge travels with the texture instead of being re-created.
    #[test]
    fn reusable_pool_transfers_charge_without_double_counting() {
        use crate::live::{GpuLiveAccounting, TextureClass};
        let accounting = Arc::new(GpuLiveAccounting::new());
        let charge = Arc::new(TextureCharge::new(
            Arc::clone(&accounting),
            TextureClass::Empty,
            1024,
            1,
        ));
        let queue: DeferredDestroyQueue<QueuedTexture> = DeferredDestroyQueue::new();
        queue.retire_reusable(
            QueuedTexture { bytes: 1024, _charge: Some(charge) },
            8,
            8,
            1024,
        );
        queue.advance_frame();
        queue.advance_frame();
        queue.advance_frame();
        assert!(queue.promote_reusable(DEFERRED_DESTROY_FRAMES).is_empty());
        assert_eq!(queue.reusable_snapshot(), (1, 1024));
        let pooled = queue.take_reusable_empty(8, 8).expect("pooled texture");
        assert_eq!(accounting.breakdown().empty_count, 1);
        assert_eq!(accounting.breakdown().empty_logical_bytes, 1024);
        assert_eq!(queue.deferred_snapshot(), (0, 0));
        drop(pooled);
        assert_eq!(accounting.breakdown().empty_count, 0);
    }
}

impl Texture {
    pub fn bind_group(
        &self,
        repeating: bool,
        smoothed: bool,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        handle: BitmapHandle,
        samplers: &BitmapSamplers,
    ) -> &BitmapBinds {
        let bind = match (repeating, smoothed) {
            (true, true) => &self.repeating_linear,
            (true, false) => &self.repeating_nearest,
            (false, true) => &self.clamped_linear,
            (false, false) => &self.clamped_nearest,
        };
        bind.get_or_init(|| {
            BitmapBinds::new(
                device,
                layout,
                samplers.get_sampler(repeating, smoothed),
                self.view.clone(),
                create_debug_label!("Bitmap {:?} bind group (smoothed: {})", handle.0, smoothed),
            )
        })
    }
}
