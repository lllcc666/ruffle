//! Live GPU resource accounting.
//!
//! Every counter here is updated only when a GPU resource is created or its last
//! logical owner is released, so the hot path pays nothing. The numbers are read
//! once per Memory stats interval and are meant to answer one question: which
//! class of wgpu resource accounts for the private-commit floor that the CPU-side
//! counters (`active_bitmap_bytes`, `pool_cached_mib`) do not explain.
//!
//! "Logical" bytes are the resource size the driver is actually asked for.
//! "Aligned" bytes approximate what DX12 commits: 64 KiB granularity for ordinary
//! textures and buffers, 4 MiB for multisampled render targets.

use std::sync::atomic::{AtomicU64, Ordering};

use ruffle_render::backend::GpuLiveBreakdown;

/// 64 KiB: DX12 committed-resource granularity.
pub(crate) const DX12_TEXTURE_ALIGN: u64 = 64 * 1024;
/// 4 MiB: DX12 minimum for multisampled render targets.
pub(crate) const DX12_MSAA_ALIGN: u64 = 4 * 1024 * 1024;

/// Which bucket a live texture belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureClass {
    /// Bitmap textures created by `register_bitmap`.
    Bmp,
    /// Anything else with its own GPU allocation (cache-as-bitmap, capture, ...).
    Empty,
}

/// Bytes committed by a texture of `logical` bytes, rounded the way DX12 does.
pub(crate) fn aligned_texture_bytes(logical: u64, sample_count: u32) -> u64 {
    let align = if sample_count > 1 { DX12_MSAA_ALIGN } else { DX12_TEXTURE_ALIGN };
    if logical == 0 {
        return 0;
    }
    logical.saturating_add(align - 1) / align * align
}

/// Bytes committed by a buffer of `logical` bytes.
pub(crate) fn aligned_buffer_bytes(logical: u64) -> u64 {
    if logical == 0 {
        return 0;
    }
    logical.saturating_add(DX12_TEXTURE_ALIGN - 1) / DX12_TEXTURE_ALIGN * DX12_TEXTURE_ALIGN
}

#[derive(Debug, Default)]
struct Counter {
    count: AtomicU64,
    logical: AtomicU64,
    aligned: AtomicU64,
}

impl Counter {
    fn add(&self, logical: u64, aligned: u64) {
        self.count.fetch_add(1, Ordering::Relaxed);
        self.logical.fetch_add(logical, Ordering::Relaxed);
        self.aligned.fetch_add(aligned, Ordering::Relaxed);
    }

    /// Saturating: a counter that would underflow means the add/sub pair drifted,
    /// and clamping at zero keeps the reading usable instead of wrapping to a
    /// huge value.
    fn sub(&self, logical: u64, aligned: u64) {
        let _ = self
            .count
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                Some(v.saturating_sub(1))
            });
        for (counter, amount) in [(&self.logical, logical), (&self.aligned, aligned)] {
            let _ = counter.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                Some(value.saturating_sub(amount))
            });
        }
    }
}

/// Shared, lock-free accounting for every live GPU resource class.
#[derive(Debug, Default)]
pub struct GpuLiveAccounting {
    bmp: Counter,
    empty: Counter,
    pool: Counter,
    pb_tex: Counter,
    mesh_buf: Counter,
    other_buf: Counter,
}

impl GpuLiveAccounting {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn add_texture(&self, class: TextureClass, logical: u64, sample_count: u32) {
        let aligned = aligned_texture_bytes(logical, sample_count);
        match class {
            TextureClass::Bmp => self.bmp.add(logical, aligned),
            TextureClass::Empty => self.empty.add(logical, aligned),
        }
    }

    pub(crate) fn sub_texture(&self, class: TextureClass, logical: u64, sample_count: u32) {
        let aligned = aligned_texture_bytes(logical, sample_count);
        match class {
            TextureClass::Bmp => self.bmp.sub(logical, aligned),
            TextureClass::Empty => self.empty.sub(logical, aligned),
        }
    }

    pub fn add_pool_texture(&self, logical: u64, sample_count: u32) {
        self.pool
            .add(logical, aligned_texture_bytes(logical, sample_count));
    }

    pub fn sub_pool_texture(&self, logical: u64, sample_count: u32) {
        self.pool
            .sub(logical, aligned_texture_bytes(logical, sample_count));
    }

    pub fn add_pixel_bender_texture(&self, logical: u64) {
        self.pb_tex.add(logical, aligned_texture_bytes(logical, 1));
    }

    pub fn sub_pixel_bender_texture(&self, logical: u64) {
        self.pb_tex.sub(logical, aligned_texture_bytes(logical, 1));
    }

    pub fn add_mesh_buffer(&self, logical: u64) {
        self.mesh_buf.add(logical, aligned_buffer_bytes(logical));
    }

    pub fn sub_mesh_buffer(&self, logical: u64) {
        self.mesh_buf.sub(logical, aligned_buffer_bytes(logical));
    }

    pub fn add_other_buffer(&self, logical: u64) {
        self.other_buf.add(logical, aligned_buffer_bytes(logical));
    }

    pub fn sub_other_buffer(&self, logical: u64) {
        self.other_buf.sub(logical, aligned_buffer_bytes(logical));
    }

    /// Snapshot for the next `GPU live:` log line.
    pub fn breakdown(&self) -> GpuLiveBreakdown {
        let read = |counter: &Counter| {
            (
                counter.count.load(Ordering::Relaxed),
                counter.logical.load(Ordering::Relaxed),
                counter.aligned.load(Ordering::Relaxed),
            )
        };
        let (bmp_count, bmp_logical_bytes, bmp_aligned_bytes) = read(&self.bmp);
        let (empty_count, empty_logical_bytes, empty_aligned_bytes) = read(&self.empty);
        let (pool_count, pool_logical_bytes, pool_aligned_bytes) = read(&self.pool);
        let (pb_tex_count, pb_tex_bytes, _) = read(&self.pb_tex);
        let (mesh_buf_count, mesh_buf_bytes, _) = read(&self.mesh_buf);
        let (other_buf_count, other_buf_bytes, _) = read(&self.other_buf);
        GpuLiveBreakdown {
            bmp_count,
            bmp_logical_bytes,
            bmp_aligned_bytes,
            empty_count,
            empty_logical_bytes,
            empty_aligned_bytes,
            pool_count,
            pool_logical_bytes,
            pool_aligned_bytes,
            pb_tex_count,
            pb_tex_bytes,
            mesh_buf_count,
            mesh_buf_bytes,
            other_buf_count,
            other_buf_bytes,
            // Supplied by `breakdown_with`: these come from the pools and the
            // deferred destroy queues, not from the lock-free counters.
            pool_idle_bytes: 0,
            pool_active_bytes: 0,
            deferred_texture_count: 0,
            deferred_texture_bytes: 0,
            deferred_buffer_count: 0,
            deferred_buffer_bytes: 0,
            empty_pooled_count: 0,
            empty_pooled_bytes: 0,
        }
    }

    /// Snapshot that also reports pool occupancy and the deferred destroy
    /// queues. Those numbers live outside this type, so the backend collects
    /// them and hands them over here.
    pub fn breakdown_with(&self, extras: LiveExtras) -> GpuLiveBreakdown {
        let mut breakdown = self.breakdown();
        breakdown.pool_idle_bytes = extras.pool_idle_bytes;
        breakdown.pool_active_bytes = extras.pool_active_bytes;
        breakdown.deferred_texture_count = extras.deferred_texture_count;
        breakdown.deferred_texture_bytes = extras.deferred_texture_bytes;
        breakdown.deferred_buffer_count = extras.deferred_buffer_count;
        breakdown.deferred_buffer_bytes = extras.deferred_buffer_bytes;
        breakdown.empty_pooled_count = extras.empty_pooled_count;
        breakdown.empty_pooled_bytes = extras.empty_pooled_bytes;
        breakdown
    }
}

/// Bytes that live outside the lock-free counters: pool occupancy and the
/// deferred destroy queues. Collected once per stats interval, never per frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveExtras {
    pub pool_idle_bytes: u64,
    pub pool_active_bytes: u64,
    pub deferred_texture_count: u64,
    pub deferred_texture_bytes: u64,
    pub deferred_buffer_count: u64,
    pub deferred_buffer_bytes: u64,
    pub empty_pooled_count: u64,
    pub empty_pooled_bytes: u64,
}

/// Charges one texture to the accounting until the allocation is released.
///
/// Stored inside `RetireTarget` and moved into the deferred destroy queue by
/// `Texture::drop`, so the counters only go down when the GPU texture is really
/// destroyed - the same rule `BufferCharge` follows for tracked buffers.
#[derive(Debug)]
pub struct TextureCharge {
    accounting: std::sync::Arc<GpuLiveAccounting>,
    class: TextureClass,
    logical: u64,
    sample_count: u32,
}

impl TextureCharge {
    /// Logical bytes this charge keeps counted, so a resource that reaches
    /// the deferred queue without a charge can still be sized the same way.
    pub fn logical_bytes(&self) -> u64 {
        self.logical
    }

    pub fn new(
        accounting: std::sync::Arc<GpuLiveAccounting>,
        class: TextureClass,
        logical: u64,
        sample_count: u32,
    ) -> Self {
        accounting.add_texture(class, logical, sample_count);
        Self {
            accounting,
            class,
            logical,
            sample_count,
        }
    }
}

impl Drop for TextureCharge {
    fn drop(&mut self) {
        self.accounting
            .sub_texture(self.class, self.logical, self.sample_count);
    }
}

/// Charges one GPU buffer (or a group of them) until dropped.
#[derive(Debug)]
pub struct BufferCharge {
    accounting: std::sync::Arc<GpuLiveAccounting>,
    mesh: bool,
    bytes: u64,
}

impl BufferCharge {
    /// `mesh` selects the shape/mesh bucket; everything else lands in `other`.
    pub fn new(accounting: std::sync::Arc<GpuLiveAccounting>, mesh: bool, bytes: u64) -> Self {
        if mesh {
            accounting.add_mesh_buffer(bytes);
        } else {
            accounting.add_other_buffer(bytes);
        }
        Self {
            accounting,
            mesh,
            bytes,
        }
    }
}

impl Drop for BufferCharge {
    fn drop(&mut self) {
        if self.mesh {
            self.accounting.sub_mesh_buffer(self.bytes);
        } else {
            self.accounting.sub_other_buffer(self.bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_rounds_like_dx12() {
        assert_eq!(aligned_texture_bytes(0, 1), 0);
        assert_eq!(aligned_texture_bytes(1, 1), DX12_TEXTURE_ALIGN);
        assert_eq!(aligned_texture_bytes(65536, 1), DX12_TEXTURE_ALIGN);
        assert_eq!(aligned_texture_bytes(65537, 1), 2 * DX12_TEXTURE_ALIGN);
        // Multisampled targets commit in 4 MiB chunks.
        assert_eq!(aligned_texture_bytes(1, 4), DX12_MSAA_ALIGN);
        assert_eq!(aligned_texture_bytes(DX12_MSAA_ALIGN + 1, 8), 2 * DX12_MSAA_ALIGN);
        assert_eq!(aligned_buffer_bytes(0), 0);
        assert_eq!(aligned_buffer_bytes(1024), DX12_TEXTURE_ALIGN);
    }

    #[test]
    fn counters_balance_and_never_underflow() {
        let accounting = GpuLiveAccounting::new();
        let charge = TextureCharge::new(std::sync::Arc::new(GpuLiveAccounting::new()), TextureClass::Bmp, 0, 1);
        drop(charge);
        accounting.add_texture(TextureClass::Bmp, 1024, 1);
        let snapshot = accounting.breakdown();
        assert_eq!(snapshot.bmp_count, 1);
        assert_eq!(snapshot.bmp_logical_bytes, 1024);
        assert_eq!(snapshot.bmp_aligned_bytes, DX12_TEXTURE_ALIGN);
        accounting.sub_texture(TextureClass::Bmp, 1024, 1);
        let snapshot = accounting.breakdown();
        assert_eq!(snapshot.bmp_count, 0);
        // Extra subtraction clamps at zero instead of wrapping.
        accounting.sub_texture(TextureClass::Bmp, 4096, 1);
        let snapshot = accounting.breakdown();
        assert_eq!(snapshot.bmp_count, 0);
        assert_eq!(snapshot.bmp_logical_bytes, 0);
        assert_eq!(snapshot.bmp_aligned_bytes, 0);
    }

    /// A charge must stay counted while the resource sits in the deferred
    /// destroy queue, and only drop when the queue actually releases it.
    #[test]
    fn charge_lives_until_deferred_destroy() {
        let accounting = std::sync::Arc::new(GpuLiveAccounting::new());
        let queue: crate::DeferredDestroyQueue<std::sync::Arc<BufferCharge>> =
            crate::DeferredDestroyQueue::new();
        queue.retire(std::sync::Arc::new(BufferCharge::new(
            std::sync::Arc::clone(&accounting),
            true,
            4096,
        )));
        assert_eq!(accounting.breakdown().mesh_buf_bytes, 4096);
        queue.advance_frame();
        assert!(queue.take_ready(crate::DEFERRED_DESTROY_FRAMES).is_empty());
        // Still counted one frame after retirement: the GPU may still read it.
        assert_eq!(accounting.breakdown().mesh_buf_bytes, 4096);
        for _ in 0..crate::DEFERRED_DESTROY_FRAMES {
            queue.advance_frame();
        }
        let ready = queue.take_ready(crate::DEFERRED_DESTROY_FRAMES);
        assert_eq!(ready.len(), 1);
        assert_eq!(
            accounting.breakdown().mesh_buf_bytes,
            4096,
            "charge must survive until destroy actually runs"
        );
        drop(ready);
        assert_eq!(accounting.breakdown().mesh_buf_bytes, 0);
        assert_eq!(accounting.breakdown().mesh_buf_count, 0);
    }

    #[test]
    fn buffer_classes_are_separate() {
        let accounting = std::sync::Arc::new(GpuLiveAccounting::new());
        let mesh = BufferCharge::new(std::sync::Arc::clone(&accounting), true, 4096);
        let other = BufferCharge::new(std::sync::Arc::clone(&accounting), false, 8192);
        let snapshot = accounting.breakdown();
        assert_eq!(snapshot.mesh_buf_count, 1);
        assert_eq!(snapshot.mesh_buf_bytes, 4096);
        assert_eq!(snapshot.other_buf_count, 1);
        assert_eq!(snapshot.other_buf_bytes, 8192);
        drop(mesh);
        drop(other);
        let snapshot = accounting.breakdown();
        assert_eq!(snapshot.mesh_buf_count, 0);
        assert_eq!(snapshot.other_buf_count, 0);
    }

    #[test]
    fn extras_are_copied_into_the_snapshot() {
        let accounting = GpuLiveAccounting::new();
        accounting.add_texture(TextureClass::Bmp, 1024, 1);
        let extras = LiveExtras {
            pool_idle_bytes: 11,
            pool_active_bytes: 22,
            deferred_texture_count: 3,
            deferred_texture_bytes: 33,
            deferred_buffer_count: 4,
            deferred_buffer_bytes: 44,
            empty_pooled_count: 5,
            empty_pooled_bytes: 55,
        };
        let snapshot = accounting.breakdown_with(extras);
        assert_eq!(snapshot.bmp_logical_bytes, 1024);
        assert_eq!(snapshot.pool_idle_bytes, 11);
        assert_eq!(snapshot.pool_active_bytes, 22);
        assert_eq!(snapshot.deferred_texture_count, 3);
        assert_eq!(snapshot.deferred_texture_bytes, 33);
        assert_eq!(snapshot.deferred_buffer_count, 4);
        assert_eq!(snapshot.deferred_buffer_bytes, 44);
        assert_eq!(snapshot.empty_pooled_count, 5);
        assert_eq!(snapshot.empty_pooled_bytes, 55);
        // The plain snapshot leaves the pool/deferred fields empty.
        let plain = accounting.breakdown();
        assert_eq!(plain.pool_idle_bytes, 0);
        assert_eq!(plain.deferred_texture_bytes, 0);
        assert_eq!(plain.empty_pooled_count, 0);
        assert_eq!(plain.empty_pooled_bytes, 0);
    }
}
